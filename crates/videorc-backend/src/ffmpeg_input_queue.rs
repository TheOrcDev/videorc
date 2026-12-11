//! `-thread_queue_size` on an FFmpeg input, where FFmpeg still takes it.
//!
//! Every live input the backend opens (capture devices, the encoder bridge's
//! FIFOs, PCM taps, overlays) asks for its own demux queue with the input
//! option `-thread_queue_size N`. FFmpeg 9.1 dropped that input option (only
//! the muxer's output option of that name is left) and refuses to open the
//! input: "Option thread_queue_size (… on the muxer) cannot be applied to
//! input url … Error opening input files: Invalid argument". The pinned
//! FFmpeg 8.1.2 (`vendor/ffmpeg/*-pin.json`) still takes it.
//!
//! So the backend asks once, at start, with a throwaway `lavfi` input (no
//! device opened): [`probe_in_background`]. Every input then takes its queue
//! option through [`input_thread_queue_size`], which gives the same two
//! arguments as before where FFmpeg accepts them and none where it refuses
//! them. An input built before the probe answered waits for it.

use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Whether the FFmpeg this backend runs takes `-thread_queue_size` on an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputQueueOption {
    /// FFmpeg up to 9.0 (the pinned 8.1.2): the arguments as they always were.
    Accepted,
    /// FFmpeg 9.1 and later: the input option is left out.
    Refused,
}

/// The probe's answer, once.
static MODE: OnceLock<InputQueueOption> = OnceLock::new();

/// How long the probe may run before it is stopped (and today's arguments kept).
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// The probe's argument list: one frame of `nullsrc` through a null muxer,
/// with the input option on the lavfi input. No device, no file.
pub(crate) const PROBE_ARGS: [&str; 15] = [
    "-hide_banner",
    "-nostdin",
    "-loglevel",
    "error",
    "-thread_queue_size",
    "8",
    "-f",
    "lavfi",
    "-i",
    "nullsrc=s=16x16:d=0.04",
    "-frames:v",
    "1",
    "-f",
    "null",
    "-",
];

/// Starts the one probe on its own thread, at backend start. Anything that
/// builds an input before it answers waits for it (`OnceLock`).
pub fn probe_in_background(ffmpeg_path: String) {
    let _ = std::thread::Builder::new()
        .name("videorc-ffmpeg-input-queue-probe".into())
        .spawn(move || {
            MODE.get_or_init(|| probe(&ffmpeg_path));
        });
}

/// `-thread_queue_size <size>` for the input that follows, or nothing where
/// this FFmpeg refuses the input option.
pub fn input_thread_queue_size(size: impl ToString) -> Vec<String> {
    match mode() {
        InputQueueOption::Accepted => vec!["-thread_queue_size".to_string(), size.to_string()],
        InputQueueOption::Refused => Vec::new(),
    }
}

#[cfg(not(test))]
fn mode() -> InputQueueOption {
    *MODE.get_or_init(|| probe(&crate::ffmpeg::default_ffmpeg_path()))
}

#[cfg(test)]
thread_local! {
    static TEST_MODE: std::cell::Cell<InputQueueOption> =
        const { std::cell::Cell::new(InputQueueOption::Accepted) };
}

/// Tests never run FFmpeg here: the arguments are today's unless a test asks
/// for the other answer on its own thread ([`with_mode`]).
#[cfg(test)]
fn mode() -> InputQueueOption {
    TEST_MODE.with(std::cell::Cell::get)
}

/// Runs `body` with the probe's answer set to `mode` on this thread.
#[cfg(test)]
pub(crate) fn with_mode<T>(mode: InputQueueOption, body: impl FnOnce() -> T) -> T {
    let before = TEST_MODE.with(|cell| cell.replace(mode));
    let out = body();
    TEST_MODE.with(|cell| cell.set(before));
    out
}

/// Asks `ffmpeg_path` whether it takes the input option, and logs the answer.
fn probe(ffmpeg_path: &str) -> InputQueueOption {
    let started = Instant::now();
    let (mode, why) = match run_probe(ffmpeg_path) {
        Ok((success, stderr)) => (classify(success, &stderr), first_line(&stderr)),
        Err(error) => (InputQueueOption::Accepted, error),
    };
    let elapsed_ms = started.elapsed().as_millis();
    match mode {
        InputQueueOption::Accepted => tracing::info!(
            "FFmpeg input queue: {ffmpeg_path} takes -thread_queue_size on inputs; \
             inputs keep it (probe {elapsed_ms} ms{}).",
            if why.is_empty() {
                String::new()
            } else {
                format!("; {why}")
            }
        ),
        InputQueueOption::Refused => tracing::warn!(
            "FFmpeg input queue: {ffmpeg_path} refuses -thread_queue_size on inputs \
             (FFmpeg 9.1 or later); inputs leave it out (probe {elapsed_ms} ms: {why})."
        ),
    }
    mode
}

/// The probe's exit and stderr, or why it could not run.
fn run_probe(ffmpeg_path: &str) -> Result<(bool, String), String> {
    let mut command = Command::new(ffmpeg_path);
    command
        .args(PROBE_ARGS)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("could not run it: {error}"))?;
    let deadline = Instant::now() + PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer in {} s", PROBE_TIMEOUT.as_secs()));
            }
            Err(error) => return Err(format!("could not wait for it: {error}")),
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("could not read it: {error}"))?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

/// FFmpeg refused the input option only when it says so; anything else
/// (FFmpeg missing, lavfi absent, a timeout) keeps today's arguments.
pub(crate) fn classify(success: bool, stderr: &str) -> InputQueueOption {
    let refused = !success
        && stderr.contains("thread_queue_size")
        && stderr.contains("cannot be applied to input");
    if refused {
        InputQueueOption::Refused
    } else {
        InputQueueOption::Accepted
    }
}

fn first_line(stderr: &str) -> String {
    stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FFmpeg 9.1's words for the refused input option (Arch, 2026-12-05).
    const FFMPEG_9_1_REFUSAL: &str = "Option thread_queue_size (set the maximum number of \
        queued packets per stream on the muxer) cannot be applied to input url \
        nullsrc=s=16x16:d=0.04 -- you are trying to apply an input option to an output file \
        or vice versa. Move this option before the file it belongs to.\n\
        Error parsing options for input file nullsrc=s=16x16:d=0.04.\n\
        Error opening input files: Invalid argument\n";

    #[test]
    fn only_ffmpeg_s_own_refusal_leaves_the_option_out() {
        assert_eq!(classify(true, ""), InputQueueOption::Accepted);
        assert_eq!(
            classify(false, FFMPEG_9_1_REFUSAL),
            InputQueueOption::Refused
        );
        // Another failure (no lavfi, a bad build) keeps today's arguments.
        assert_eq!(
            classify(false, "Unknown input format: 'lavfi'"),
            InputQueueOption::Accepted
        );
        // The refusal's words on a run that worked are not a refusal.
        assert_eq!(
            classify(true, FFMPEG_9_1_REFUSAL),
            InputQueueOption::Accepted
        );
    }

    #[test]
    fn the_helper_gives_the_pair_or_nothing() {
        assert_eq!(input_thread_queue_size(16), ["-thread_queue_size", "16"]);
        assert_eq!(
            input_thread_queue_size("512"),
            ["-thread_queue_size", "512"]
        );
        with_mode(InputQueueOption::Refused, || {
            assert!(input_thread_queue_size(16).is_empty());
        });
        // The answer is this thread's and is put back.
        assert_eq!(input_thread_queue_size(4), ["-thread_queue_size", "4"]);
    }

    #[test]
    fn the_probe_opens_no_device_and_puts_the_option_on_its_input() {
        let at = PROBE_ARGS
            .iter()
            .position(|arg| *arg == "-thread_queue_size")
            .unwrap();
        let input = PROBE_ARGS.iter().position(|arg| *arg == "-i").unwrap();
        assert!(at < input, "an input option comes before its -i");
        assert_eq!(PROBE_ARGS[input - 1], "lavfi");
        assert!(PROBE_ARGS[input + 1].starts_with("nullsrc="));
        assert_eq!(PROBE_ARGS[PROBE_ARGS.len() - 1], "-");
    }

    #[test]
    fn a_missing_ffmpeg_keeps_today_s_arguments() {
        assert_eq!(
            probe("/nonexistent/videorc-lab/ffmpeg"),
            InputQueueOption::Accepted
        );
    }
}
