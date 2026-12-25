use super::*;
use crate::frame_store::FrameStore;
use crate::protocol::{LinuxVaapiArgProfile, VideoPreset};
use crate::recording::{LinuxH264EncoderPreference, select_linux_h264_encoder};
use std::io::Read;

/// 86 KB a picture, so a full pipe holds about twelve.
const SIZE: (u32, u32) = (320, 180);
const PICTURE: usize = 320 * 180 * 3 / 2;
const FPS: u32 = 30;
/// What a hidden Screen, or a camera under its cover, shows.
const STILL: u8 = 255;

struct Take {
    files: Arc<LinuxFiles>,
    stores: Vec<CompositorFrameStore>,
    epoch: Arc<OnceLock<Instant>>,
    missed: Arc<AtomicU64>,
    main_encodes: Arc<AtomicBool>,
    hidden: Arc<AtomicBool>,
    directory: PathBuf,
    published: Arc<AtomicBool>,
}

impl Take {
    /// A Screen file and `cameras`, with a compositor that publishes 30 new
    /// pictures a second, each filled with its own number. While hidden it
    /// publishes [`STILL`] once.
    fn new(cameras: usize) -> Self {
        Self::with_queue(cameras, OWED_BYTES)
    }

    fn with_queue(cameras: usize, owed_bytes: usize) -> Self {
        let directory =
            std::env::temp_dir().join(format!("videorc-iso-linux-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let epoch = Arc::new(OnceLock::new());
        let mut files = LinuxFiles::new(
            std::iter::once(RecordingRole::Screen.into())
                .chain((0..cameras).map(SourceIsoFile::camera)),
            FPS,
            epoch.clone(),
            Arc::new(SourceIsoBatchStore::new(true, cameras)),
        );
        Arc::get_mut(&mut files).unwrap().owed_bytes = owed_bytes;
        let (missed, main_encodes) = (Arc::new(AtomicU64::new(0)), Arc::default());
        let (count, open): (_, Arc<AtomicBool>) = (missed.clone(), main_encodes);
        let encodes = open.clone();
        files.follow(MainRecording {
            encodes: Box::new(move || encodes.load(Ordering::Acquire)),
            picture_age: Box::new(Duration::default),
            missed_ticks: Box::new(move || count.load(Ordering::Acquire)),
        });
        let stores: Vec<CompositorFrameStore> = (0..=cameras)
            .map(|_| Arc::new(Mutex::new(FrameStore::new(2))))
            .collect();
        let published = Arc::new(AtomicBool::new(true));
        let hidden = Arc::new(AtomicBool::new(false));
        let (running, targets, hides) = (published.clone(), stores.clone(), hidden.clone());
        std::thread::spawn(move || {
            let started = Instant::now();
            let mut sequence = 0_u64;
            let mut was_hidden = false;
            while running.load(Ordering::Acquire) {
                sequence += 1;
                let hidden = hides.load(Ordering::Acquire);
                let shown = if hidden { STILL } else { sequence as u8 };
                let unchanged = hidden && was_hidden;
                was_hidden = hidden;
                for store in targets.iter().filter(|_| !unchanged) {
                    store.lock().unwrap().publish(
                        sequence,
                        SIZE.0,
                        SIZE.1,
                        CompositorPixelFormat::yuv420p_cpu_buffer(),
                        Instant::now(),
                        vec![shown; PICTURE],
                    );
                }
                let next = started + Duration::from_secs_f64(sequence as f64 / f64::from(FPS));
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        });
        Self {
            files,
            stores,
            epoch,
            missed,
            main_encodes: open,
            hidden,
            directory,
            published,
        }
    }

    /// Starts a file's writer and an "FFmpeg" that needs `each` per picture and
    /// answers with the pictures it read, by their number.
    fn file(&self, place: usize, each: Duration) -> (LinuxFileWriter, JoinHandle<Vec<u8>>) {
        let fifo = self.directory.join(format!("{place}.yuv"));
        crate::fifo::create(&fifo).unwrap();
        let writer = LinuxFileWriter::start(
            self.files.clone(),
            self.files.files[place].file,
            self.stores[place].clone(),
            SIZE,
            fifo.clone(),
        )
        .unwrap();
        let read_log = writer.log_reader();
        let reader = std::thread::spawn(move || {
            let mut pipe = File::open(fifo).unwrap();
            let mut picture = vec![0; PICTURE];
            let mut numbers = Vec::new();
            let mut held = 0;
            loop {
                match pipe.read(&mut picture[held..]).unwrap() {
                    0 => break,
                    count => held += count,
                }
                if held == PICTURE {
                    held = 0;
                    read_log(&format!("{ENCODER_TOOK_PICTURE}{}", numbers.len()));
                    numbers.push(picture[0]);
                    std::thread::sleep(each);
                }
            }
            assert_eq!(held, 0, "the file ends on a whole picture");
            numbers
        });
        (writer, reader)
    }
}

impl Drop for Take {
    fn drop(&mut self) {
        self.published.store(false, Ordering::Release);
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// Its encoder opens most of a second late and then needs time to catch up: the
/// file still has every picture from the take's first moment, and its length.
#[test]
fn a_file_whose_encoder_opens_late_keeps_every_moment() {
    let take = Take::new(1);
    std::thread::sleep(Duration::from_millis(100));
    let (mut writer, reader) = take.file(0, Duration::from_millis(10));
    let epoch = Instant::now();
    take.epoch.set(epoch).unwrap();
    let on_show = take.stores[0].lock().unwrap().latest().unwrap().sequence;
    std::thread::sleep(Duration::from_millis(800));
    take.main_encodes.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_millis(1200));
    writer.stop_at(epoch + Duration::from_secs(2));
    writer.join();
    let numbers = reader.join().unwrap();
    assert!((60..=61).contains(&numbers.len()), "{}", numbers.len());
    assert_eq!(writer.gave_way(), None);
    assert_eq!(writer.failure(), None);
    // On a busy computer the take itself begins late, so its first picture is
    // told from the one on show then. A file that waited for its encoder would
    // start about 24 pictures later.
    assert!(
        u64::from(numbers[0]) <= on_show + 4,
        "it starts with the take ({on_show}): {numbers:?}"
    );
    // Each picture stands at its own moment, all through the file.
    let first = usize::from(numbers[0]);
    let late = |(tick, number): (usize, &u8)| (first + tick).abs_diff(usize::from(*number));
    let most = numbers.iter().enumerate().map(late).max();
    assert!(most <= Some(4), "{numbers:?}");
}

/// An encoder at half speed: the file ends by itself with what it wrote, and
/// the healthy one beside it goes on to the last picture.
#[test]
fn a_file_that_cannot_keep_up_ends_alone_and_whole() {
    let take = Take::new(1);
    let (mut slow, slow_reader) = take.file(0, Duration::from_millis(66));
    let (mut good, good_reader) = take.file(1, Duration::ZERO);
    let epoch = Instant::now();
    take.epoch.set(epoch).unwrap();
    take.main_encodes.store(true, Ordering::Release);
    while epoch.elapsed() < Duration::from_secs(6) {
        take.files.check_pace(Instant::now());
        std::thread::sleep(Duration::from_millis(10));
    }
    for writer in [&slow, &good] {
        writer.stop_at(epoch + Duration::from_secs(6));
    }
    slow.join();
    good.join();
    let wrote = slow_reader.join().unwrap().len();
    assert_eq!(slow.gave_way(), Some(wrote as u64));
    assert!((30..120).contains(&wrote), "{wrote}");
    assert_eq!(good.gave_way(), None);
    // The picture due just as Stop comes may already be written.
    assert!((180..=181).contains(&good_reader.join().unwrap().len()));
    let active = take.files.batches.membership().active;
    assert!(!active[SCREEN], "its compositor leg stopped with it");
}

/// Stop does not wait for a file that is behind, and does not fail it.
#[test]
fn stop_waits_two_seconds_for_a_busy_encoder() {
    let take = Take::new(1);
    let (mut writer, reader) = take.file(0, Duration::from_millis(400));
    let epoch = Instant::now();
    take.epoch.set(epoch).unwrap();
    take.main_encodes.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_secs(1));
    let stopped = Instant::now();
    writer.stop_at(stopped);
    writer.join();
    assert!(stopped.elapsed() < STOP_DRAIN + LAST_PICTURE + Duration::from_millis(300));
    assert_eq!(writer.failure(), None);
    drop(reader);
    assert!((1..30).contains(&writer.gave_way().unwrap()));
}

/// Hide screen (or a camera's cover) comes and goes while the file's pictures
/// wait for its encoder: the still stands over just that span.
#[test]
fn a_still_keeps_its_place_among_waiting_pictures() {
    let take = Take::new(0);
    std::thread::sleep(Duration::from_millis(100));
    let (mut writer, reader) = take.file(0, Duration::from_millis(5));
    let epoch = Instant::now();
    take.epoch.set(epoch).unwrap();
    let edge = |hidden| {
        std::thread::sleep(Duration::from_millis(300));
        take.hidden.store(hidden, Ordering::Release);
        (epoch.elapsed().as_secs_f64() * f64::from(FPS)) as usize
    };
    let (hide, show) = (edge(true), edge(false));
    std::thread::sleep(Duration::from_millis(200));
    take.main_encodes.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_millis(700));
    writer.stop_at(Instant::now());
    writer.join();
    let numbers = reader.join().unwrap();
    let first = numbers.iter().position(|number| *number == STILL).unwrap();
    let last = numbers.iter().rposition(|number| *number == STILL).unwrap();
    let still = &numbers[first..=last];
    assert!(still.iter().all(|number| *number == STILL), "{numbers:?}");
    assert!(first.abs_diff(hide) <= 3, "{hide}: {numbers:?}");
    assert!(last.abs_diff(show) <= 3, "{show}: {numbers:?}");
    // What comes after it is new, never a picture from before.
    assert!(numbers[last + 1] > numbers[first - 1], "{numbers:?}");
}

/// The Screen is hidden while the queue is full. The still can't get in at once,
/// and it is the last picture for as long as the Screen stays hidden: it follows
/// as soon as there is room, though the file is still behind.
#[test]
fn a_still_a_full_queue_had_no_room_for_follows_at_once() {
    let take = Take::with_queue(0, 5 * PICTURE);
    let (mut writer, reader) = take.file(0, Duration::from_millis(25));
    let epoch = Instant::now();
    take.epoch.set(epoch).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    take.hidden.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_millis(500));
    take.main_encodes.store(true, Ordering::Release);
    let opened = (epoch.elapsed().as_secs_f64() * f64::from(FPS)) as usize;
    std::thread::sleep(Duration::from_millis(700));
    writer.stop_at(Instant::now());
    writer.join();
    let numbers = reader.join().unwrap();
    let first = numbers.iter().position(|number| *number == STILL);
    let first = first.unwrap_or(numbers.len());
    assert!(first <= opened + 6, "{opened}: {numbers:?}");
    assert!(numbers[first..].iter().all(|number| *number == STILL));
    assert!(numbers.len() >= 45, "no tick is left out: {numbers:?}");
}

/// Encoders open one after the other, Combined's first.
#[test]
fn each_file_waits_for_the_encoders_before_it() {
    let take = Take::new(2);
    let now = Instant::now();
    let may_open = |at| [0, 1, 2].map(|place| take.files.may_open(place, at));
    assert_eq!(may_open(now), [false; 3], "Combined's is not open yet");
    take.main_encodes.store(true, Ordering::Release);
    assert_eq!(may_open(now), [true, false, false]);
    let files = &take.files.files;
    files[0].turn_at.set(now).unwrap();
    files[0].encoder_open.store(true, Ordering::Release);
    assert_eq!(may_open(now), [true, true, false]);
    // A refused one, or one that takes too long, holds up nobody.
    files[1].turn_at.set(now).unwrap();
    assert_eq!(may_open(now + TURN_LIMIT), [true; 3]);
    files[1].encoder_refused.store(true, Ordering::Release);
    assert_eq!(may_open(now), [true; 3]);
    let take = Take::new(2);
    take.main_encodes.store(true, Ordering::Release);
    take.files.leave_out(RecordingRole::Screen.into());
    let may_open = [0, 1, 2].map(|place| take.files.may_open(place, now));
    assert_eq!(may_open, [true, true, false], "one that never started");
}

/// Combined misses pictures: the last camera's file goes, then the one before
/// it, and nothing goes for one bad second.
#[test]
fn files_give_way_to_the_main_recording_last_camera_first() {
    const NONE: [usize; 0] = [];
    let take = Take::new(2);
    let start = Instant::now();
    take.epoch.set(start).unwrap();
    for file in &take.files.files {
        file.encoder_open.store(true, Ordering::Release);
    }
    let gone = || -> Vec<usize> {
        let files = take.files.files.iter().enumerate();
        files
            .filter(|(_, file)| file.gives_way.load(Ordering::Acquire))
            .map(|(place, _)| place)
            .collect()
    };
    // Seconds after the start; the first three are the encoders'.
    let second = |at: u64, missed: u64| {
        take.missed.fetch_add(missed, Ordering::AcqRel);
        take.files.check_pace(start + Duration::from_secs(at));
        gone()
    };
    assert_eq!(second(1, 30), NONE);
    assert_eq!(second(3, 0), NONE);
    assert_eq!(second(4, 5), NONE, "a repeat now and then is normal");
    assert_eq!(second(5, 9), NONE, "one bad second");
    assert_eq!(second(6, 0), NONE);
    assert_eq!(second(7, 9), NONE);
    assert_eq!(second(8, 9), [2]);
    assert_eq!(second(9, 9), [2]);
    assert_eq!(second(10, 9), [1, 2]);
    assert_eq!(second(11, 9), [1, 2]);
    assert_eq!(second(12, 9), [0, 1, 2]);
    assert_eq!(second(13, 30), [0, 1, 2], "Combined is never one of them");
    // After Stop each file only finishes.
    let take = Take::new(1);
    take.epoch.set(start).unwrap();
    for file in &take.files.files {
        file.encoder_open.store(true, Ordering::Release);
        *file.end.lock().unwrap() = Some((start, 1));
        file.owed_ticks.store(900, Ordering::Release);
    }
    for at in 3..12 {
        take.missed.fetch_add(30, Ordering::AcqRel);
        take.files.check_pace(start + Duration::from_secs(at));
    }
    let kept = |file: &Arc<FileState>| !file.gives_way.load(Ordering::Acquire);
    assert!(take.files.files.iter().all(kept));
}

/// When an encoder of `speed` whose file opens `behind` seconds late is given up.
fn given_up_after(behind: f64, speed: f64) -> Option<f64> {
    let start = Instant::now();
    let mut lag = Lag::default();
    (0..600).map(|check| f64::from(check) / 10.0).find(|at| {
        // Whole pictures, as the queue counts them.
        let owed = ((behind + at * (1.0 - speed)).max(0.0) * 30.0).round() / 30.0;
        let now = start + Duration::from_secs_f64(*at);
        lag.lost(Duration::from_secs_f64(owed), now)
    })
}

#[test]
fn a_late_start_is_caught_up_and_only_a_slow_encoder_is_given_up() {
    for (behind, speed) in [
        (0.2, 1.0),
        (1.3, 1.1),
        (2.0, 1.15),
        (3.0, 1.25),
        (3.0, 1.03),
    ] {
        assert_eq!(
            given_up_after(behind, speed),
            None,
            "{behind} s at {speed}x"
        );
    }
    for (behind, speed, by) in [
        (0.1, 0.5, 3.0),
        (1.3, 0.9, 1.2),
        (0.1, 0.8, 6.0),
        (1.5, 1.0, 3.1),
    ] {
        let after = given_up_after(behind, speed).expect("given up");
        assert!(after <= by, "{behind} s at {speed}x: {after} s");
    }
    // One pause, made up for afterwards.
    let start = Instant::now();
    let mut lag = Lag::default();
    for (at, behind) in [
        (0, 0),
        (5_000, 1_300),
        (5_500, 1_250),
        (6_100, 1_100),
        (6_800, 900),
    ] {
        let now = start + Duration::from_millis(at);
        assert!(!lag.lost(Duration::from_millis(behind), now), "{at} ms");
    }
}

#[test]
fn a_full_queue_repeats_the_last_picture_and_drops_no_tick() {
    let mut owed = Owed::new(100);
    let queued = [0, 1, 2, 3, 4].map(|number| owed.push(Some(number), 40));
    assert_eq!(queued, [true, true, false, false, false]);
    owed.push(None, 0);
    assert_eq!((owed.ticks, owed.bytes), (6, 80));
    let mut wrote = Vec::new();
    while let Some(number) = owed.front().copied() {
        wrote.push(number);
        owed.wrote();
    }
    assert_eq!(wrote, [0, 1, 1, 1, 1, 1]);
    assert_eq!((owed.ticks, owed.bytes), (0, 0));
}

/// An encoder that does not open is known by FFmpeg's own line for it, never by
/// a driver's words.
#[test]
fn only_an_encoder_that_never_opened_is_left_out() {
    let take = Take::new(1);
    let (writer, _reader) = take.file(1, Duration::ZERO);
    let read_log = writer.log_reader();
    read_log("[error] [out#0/matroska @ 0x1] Error opening output: No space left on device");
    read_log("[error] [h264_vaapi @ 0x1] Failed to create encode pipeline context: 24");
    assert!(!writer.refused());
    read_log(
        "[error] [vost#0:0/h264_vaapi @ 0x1] Error while opening encoder - maybe incorrect parameters such as bit_rate, rate, width or height.",
    );
    assert!(writer.refused());
    read_log(&format!("{ENCODER_TOOK_PICTURE}0"));
    assert!(!writer.refused());
}

fn video(width: u32, height: u32) -> VideoSettings {
    VideoSettings {
        preset: VideoPreset::Custom,
        width,
        height,
        fps: 30,
        bitrate_kbps: 4500,
    }
}

fn vaapi(node: &str, profile: LinuxVaapiArgProfile) -> ResolvedFfmpegH264Encoder {
    let node = Some((PathBuf::from(node), profile));
    select_linux_h264_encoder(LinuxH264EncoderPreference::Auto, node, None).unwrap()
}

fn args(encoder: &ResolvedFfmpegH264Encoder, role: RecordingRole, shift_ms: i32) -> String {
    file_ffmpeg_args(
        Path::new("/tmp/v.yuv"),
        Some(Path::new("/tmp/a.f32le")),
        &video(1280, 720),
        role,
        Path::new("/tmp/take.mkv"),
        shift_ms,
        encoder,
    )
    .unwrap()
    .join(" ")
}

#[test]
fn a_file_is_dated_by_its_pictures_and_encodes_on_the_accepted_node() {
    let encoder = vaapi("/dev/dri/renderD129", LinuxVaapiArgProfile::Standard);
    assert_eq!(software_encoder_log(&encoder), None);
    let args = args(&encoder, RecordingRole::Camera, -40);
    for expected in [
        "-vaapi_device /dev/dri/renderD129",
        "-f f32le -ar 48000 -ac 2 -i /tmp/a.f32le",
        "-f rawvideo -pix_fmt yuv420p -video_size 1280x720 -framerate 30 -i /tmp/v.yuv",
        "[1:v]setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv,format=nv12,hwupload[v_main]",
        "-map [v_main]",
        "-c:v h264_vaapi",
        "-stats_enc_pre:v:0 pipe:2 -stats_enc_pre_fmt:v:0 videorc-iso-in={n}",
        "atrim=start=0.040",
        "-map 0:a? -metadata:s:a:0 title=Microphone",
    ] {
        assert!(args.contains(expected), "{expected}\n{args}");
    }
    assert!(!args.contains("-use_wallclock_as_timestamps"), "{args}");
    assert!(
        args.ends_with(
            "-shortest -f matroska -flush_packets 1 -cluster_time_limit 500 /tmp/take.mkv"
        ),
        "{args}"
    );
}

#[test]
fn a_quarantined_node_leaves_the_files_to_openh264_with_its_reason() {
    let reason = "renderD128 was quarantined after a previous probe hung the AMD driver";
    let encoder =
        select_linux_h264_encoder(LinuxH264EncoderPreference::Auto, None, Some(reason.into()))
            .unwrap();
    assert!(software_encoder_log(&encoder).unwrap().contains(reason));
    let args = args(&encoder, RecordingRole::Screen, 25);
    assert!(args.contains("-c:v libopenh264"), "{args}");
    assert!(
        !args.contains("vaapi") && !args.contains("hwupload"),
        "{args}"
    );
    assert!(args.contains("adelay=25:all=1"), "{args}");
    assert!(args.contains("title=System audio"), "{args}");
}
