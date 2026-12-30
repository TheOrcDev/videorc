//! Reads a camera's own packets from its FFmpeg child's pipe.
//!
//! A camera whose packets already are the frames the backend wants needs no
//! decoding, only passing on. A bare `rawvideo` pipe carries no lengths,
//! though, so one packet cut short on the bus would shift every picture after
//! it. AVI puts a tag and a length before each packet, at no measurable cost,
//! and lets [`CameraPacketReader`] leave out a packet that is not a whole
//! frame.

use std::io::{self, Read};

/// FFmpeg's output arguments for [`CameraPacketReader`], for a pipe on stdout.
///
/// The packets are numbered 0, 1, 2, ... because the AVI writer works from
/// timestamps and the backend reads none: it fills a gap with empty frames,
/// and stops for good when the camera's clock steps back or jumps ahead by
/// more than 60,000 frames, as it may when the computer wakes from sleep.
pub(crate) const CAMERA_PACKET_PIPE_ARGS: [&str; 7] = [
    "-c:v",
    "copy",
    "-bsf:v",
    "setts=ts=N:time_base=1/30",
    "-f",
    "avi",
    "-",
];

/// Takes whole frames out of FFmpeg's AVI output.
#[derive(Debug, Default)]
pub(crate) struct CameraPacketReader {
    opened: bool,
    warned: bool,
}

impl CameraPacketReader {
    /// Fills `frame` with the next packet of exactly its length, leaving out
    /// any other. Fails when the pipe ends or does not carry AVI.
    pub(crate) fn read_frame(&mut self, pipe: &mut impl Read, frame: &mut [u8]) -> io::Result<()> {
        if !self.opened {
            let mut riff = [0; 12];
            pipe.read_exact(&mut riff)?;
            if &riff[..4] != b"RIFF" || &riff[8..] != b"AVI " {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "FFmpeg's camera pipe is not AVI",
                ));
            }
            self.opened = true;
        }
        loop {
            let mut head = [0; 8];
            pipe.read_exact(&mut head)?;
            let [a, b, c, d, size @ ..] = head;
            let size = u32::from_le_bytes(size);
            match &[a, b, c, d] {
                // A list's chunks follow its type; its own length is unknown
                // on a pipe.
                b"LIST" => skip(pipe, 4)?,
                b"00dc" | b"00db" => {
                    if size as usize == frame.len() {
                        pipe.read_exact(frame)?;
                        return skip(pipe, padding(size));
                    }
                    if !std::mem::replace(&mut self.warned, true) {
                        tracing::warn!(
                            size,
                            expected = frame.len(),
                            "The camera sent a packet that is not a whole frame; leaving it out"
                        );
                    }
                    skip(pipe, u64::from(size) + padding(size))?;
                }
                _ => skip(pipe, u64::from(size) + padding(size))?,
            }
        }
    }
}

/// AVI pads a chunk to an even length.
fn padding(size: u32) -> u64 {
    u64::from(size % 2)
}

fn skip(pipe: &mut impl Read, bytes: u64) -> io::Result<()> {
    if io::copy(&mut pipe.take(bytes), &mut io::sink())? < bytes {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        out.extend(vec![0; body.len() % 2]);
        out
    }

    /// The header FFmpeg writes on a pipe: lengths it cannot go back to fill
    /// in stay zero.
    fn avi(chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0AVI LIST\0\0\0\0hdrl".to_vec();
        out.extend(chunk(b"avih", &[7; 56]));
        out.extend(b"LIST\0\0\0\0strl");
        out.extend(chunk(b"strh", &[7; 56]));
        // An odd length, so its padding counts too.
        out.extend(chunk(b"JUNK", &[7; 41]));
        out.extend(b"LIST\0\0\0\0movi");
        out.extend(chunks.concat());
        out
    }

    fn frames(mut pipe: &[u8], len: usize) -> (Vec<Vec<u8>>, io::ErrorKind) {
        let mut reader = CameraPacketReader::default();
        let mut out = Vec::new();
        loop {
            let mut frame = vec![0; len];
            match reader.read_frame(&mut pipe, &mut frame) {
                Ok(()) => out.push(frame),
                Err(error) => return (out, error.kind()),
            }
        }
    }

    #[test]
    fn a_packet_that_is_not_a_whole_frame_never_shifts_the_next() {
        let pipe = avi(&[
            chunk(b"00dc", &[1; 8]),
            chunk(b"00dc", &[2; 5]),
            chunk(b"00dc", &[]),
            chunk(b"00dc", &[3; 8]),
            chunk(b"00dc", &[4; 11]),
            chunk(b"00db", &[5; 8]),
        ]);
        let (frames, end) = frames(&pipe, 8);
        assert_eq!(frames, [[1; 8], [3; 8], [5; 8]]);
        assert_eq!(end, io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn a_pipe_that_ends_inside_a_packet_gives_no_frame() {
        let whole = avi(&[chunk(b"00dc", &[1; 8])]);
        for cut in [1, 7, 9] {
            let (frames, end) = frames(&whole[..whole.len() - cut], 8);
            assert!(frames.is_empty());
            assert_eq!(end, io::ErrorKind::UnexpectedEof);
        }
        // Inside a packet that is left out, too.
        let short = avi(&[chunk(b"00dc", &[1; 6])]);
        let (frames, end) = frames(&short[..short.len() - 1], 8);
        assert!(frames.is_empty());
        assert_eq!(end, io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn a_pipe_that_is_not_avi_is_refused() {
        let (frames, end) = frames(&[9; 64], 8);
        assert!(frames.is_empty());
        assert_eq!(end, io::ErrorKind::InvalidData);
    }

    /// FFmpeg itself, with the arguments the camera uses: every packet comes
    /// through byte for byte, also when the camera's clock jumps or steps back.
    #[test]
    fn ffmpeg_hands_on_every_packet_whatever_the_clock_does() {
        use std::process::{Command, Stdio};
        let Some(ffmpeg) = crate::ffmpeg::for_tests::real_ffmpeg() else {
            return;
        };
        const FRAME: usize = 64 * 36 * 2;
        let sent = (0..8_u8)
            .map(|shade| {
                (0..FRAME)
                    .map(|at| (at as u8).wrapping_mul(shade | 1))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let input = std::env::temp_dir().join(format!("videorc-packets-{}", uuid::Uuid::new_v4()));
        std::fs::write(&input, sent.concat()).unwrap();
        for clock in [
            "N*333333",
            // Two hours asleep.
            "if(gte(N,4),72000000000+N*333333,N*333333)",
            "if(gte(N,4),(N-4)*333333,N*333333)",
        ] {
            let output = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
                .args(["-f", "rawvideo", "-video_size", "64x36"])
                .args(["-pixel_format", "yuyv422", "-i"])
                .arg(&input)
                .args(CAMERA_PACKET_PIPE_ARGS.map(|arg| {
                    if arg.starts_with("setts=") {
                        format!("setts=ts='{clock}':time_base=1/10000000,{arg}")
                    } else {
                        arg.to_string()
                    }
                }))
                .stderr(Stdio::inherit())
                .output()
                .unwrap();
            let (received, end) = frames(&output.stdout, FRAME);
            assert!(received == sent, "{clock}: {} frames", received.len());
            assert_eq!(end, io::ErrorKind::UnexpectedEof, "{clock}");
        }
        let _ = std::fs::remove_file(&input);
    }
}
