use super::*;

const PIECE: u64 = 960;

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// A piece as it really was: when its first sample was captured, how long the
/// device took to capture it, and when it was read.
#[derive(Debug, Clone, Copy)]
struct Heard {
    captured: Instant,
    took: Duration,
    arrival: Instant,
}

/// A device that opened at `opened` and captured without a pause since, in
/// pieces of 20 ms, each read 5 ms after its end.
fn steady(opened: Instant, pieces: u64) -> Vec<Heard> {
    (0..pieces)
        .map(|n| {
            let captured = opened + length(n * PIECE);
            let took = length(PIECE);
            Heard {
                captured,
                took,
                arrival: captured + took + ms(5),
            }
        })
        .collect()
}

/// Every piece that would have been read in `from..to` is read at `to`, 0.1 ms
/// apart: what waited comes in a rush.
fn jam(pieces: &mut [Heard], from: Instant, to: Instant) {
    let mut next = to;
    for piece in pieces.iter_mut() {
        if piece.arrival > from && piece.arrival < next {
            piece.arrival = next;
            next += Duration::from_micros(100);
        }
    }
}

/// What was captured from `from` on is read `late` later, at normal speed.
fn late_from(pieces: &mut [Heard], from: Instant, late: Duration) {
    for piece in pieces.iter_mut().filter(|piece| piece.captured >= from) {
        piece.arrival += late;
    }
}

/// What the clock made of each piece. The span must hold the time in which the
/// piece really was captured: the mute rests on nothing else.
fn place_all(opened: Instant, pieces: &[Heard]) -> (Vec<(Heard, Placed)>, ArrivalClock) {
    let mut clock = ArrivalClock::new(opened);
    let mut out = Vec::new();
    for piece in pieces {
        let Some(placed) = clock.place(PIECE as usize, piece.arrival) else {
            continue;
        };
        let (from, to) = placed.within;
        assert!(
            from <= piece.captured && piece.captured + piece.took <= to,
            "captured {:?} after the start, which its span leaves out: {:?} to {:?}",
            piece.captured - opened,
            from.saturating_duration_since(opened),
            to - opened,
        );
        assert!(placed.captured_at <= to);
        out.push((*piece, placed));
    }
    (out, clock)
}

fn off_by(piece: &Heard, placed: &Placed) -> Duration {
    let end = piece.captured + piece.took;
    let late = placed.captured_at.saturating_duration_since(end);
    late.max(end.saturating_duration_since(placed.captured_at))
}

#[test]
fn steady_sound_is_placed_where_it_was_captured() {
    let opened = Instant::now();
    let (placed, clock) = place_all(opened, &steady(opened, 500));
    let first = placed[0].0.captured - opened;
    assert!(first >= SETTLING && first < SETTLING + ms(100), "{first:?}");
    assert_eq!(placed.len(), 500 - 51);
    for (piece, placed) in &placed {
        assert!(off_by(piece, placed) <= ms(6), "{placed:?}");
    }
    assert!(
        clock.age >= ms(20) && clock.age <= ms(30),
        "{:?}",
        clock.age
    );
    // One piece follows the other without a hole.
    for pair in placed.windows(2) {
        let step = pair[1].1.timestamp_micros - pair[0].1.timestamp_micros;
        assert_eq!(step, 20_000);
    }
}

#[test]
fn a_jam_that_drains_after_the_unmute_stays_silent() {
    let opened = Instant::now();
    let at = |time| opened + ms(time);
    let mut pieces = steady(opened, 1_500);
    // Muted from 20 s to 21.4 s; what came from 20 s on is read at 21.5 s.
    jam(&mut pieces, at(20_000), at(21_500));
    let (placed, _) = place_all(opened, &pieces);
    let mute = (at(20_000), at(21_400));
    let mut jammed = 0;
    for (piece, placed) in &placed {
        let muted = piece.captured < mute.1 && piece.captured + piece.took > mute.0;
        let silent = placed.within.0 < mute.1 && placed.within.1 > mute.0;
        assert!(silent || !muted, "{piece:?}");
        jammed += u32::from(muted && piece.arrival > mute.1);
        // The place holds as well: the count says how old it is.
        assert!(off_by(piece, placed) <= ms(8), "{piece:?} {placed:?}");
    }
    assert!(jammed >= 60, "{jammed} pieces came after the unmute");
}

#[test]
fn a_gap_in_the_device_moves_the_place_forward_once() {
    let opened = Instant::now();
    let at = |time| opened + ms(time);
    let mut pieces = steady(opened, 1_500);
    // The device pauses for 2 s: it captures the rest that much later.
    for piece in pieces.iter_mut().filter(|p| p.captured >= at(20_000)) {
        piece.captured += ms(2_000);
        piece.arrival += ms(2_000);
    }
    let (placed, clock) = place_all(opened, &pieces);
    let moved = length(clock.moved);
    assert!(moved > ms(1_998) && moved < ms(2_002), "{moved:?}");
    for (piece, placed) in &placed {
        let since = piece.arrival.saturating_duration_since(at(22_025));
        let found = piece.captured < at(20_000) || since > ms(420);
        assert!(!found || off_by(piece, placed) <= ms(8), "{since:?}");
    }
    let steps: Vec<u64> = placed
        .windows(2)
        .map(|pair| pair[1].1.timestamp_micros - pair[0].1.timestamp_micros)
        .filter(|step| *step != 20_000)
        .collect();
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert!(steps[0].abs_diff(2_020_000) < 2_000, "{steps:?}");
}

/// What a jam held comes out no faster than it was made, so it looks like sound
/// after a gap, and the place moves. The span still knows the older time.
#[test]
fn a_jam_that_drains_at_normal_speed_stays_silent() {
    let opened = Instant::now();
    let mut pieces = steady(opened, 1_700);
    late_from(&mut pieces, opened + ms(20_000), ms(1_500));
    let (_, clock) = place_all(opened, &pieces);
    assert!(clock.moved > 0, "the place moved, which is what this tests");
}

/// A jam that comes out at twice the normal speed is late by less and less.
/// That is no gap, however long it takes.
#[test]
fn a_jam_that_drains_slowly_keeps_its_place() {
    let opened = Instant::now();
    let mut pieces = steady(opened, 1_500);
    let from = opened + ms(20_000);
    let mut next = from + ms(2_000);
    for piece in pieces.iter_mut().filter(|piece| piece.captured >= from) {
        piece.arrival = piece.arrival.max(next);
        next += ms(10);
    }
    let (placed, clock) = place_all(opened, &pieces);
    assert_eq!(clock.moved, 0);
    for (piece, placed) in &placed {
        assert!(off_by(piece, placed) <= ms(10), "{piece:?} {placed:?}");
    }
}

/// Each of the older times counts for 15 s of sound from its own move. The sound
/// here stays late for good, so it is only covered until the first of them ends.
#[test]
fn two_moves_in_a_row_keep_the_oldest_time() {
    let opened = Instant::now();
    let mut pieces = steady(opened, 1_750);
    late_from(&mut pieces, opened + ms(20_000), ms(900));
    late_from(&mut pieces, opened + ms(25_000), ms(900));
    let (_, clock) = place_all(opened, &pieces);
    assert!(length(clock.moved) > ms(1_700), "{}", clock.moved);
}

/// FFmpeg stands still again and again while old sound waits in it: that time
/// must not use up what the older time is kept for.
#[test]
fn a_standstill_does_not_use_up_the_older_time() {
    let opened = Instant::now();
    let mut pieces = steady(opened, 1_600);
    late_from(&mut pieces, opened + ms(20_000), ms(3_000));
    late_from(&mut pieces, opened + ms(20_600), ms(7_500));
    late_from(&mut pieces, opened + ms(21_200), ms(7_500));
    let (_, clock) = place_all(opened, &pieces);
    assert!(length(clock.moved) > ms(17_900), "{}", clock.moved);
}

/// A computer that hangs again and again: an unmute costs the pauses of the
/// last 15 s of sound and not all there ever were.
#[test]
fn the_pauses_of_a_device_do_not_add_up_in_the_span() {
    let opened = Instant::now();
    let at = |time| opened + ms(time);
    let mut pieces = steady(opened, 6_000);
    for pause in 0..10 {
        let from = at(20_000 + pause * 9_000);
        for piece in pieces.iter_mut().filter(|p| p.captured >= from) {
            piece.captured += ms(700);
            piece.arrival += ms(700);
        }
    }
    let (placed, clock) = place_all(opened, &pieces);
    assert!(length(clock.moved) > ms(6_900), "{}", clock.moved);
    let reach = |placed: &Placed| placed.within.1 - placed.within.0;
    let longest = placed.iter().map(|(_, at)| reach(at)).max().unwrap();
    assert!(longest > ms(1_600) && longest < ms(1_750), "{longest:?}");
    let last = reach(&placed.last().unwrap().1);
    assert!(last < ms(300), "{last:?}");
}

/// A device hands over at the start what it held while FFmpeg got ready.
/// How much of `pieces` comes after its moment in a mix that waits `wait` and
/// the rest of the age it is told, and the last age told.
fn too_late(
    opened: Instant,
    pieces: &[(u64, Instant)],
    wait: Duration,
) -> (Duration, Vec<Duration>) {
    let mut clock = ArrivalClock::new(opened);
    let (mut late, mut ages) = (Duration::ZERO, Vec::new());
    for &(frames, arrival) in pieces {
        let Some(placed) = clock.place(frames as usize, arrival) else {
            continue;
        };
        let waits = wait.max(clock.age + ms(5));
        let first = clock.mix_origin + length(clock.count - frames);
        assert!(placed.captured_at <= arrival);
        late += arrival
            .saturating_duration_since(first + waits)
            .min(length(frames));
        ages.push(clock.age);
    }
    (late, ages)
}

/// A device that hands over 100 ms at a time, `late(n)` after buffer `n` ended.
fn buffers(opened: Instant, count: u64, late: impl Fn(u64) -> u64) -> Vec<(u64, Instant)> {
    (0..count)
        .map(|n| (4_800, opened + ms((n + 1) * 100 + late(n))))
        .collect()
}

#[test]
fn a_device_that_falls_a_little_behind_loses_nothing() {
    let opened = Instant::now();
    // From 5 s on every buffer comes 35 ms later: too little for a gap.
    let pieces = buffers(opened, 200, |n| if n < 50 { 5 } else { 40 });
    let (late, ages) = too_late(opened, &pieces, ms(110));
    assert_eq!(late, Duration::ZERO);
    assert!(ages[0] <= ms(106), "{:?}", ages[0]);
    let most = *ages.iter().max().unwrap();
    assert!(most >= ms(134) && most <= ms(141), "{most:?}");
}

#[test]
fn one_hiccup_does_not_keep_the_voice_late() {
    let opened = Instant::now();
    // One buffer is held up for 300 ms, and the next two come right behind it.
    let pieces = buffers(opened, 1_000, |n| match n {
        100 => 300,
        101 => 201,
        102 => 102,
        _ => 5,
    });
    let (_, ages) = too_late(opened, &pieces, ms(110));
    let first = ages[0];
    let most = *ages.iter().max().unwrap();
    assert_eq!(most, first + LATER_AT_MOST);
    // Back after at most two stretches, and not before a whole one.
    let raised = ages.iter().filter(|age| **age > first + ms(5)).count() as u64;
    assert!((300..=605).contains(&raised), "{raised} buffers");
    assert!(*ages.last().unwrap() <= first + ms(5));
}

#[test]
fn a_device_that_starts_with_a_full_buffer_is_not_newer_than_it_is() {
    let opened = Instant::now();
    let mut pieces = steady(opened, 600);
    jam(&mut pieces, opened, opened + ms(500));
    let (rushed, _) = place_all(opened, &pieces);
    assert!(rushed.iter().all(|(piece, at)| off_by(piece, at) <= ms(6)));
    // It stays that late: the place cannot know, the span does.
    let mut pieces = steady(opened, 600);
    late_from(&mut pieces, opened, ms(500));
    place_all(opened, &pieces);
}

/// The first two seconds come equally late, and then the jam drains.
#[test]
fn a_clock_that_settled_on_late_sound_finds_back() {
    let opened = Instant::now();
    let mut pieces = steady(opened, 900);
    late_from(&mut pieces[..100], opened, ms(400));
    let drained = pieces[99].arrival;
    jam(&mut pieces[100..], opened, drained);
    let (placed, _) = place_all(opened, &pieces);
    // The first second, and the 400 ms by which the count was ahead.
    let lost = pieces.len() - placed.len();
    assert!((65..=75).contains(&lost), "{lost}");
    for (piece, placed) in &placed {
        let found = piece.captured > opened + ms(3_500);
        assert!(!found || off_by(piece, placed) <= ms(8), "{piece:?}");
    }
    // The mix follows the count and only ever steps forward: a count that ran
    // ahead of the arrivals would keep the sound early for minutes.
    let first = placed[0].1;
    for (piece, placed) in &placed {
        let counted = Duration::from_micros(placed.timestamp_micros - first.timestamp_micros);
        let passed = placed
            .captured_at
            .saturating_duration_since(first.captured_at);
        let ahead = counted.saturating_sub(passed);
        assert!(ahead <= OFF_TIME + ms(1), "{ahead:?} ahead at {piece:?}");
    }
}

#[test]
fn a_slow_device_stays_in_place_for_an_hour() {
    let opened = Instant::now();
    for ppm in [500_i64, -500] {
        let true_length = |frames: u64| {
            let nanos = length(frames).as_nanos() as i64;
            Duration::from_nanos((nanos + nanos / 1_000_000 * ppm) as u64)
        };
        let pieces: Vec<Heard> = (0..180_000)
            .map(|n| {
                let captured = opened + true_length(n * PIECE);
                let took = true_length(PIECE);
                Heard {
                    captured,
                    took,
                    // Up to 8 ms of unrest.
                    arrival: captured + took + ms(5 + n * 7 % 9),
                }
            })
            .collect();
        let (placed, clock) = place_all(opened, &pieces);
        assert_eq!(clock.moved, 0, "{ppm}");
        let lost = pieces.len() - placed.len();
        assert!(lost < 55, "{ppm}: only the first second, not {lost}");
        for (piece, placed) in &placed {
            assert!(off_by(piece, placed) <= ms(16), "{ppm}: {piece:?}");
        }
    }
}

/// After a move the older time counts for longer than sound can be on its way:
/// in FFmpeg's DirectShow buffer (it drops above 62 %), waiting packets of
/// 500 ms and the pipe (64 KiB).
#[test]
fn the_backup_holds_no_more_sound_than_the_span_is_held() {
    let args: Vec<String> = plain_command("ffmpeg", "Mic", CaptureProtocol::DirectShow)
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let value = |name: &str| {
        let at = args.iter().position(|arg| arg == name)?;
        args[at + 1].parse::<f64>().ok()
    };
    let buffer = value("-rtbufsize").expect("a limit for the device buffer");
    // FFmpeg 9.1 refuses the option and keeps 8.
    let packets = value("-thread_queue_size").unwrap_or(8.0);
    for rate in [48_000.0, 44_100.0, 16_000.0, 8_000.0] {
        for channels in [1.0, 2.0] {
            let device = buffer * 0.62 / (rate * channels * 2.0);
            let held = device + packets * 0.5 + 65_536.0 / (48_000.0 * 8.0);
            assert!(held < SPAN_HELD.as_secs_f64(), "{rate} {channels}: {held}");
        }
    }
}

#[test]
fn the_backup_arguments_ask_for_no_list_clock_rate_or_channels() {
    let line = |protocol| {
        let command = plain_command("ffmpeg", "Desk Mic", protocol);
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let pinned = command.get_envs().any(|(key, _)| key == "PULSE_PROP");
        (args.join(" "), pinned)
    };
    let (windows, pinned) = line(CaptureProtocol::DirectShow);
    assert!(!pinned);
    let input = &windows[..windows.find("-i audio=Desk Mic").expect("by its name")];
    for asked in [
        "list_devices",
        "videorc",
        "sample_rate",
        "channels",
        "copyts",
    ] {
        assert!(!input.contains(asked), "{asked}: {input}");
    }
    let (linux, pinned) = line(CaptureProtocol::Pulse);
    assert!(linux.contains("-f pulse") && linux.contains("-i Desk Mic"));
    assert!(pinned, "the default microphone never slips in");
    for line in [windows, linux] {
        assert!(line.ends_with("-flush_packets 1 pipe:1"), "{line}");
    }
}

#[test]
fn only_a_named_device_is_opened() {
    let windows = crate::audio::windows_dshow_microphone_device_id("Desk Mic");
    assert_eq!(
        plain_device(&windows).unwrap(),
        ("Desk Mic".to_string(), CaptureProtocol::DirectShow)
    );
    let odd = crate::audio::windows_dshow_microphone_device_id("-i");
    assert!(plain_device(&odd).is_err());
    assert!(plain_device("microphone:avfoundation:0").is_err());
}

/// Gives one piece a read, then ends.
struct Reads(std::collections::VecDeque<Vec<u8>>);

impl Read for Reads {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let Some(piece) = self.0.pop_front() else {
            return Ok(0);
        };
        buffer[..piece.len()].copy_from_slice(&piece);
        Ok(piece.len())
    }
}

/// Relays `reads`, 20 ms apart and from 1.5 s on `late`, into a queue of `room`
/// pieces nobody empties.
fn relayed(
    reads: Vec<Vec<u8>>,
    room: usize,
    late: Duration,
) -> (Vec<AudioFrame>, AudioCaptureStats) {
    let opened = Instant::now();
    let mut pieces = steady(opened, reads.len() as u64 + 1);
    late_from(&mut pieces, opened + ms(1_500), late);
    let mut arrivals = pieces.iter().map(|piece| piece.arrival);
    let (output, frames) = mpsc::sync_channel(room);
    let stats = AudioCaptureStats::default();
    let ended = relay_pcm(
        Reads(reads.into()),
        ArrivalClock::new(opened),
        || arrivals.next().unwrap(),
        &output,
        &AtomicBool::new(false),
        &stats,
    );
    assert!(ended.unwrap_err().to_string().contains("stopped"));
    drop(output);
    (frames.iter().collect(), stats)
}

/// What the relay hands on of steady sound, split anywhere, that then ends.
#[test]
fn pcm_is_handed_on_with_its_span_until_it_ends() {
    let sound: Vec<u8> = (0..100 * PIECE * 2)
        .flat_map(|n| (n as f32 / 1.0e6).to_le_bytes())
        .collect();
    // An odd number of bytes: a read seldom ends with a sample.
    let reads = sound.chunks(7_683).map(<[u8]>::to_vec).collect();
    let (frames, stats) = relayed(reads, 200, Duration::ZERO);
    assert!(frames.len() > 40, "{}", frames.len());
    assert_eq!(stats.dropped_frames(), 0);
    assert!(!stats.hand_over_age().is_zero(), "the mix is told the age");
    let mut next = None;
    for frame in &frames {
        let (from, to) = frame.captured_within.expect("the span");
        assert!(from < frame.captured_at && frame.captured_at <= to);
        // Every sample once, in order.
        for sample in &frame.samples {
            let at = (sample * 1.0e6).round() as u64;
            assert!(next.is_none_or(|next| next == at), "{at}, not {next:?}");
            next = Some(at + 1);
        }
    }
    assert_eq!(next, Some(100 * PIECE * 2));
}

/// The mix takes nothing for a while: what does not fit is counted as lost, and
/// the reader goes on, so nothing old waits in the pipe.
#[test]
fn a_mix_that_takes_nothing_never_holds_the_reader_up() {
    let piece = vec![0_u8; PIECE as usize * 8];
    let (frames, stats) = relayed(vec![piece; 100], 16, Duration::ZERO);
    assert_eq!(frames.len(), 16);
    assert_eq!(stats.dropped_frames(), (100 - 51 - 16) * PIECE);
}

#[test]
fn the_mix_is_told_when_the_sound_comes_later() {
    let age = |late| {
        let piece = vec![0_u8; PIECE as usize * 8];
        relayed(vec![piece; 100], 200, late).1.hand_over_age()
    };
    let (usual, later) = (age(Duration::ZERO), age(ms(35)));
    let more = later.saturating_sub(usual);
    assert!(
        more >= ms(34) && more <= ms(36),
        "{usual:?}, then {later:?}"
    );
}
