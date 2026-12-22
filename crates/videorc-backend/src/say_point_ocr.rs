//! Plan 274 S4: reading the words on the screen for a spoken name, and
//! marking the one place they name.
//!
//! - **On demand only.** A name phrase asks plan 278 F1's screen side for
//!   the newest frame (refused while Hide screen is on) and reads it once.
//!   Nothing runs between phrases; one read at a time on one worker thread,
//!   and a second phrase while one waits replaces it.
//! - **macOS:** Apple Vision's `VNRecognizeTextRequest` through the
//!   Objective-C runtime (no Swift, no new crate), fed the capture's own
//!   `CVPixelBuffer` with `initWithCVPixelBuffer:options:` (no CPU copy);
//!   a frame with CPU bytes is put in a pixel buffer first. The fast level,
//!   with no language correction, warmed when names are turned on. Word
//!   boxes come from `boundingBoxForRange:error:` on each line's top
//!   candidate. The whole frame is read; a place word narrows the match,
//!   not the read.
//! - **Windows** (plan 274 S5): `Windows.Media.Ocr`, built into Windows
//!   10 and 11, in the user's profile languages (English when none of them
//!   has a text recognizer). The frame is the capture's CPU store, which
//!   Windows Graphics Capture keeps filling at least every 100 ms even while
//!   the D3D11 session draws the screen from its own capture
//!   (`should_read_back_cpu_preview`), so no texture is read back. It is
//!   box-filtered under `OcrEngine::MaxImageDimension` and copied into a
//!   `SoftwareBitmap`; word boxes are `OcrWord::BoundingRect`.
//! - **Linux** (plan 274 S5): the two PP-OCRv5 mobile networks on plan 278
//!   F3a's ONNX Runtime, downloaded through F3b's model store once names are
//!   chosen (`say_point_ppocr.rs` has the picture work). The frame is copied
//!   and let go before the read starts, so the capture never waits for it.
//!   At most [`platform::THREADS`] threads read, at a low priority, and they
//!   stop once the budget has passed.
//! - **A budget:** a read that takes longer than [`READ_BUDGET`] marks
//!   nothing: the plan's 300 ms, and 800 ms on Linux, where the processor
//!   does all the work (the coordinator's decision, 2026-12-22).
//!
//! Privacy (plan 274 §5): the words live in memory for one match and are
//! dropped; they are never logged, stored, sent, or shown. The private
//! "Didn't find" line quotes only the spoken words.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::protocol::PointLook;
use crate::say_point_match::{NameQuery, OcrLine};
use crate::screen_frames::{Refused, ScreenFrameView};
use crate::state::AppState;

/// Whether this computer can read the words on screen. On Linux, once its
/// model is here too ([`MODEL`]).
pub fn available() -> bool {
    #[cfg(target_os = "linux")]
    {
        crate::ml_runtime::present()
    }
    #[cfg(not(target_os = "linux"))]
    {
        cfg!(any(target_os = "macos", target_os = "windows"))
    }
}

/// The model store's name for what Linux reads with.
pub const MODEL: &str = "point-ocr";

/// The private "Didn't find" event (`{ "words": … }`), which the app shows
/// under the Point control for 3 s.
pub const NOT_FOUND_EVENT: &str = "point.notFound";

/// The longest a read may take before the phrase marks nothing.
pub const READ_BUDGET: Duration =
    Duration::from_millis(if cfg!(target_os = "linux") { 800 } else { 300 });

/// What came of a heard name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    Marked,
    /// No one clear match: nothing on stream, the private line in the app.
    NotFound,
    /// Point is off, names are off, or this computer reads no words.
    Ignored,
    /// No mark could show now: the scene on air has no screen, a takeover
    /// is on air, a performance check runs, or the screen is hidden. The
    /// screen is not read (Neon review, #3282).
    OffAir,
    /// No screen to read, or the screen is hidden.
    Refused(Refused),
    /// The read took longer than [`READ_BUDGET`], or a newer phrase took
    /// its place.
    TooSlow,
    /// The read failed.
    Failed,
}

/// Whether a Point mark could show on air now (the pointer aside): a
/// screen in the scene on air, no takeover, no check, not hidden.
async fn on_air(state: &AppState) -> bool {
    let hidden = state.screen_privacy.view().hidden;
    state.compositor.lock().await.point_marks_can_show(hidden)
}

/// Look for `query` on the screen now and mark it, or say it was not found.
/// Nothing is read while no mark could show, and nothing is marked or said
/// if Point, names or the screen on air went away during the read.
pub async fn find_and_mark(state: &AppState, query: NameQuery, look: Option<PointLook>) -> Named {
    let control = state.compositor.lock().await.point.clone();
    if !available() || !control.names_wanted() {
        return Named::Ignored;
    }
    if !on_air(state).await {
        return Named::OffAir;
    }
    let model = model_folder(state).await;
    let view = match crate::screen_frames::read_latest_screen(state).await {
        Ok(view) => view,
        Err(refused) => return Named::Refused(refused),
    };
    let read = match tokio::time::timeout(READ_BUDGET, read_words(view, model)).await {
        Ok(Some(read)) => read,
        Ok(None) | Err(_) => return Named::TooSlow,
    };
    let Ok(lines) = read.lines else {
        return Named::Failed;
    };
    // A hide during the read: what was read is dropped, and nothing marks.
    if !read.still_shown {
        return Named::Refused(Refused::Hidden);
    }
    let pointer = control.latest_pointer().map(|point| (point.x, point.y));
    let found = crate::say_point_match::find(&query, &lines, pointer);
    drop(lines);
    if !control.names_wanted() {
        return Named::Ignored;
    }
    if !on_air(state).await {
        return Named::OffAir;
    }
    match found {
        Some(rect) => {
            let heard = control.mark_named(rect, look, Instant::now());
            if heard == crate::say_point::Heard::Marked {
                Named::Marked
            } else {
                Named::Ignored
            }
        }
        None => {
            state.emit_event(
                NOT_FOUND_EVENT,
                serde_json::json!({ "words": query.spoken() }),
            );
            Named::NotFound
        }
    }
}

/// One read's answer: the lines, and whether the screen was still shown in
/// the same span when the read ended.
struct Read {
    lines: Result<Vec<OcrLine>, String>,
    still_shown: bool,
}

/// Read the words of `view` on the worker. `None` when a newer read took
/// this one's place before it began.
async fn read_words(view: ScreenFrameView, model: Option<PathBuf>) -> Option<Read> {
    let (reply, answer) = tokio::sync::oneshot::channel();
    let ask = Ask {
        model,
        until: Instant::now() + READ_BUDGET,
    };
    worker::submit(view, ask, reply);
    answer.await.ok()
}

/// What a read needs besides the frame; only Linux looks at it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Ask {
    /// The model's checked files, if they are here.
    model: Option<PathBuf>,
    /// Nobody waits for the words after this.
    until: Instant,
}

async fn model_folder(state: &AppState) -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        state.models.verified_folder(MODEL).await
    } else {
        None
    }
}

/// Warm the reader (macOS compiles its model on the first request, Linux
/// loads its files), when names are turned on and when Linux's model was
/// asked for: that one is waited for. On Linux, names turned off or a model
/// removed lets the loaded model go. Returns at once.
pub fn warm(state: &AppState) {
    if !available() {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        if cfg!(target_os = "linux") {
            state.models.settled(MODEL).await;
        }
        let model = model_folder(&state).await;
        let wanted = state.compositor.lock().await.point.names_wanted();
        if cfg!(target_os = "linux") {
            worker::warm(model.filter(|_| wanted));
        } else if wanted {
            worker::warm(None);
        }
    });
}

/// A 1080p page with the line of `point-warm-up.png` all over it, for the
/// first, throwaway read.
#[cfg(any(target_os = "windows", target_os = "linux"))]
fn warm_up_page() -> Option<crate::screen_frames::BgraImage> {
    const SIZE: (u32, u32) = (1920, 1080);
    /// The line alone, without the cut one under it.
    const LINE: u32 = 30;
    let words = image::load_from_memory(include_bytes!("../assets/point-warm-up.png")).ok()?;
    // Grey, so its bytes are BGRA too.
    let line = words.crop_imm(0, 0, words.width(), LINE).to_rgba8();
    let mut page = image::RgbaImage::from_pixel(SIZE.0, SIZE.1, *line.get_pixel(0, 0));
    for y in (0..SIZE.1).step_by(LINE as usize * 2) {
        for x in (0..SIZE.0).step_by(line.width() as usize) {
            image::imageops::replace(&mut page, &line, i64::from(x), i64::from(y));
        }
    }
    Some(crate::screen_frames::BgraImage {
        width: SIZE.0,
        height: SIZE.1,
        bytes: page.into_raw(),
    })
}

mod worker {
    use std::sync::{Condvar, Mutex, OnceLock};

    use super::{Ask, Read};
    use crate::screen_frames::ScreenFrameView;

    type Reply = tokio::sync::oneshot::Sender<Read>;

    enum Job {
        Read(ScreenFrameView, Ask, Reply),
        Warm(Option<std::path::PathBuf>),
    }

    /// One waiting job: a newer one replaces it (latest wins).
    struct Queue {
        job: Mutex<Option<Job>>,
        ready: Condvar,
    }

    fn queue() -> &'static Queue {
        static QUEUE: OnceLock<&'static Queue> = OnceLock::new();
        QUEUE.get_or_init(|| {
            let queue: &'static Queue = Box::leak(Box::new(Queue {
                job: Mutex::new(None),
                ready: Condvar::new(),
            }));
            let spawned = std::thread::Builder::new()
                .name("videorc-point-ocr".to_string())
                .spawn(move || run(queue));
            if let Err(error) = spawned {
                tracing::warn!(%error, "Point could not start its word reader");
            }
            queue
        })
    }

    fn put(job: Job) {
        let queue = queue();
        let mut waiting = queue.job.lock().unwrap_or_else(|p| p.into_inner());
        // A replaced read's caller hears nothing back: its phrase is stale.
        *waiting = Some(job);
        queue.ready.notify_one();
    }

    pub(super) fn submit(view: ScreenFrameView, ask: Ask, reply: Reply) {
        put(Job::Read(view, ask, reply));
    }

    pub(super) fn warm(model: Option<std::path::PathBuf>) {
        // Linux loads its model here, which can come or go; a reader that has
        // it does nothing. The others warm once per process.
        use std::sync::atomic::{AtomicBool, Ordering};
        static WARMED: AtomicBool = AtomicBool::new(false);
        if cfg!(target_os = "linux") && model.is_none() {
            // Nothing to load, and nothing to let go before the first warm-up.
            if !WARMED.load(Ordering::Relaxed) {
                return;
            }
        } else if WARMED.swap(true, Ordering::Relaxed) && cfg!(not(target_os = "linux")) {
            return;
        }
        let queue = queue();
        let mut waiting = queue.job.lock().unwrap_or_else(|p| p.into_inner());
        // A phrase that waits warms the reader as it is read.
        if waiting.is_none() {
            *waiting = Some(Job::Warm(model));
            queue.ready.notify_one();
        }
    }

    fn run(queue: &'static Queue) {
        let mut reader = super::platform::Reader::new();
        loop {
            let job = {
                let mut waiting = queue.job.lock().unwrap_or_else(|p| p.into_inner());
                loop {
                    if let Some(job) = waiting.take() {
                        break job;
                    }
                    waiting = queue.ready.wait(waiting).unwrap_or_else(|p| p.into_inner());
                }
            };
            match job {
                Job::Warm(model) => reader.warm(model.as_deref()),
                Job::Read(view, ask, reply) => {
                    let shown = view.shown();
                    // The reader lets the frame go: nothing is kept.
                    let lines = reader.read(view, &ask);
                    let still_shown = shown.still_shown();
                    let _ = reply.send(Read { lines, still_shown });
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod platform {
    use crate::say_point_match::OcrLine;
    use crate::screen_frames::ScreenFrameView;

    /// No reader on this platform.
    pub(super) struct Reader;

    impl Reader {
        pub(super) fn new() -> Self {
            Self
        }

        pub(super) fn warm(&mut self, _model: Option<&std::path::Path>) {}

        pub(super) fn read(
            &mut self,
            _view: ScreenFrameView,
            _ask: &super::Ask,
        ) -> Result<Vec<OcrLine>, String> {
            Err("Videorc can't read the screen on this computer.".to_string())
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use ort::session::Session;
    use ort::value::TensorRef;

    use crate::say_point_match::OcrLine;
    use crate::say_point_ppocr::{self as ppocr, Input};
    use crate::screen_frames::{BgraImage, ScreenFrameView};

    /// The most threads a read uses (the coordinator's decision, 2026-12-22).
    pub(super) const THREADS: usize = 4;
    /// Below the capture, the encoder and the app, which must not wait.
    const NICE: libc::c_int = 10;
    /// A 4K frame is read as it is; a larger one is box-filtered to this.
    const MAX_READ_SIDE: u32 = 3840;

    const FAILED: &str = "Reading the screen failed.";
    const LATE: &str = "Reading the screen took too long.";
    const NO_MODEL: &str = "What reads the screen isn't downloaded.";

    struct Model {
        folder: PathBuf,
        detector: Session,
        /// One for each thread: a session does one line at a time.
        recognisers: Vec<Session>,
        characters: Vec<String>,
    }

    impl Model {
        fn load(folder: &Path) -> Result<Self, String> {
            let runtime = crate::ml_runtime::runtime().map_err(|why| why.reason())?;
            let threads =
                std::thread::available_parallelism().map_or(1, |it| it.get().min(THREADS));
            // The detector's threads are done before the lines are read.
            let detector = runtime.file_session(&folder.join("det.onnx"), threads)?;
            let recognisers = (0..threads)
                .map(|_| runtime.file_session(&folder.join("rec.onnx"), 1))
                .collect::<Result<Vec<_>, _>>()?;
            let table = recognisers[0]
                .metadata()
                .ok()
                .and_then(|metadata| metadata.custom("character"))
                .ok_or_else(|| "the model names no characters".to_string())?;
            Ok(Self {
                folder: folder.to_path_buf(),
                detector,
                recognisers,
                characters: ppocr::characters(&table),
            })
        }

        fn read(&mut self, frame: &BgraImage, until: Instant) -> Result<Vec<OcrLine>, String> {
            let seen = ppocr::detect_input(frame).ok_or(FAILED)?;
            let (shape, map) = run(&mut self.detector, &seen.input)?;
            if shape.last() != Some(&(seen.input.width as i64)) {
                return Err(FAILED.to_string());
            }
            let regions = ppocr::regions(&map, seen.input.width, seen.picture);
            // The longest first, so no thread is left alone with one at the
            // end.
            let mut order: Vec<usize> = (0..regions.len()).collect();
            order.sort_by(|&a, &b| regions[b].w.total_cmp(&regions[a].w));
            let next = AtomicUsize::new(0);
            let characters = &self.characters;
            let read_some = |session: &mut Session| -> Result<Vec<(usize, OcrLine)>, String> {
                let mut lines = Vec::new();
                while let Some(&index) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if Instant::now() >= until {
                        return Err(LATE.to_string());
                    }
                    let region = &regions[index];
                    let Some(input) = ppocr::recognise_input(frame, region) else {
                        continue;
                    };
                    let (shape, scores) = run(session, &input)?;
                    if shape.last() != Some(&(characters.len() as i64)) {
                        return Err(FAILED.to_string());
                    }
                    if let Some(line) = ppocr::line(&scores, characters, region) {
                        lines.push((index, line));
                    }
                }
                Ok(lines)
            };
            let mut lines = std::thread::scope(|scope| {
                let readers = self
                    .recognisers
                    .iter_mut()
                    .map(|session| {
                        std::thread::Builder::new()
                            .name("videorc-point-line".to_string())
                            .spawn_scoped(scope, || read_some(session))
                            .map_err(|_| FAILED.to_string())
                    })
                    .collect::<Vec<_>>();
                let mut lines = Vec::new();
                for reader in readers {
                    lines.extend(reader?.join().map_err(|_| FAILED.to_string())??);
                }
                Ok::<_, String>(lines)
            })?;
            // From the top down, as they were found.
            lines.sort_by_key(|&(index, _)| index);
            Ok(lines.into_iter().map(|(_, line)| line).collect())
        }
    }

    /// The network's one answer to its one picture.
    fn run(session: &mut Session, input: &Input) -> Result<(Vec<i64>, Vec<f32>), String> {
        let shape = [1, 3, input.height, input.width];
        let picture = TensorRef::from_array_view((shape, input.data.as_slice()))
            .map_err(|_| FAILED.to_string())?;
        let answer = session
            .run(ort::inputs![picture])
            .map_err(|_| FAILED.to_string())?;
        let (shape, values) = answer[0]
            .try_extract_tensor::<f32>()
            .map_err(|_| FAILED.to_string())?;
        Ok((shape.to_vec(), values.to_vec()))
    }

    /// Lives on the word reader's own thread.
    pub(super) struct Reader {
        model: Option<Model>,
    }

    impl Reader {
        pub(super) fn new() -> Self {
            // SAFETY: no memory is involved. On Linux 0 is this thread alone;
            // the threads it starts take its priority.
            let set = unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, NICE) };
            if set != 0 {
                tracing::debug!("Point's word reader kept the normal priority");
            }
            Self { model: None }
        }

        /// The model in `folder`, loaded once; a removed one is let go.
        fn model(&mut self, folder: Option<&Path>) -> Result<&mut Model, String> {
            let folder = match folder {
                Some(folder) => folder,
                None => {
                    self.model = None;
                    return Err(NO_MODEL.to_string());
                }
            };
            if self
                .model
                .as_ref()
                .is_none_or(|model| model.folder != folder)
            {
                self.model = None;
                let model = Model::load(folder).inspect_err(|why| {
                    tracing::warn!(%why, "Point's word reader did not load");
                })?;
                self.model = Some(model);
            }
            self.model.as_mut().ok_or_else(|| FAILED.to_string())
        }

        /// Loads the model before a phrase, and reads once with it. `None`
        /// lets a loaded one go.
        pub(super) fn warm(&mut self, folder: Option<&Path>) {
            if self
                .model
                .as_ref()
                .is_some_and(|model| Some(model.folder.as_path()) == folder)
            {
                return;
            }
            let until = Instant::now() + super::READ_BUDGET * 10;
            if let (Ok(model), Some(picture)) = (self.model(folder), super::warm_up_page()) {
                let _ = model.read(&picture, until);
            }
        }

        pub(super) fn read(
            &mut self,
            view: ScreenFrameView,
            ask: &super::Ask,
        ) -> Result<Vec<OcrLine>, String> {
            let model = self.model(ask.model.as_deref())?;
            let frame = view
                .bgra(MAX_READ_SIDE)
                .map_err(|_| "The screen's frame could not be read.".to_string())?;
            // The capture has its frame back before the read starts.
            drop(view);
            model.read(&frame, ask.until)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Set on the Linux CI job, where the runtime and the model must be.
        const REQUIRE_ENV: &str = "VIDEORC_REQUIRE_POINT_OCR";

        /// `pnpm point-ocr:fetch`'s copy, or `None` where it wasn't run.
        fn model_folder() -> Option<PathBuf> {
            let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/point-ocr");
            let here = folder.join("rec.onnx").is_file() && crate::ml_runtime::present();
            if !here {
                assert!(
                    std::env::var_os(REQUIRE_ENV).is_none(),
                    "no model or runtime: run `pnpm onnxruntime:fetch` and `pnpm point-ocr:fetch`"
                );
                eprintln!("skipped: run `pnpm onnxruntime:fetch` and `pnpm point-ocr:fetch`");
            }
            here.then_some(folder)
        }

        fn terminal() -> BgraImage {
            let png = include_bytes!("../tests/fixtures/point/terminal-error-1080p.png");
            let image = image::load_from_memory(png).expect("png").to_rgba8();
            let (width, height) = image.dimensions();
            let mut bytes = image.into_raw();
            for pixel in bytes.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            BgraImage {
                width,
                height,
                bytes,
            }
        }

        fn later() -> Instant {
            Instant::now() + std::time::Duration::from_secs(60)
        }

        /// The plan's adapter test on Linux: the checked-in 1080p terminal
        /// error, read, finds rustc's error near the top left.
        #[test]
        fn the_terminal_screenshot_reads_its_error() {
            let Some(folder) = model_folder() else {
                return;
            };
            let mut model = Model::load(&folder).expect("model");
            let lines = model.read(&terminal(), later()).expect("read");
            super::super::tests::assert_the_mismatched_types_error(&lines);
            assert!(model.recognisers.len() <= THREADS);
            // Past its time it stops instead of finishing.
            assert_eq!(
                model.read(&terminal(), Instant::now()),
                Err(LATE.to_string())
            );
        }

        /// A read gives the capture's frame back before it starts, and works
        /// below normal priority.
        #[test]
        fn a_captured_frame_is_read_from_a_copy() {
            let Some(folder) = model_folder() else {
                return;
            };
            let frame = terminal();
            let mut store = crate::frame_store::FrameStore::<
                crate::preview_screen::PreviewScreenPixelFormat,
            >::new(1);
            let frame = store.publish(
                1,
                frame.width,
                frame.height,
                crate::preview_screen::PreviewScreenPixelFormat::Bgra8,
                Instant::now(),
                frame.bytes,
            );
            let view = ScreenFrameView::new(
                frame,
                0,
                std::sync::Arc::new(crate::screen_privacy::ScreenPrivacyGate::default()),
            );
            let mut reader = Reader::new();
            // SAFETY: reads this thread's priority.
            let nice = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
            assert!(nice >= NICE, "nice {nice}");
            reader.warm(Some(&folder));
            let ask = super::super::Ask {
                model: Some(folder),
                until: later(),
            };
            let lines = reader.read(view, &ask).expect("read");
            super::super::tests::assert_the_mismatched_types_error(&lines);
        }

        #[test]
        fn without_its_model_a_read_says_so() {
            assert_eq!(
                Reader { model: None }.model(None).err().as_deref(),
                Some(NO_MODEL)
            );
        }

        #[test]
        fn a_model_that_is_removed_leaves_the_memory() {
            let Some(folder) = model_folder() else {
                return;
            };
            let mut reader = Reader { model: None };
            reader.warm(Some(&folder));
            assert!(reader.model.is_some());
            reader.warm(None);
            assert!(reader.model.is_none());
        }

        /// The first read after the warm-up is within the budget, as on
        /// Windows: timed, so it runs alone in its own Linux CI step.
        #[test]
        #[ignore = "timed: run it alone"]
        fn a_warm_read_alone_is_in_budget() {
            let folder = model_folder().expect("the model");
            let mut reader = Reader::new();
            let started = Instant::now();
            reader.warm(Some(&folder));
            let warm = started.elapsed();
            let frame = terminal();
            let model = reader.model(Some(&folder)).expect("model");
            let took: Vec<_> = (0..3)
                .map(|_| {
                    let started = Instant::now();
                    model.read(&frame, later()).expect("read");
                    started.elapsed()
                })
                .collect();
            println!("Linux warmed in {warm:?}, then read the 1080p shot in {took:?}");
            assert!(took[0] < super::super::READ_BUDGET, "took {took:?}");
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use windows::Foundation::IMemoryBufferReference;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapBufferAccessMode, BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Win32::System::WinRT::{
        IMemoryBufferByteAccess, RO_INIT_MULTITHREADED, RoInitialize,
    };
    use windows::core::{HSTRING, Interface};

    use crate::say_point_match::{FracRect, OcrLine, OcrWord};
    use crate::screen_frames::ScreenFrameView;

    /// The read is box-filtered at most this large, under the engine's own
    /// limit (`OcrEngine::MaxImageDimension`).
    const MAX_READ_SIDE: u32 = 2560;

    pub(super) const NO_LANGUAGE: &str =
        "Reading the screen needs Windows' text recognition for one of your languages.";

    pub(super) struct Reader {
        engine: Option<OcrEngine>,
    }

    impl Reader {
        pub(super) fn new() -> Self {
            // The process holds the MTA (`windows_com_lifetime`); a test
            // thread joins it here. Already joined is fine.
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            Self { engine: None }
        }

        fn engine(&mut self) -> Result<&OcrEngine, String> {
            if self.engine.is_none() {
                let engine = OcrEngine::TryCreateFromUserProfileLanguages()
                    .or_else(|_| {
                        let english = Language::CreateLanguage(&HSTRING::from("en-US"))?;
                        OcrEngine::TryCreateFromLanguage(&english)
                    })
                    .map_err(|_| NO_LANGUAGE.to_string())?;
                self.engine = Some(engine);
            }
            self.engine
                .as_ref()
                .ok_or_else(|| "Reading the screen is unavailable.".to_string())
        }

        /// Before a phrase: the language's dictionary is brought in from the
        /// disk, then a whole screen of words is read and thrown away, which
        /// loads the engine.
        pub(super) fn warm(&mut self, _model: Option<&std::path::Path>) {
            let _ = self.read_warm_up();
        }

        pub(super) fn read_warm_up(&mut self) -> Result<Vec<OcrLine>, String> {
            let language = self
                .engine()?
                .RecognizerLanguage()
                .and_then(|language| language.LanguageTag())
                .map(|tag| tag.to_string_lossy())
                .unwrap_or_default();
            page_in_dictionary(&language);
            let page = super::warm_up_page()
                .ok_or_else(|| "The warm-up picture did not open.".to_string())?;
            self.read_bgra(page.width, page.height, &page.bytes)
        }

        pub(super) fn read(
            &mut self,
            view: ScreenFrameView,
            _ask: &super::Ask,
        ) -> Result<Vec<OcrLine>, String> {
            let largest = OcrEngine::MaxImageDimension()
                .unwrap_or(MAX_READ_SIDE)
                .clamp(64, MAX_READ_SIDE);
            let image = view
                .bgra(largest)
                .map_err(|_| "The screen's frame could not be read.".to_string())?;
            self.read_bgra(image.width, image.height, &image.bytes)
        }

        /// Read tight BGRA rows.
        pub(super) fn read_bgra(
            &mut self,
            width: u32,
            height: u32,
            bgra: &[u8],
        ) -> Result<Vec<OcrLine>, String> {
            let bitmap = software_bitmap(width, height, bgra)
                .map_err(|_| "The screen's frame could not be read.".to_string())?;
            let engine = self.engine()?;
            let result = engine
                .RecognizeAsync(&bitmap)
                .and_then(|operation| operation.join())
                .map_err(|_| "Reading the screen failed.".to_string())?;
            let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
            let frac = |x: f32, y: f32, width: f32, height: f32| FracRect {
                x: f64::from(x) / w,
                y: f64::from(y) / h,
                w: f64::from(width) / w,
                h: f64::from(height) / h,
            };
            let mut lines = Vec::new();
            let read_lines = result
                .Lines()
                .map_err(|_| "Reading the screen failed.".to_string())?;
            for line in read_lines {
                let Ok(words_read) = line.Words() else {
                    continue;
                };
                let mut words = Vec::new();
                for word in words_read {
                    let (Ok(text), Ok(rect)) = (word.Text(), word.BoundingRect()) else {
                        continue;
                    };
                    words.push(OcrWord {
                        text: text.to_string_lossy(),
                        rect: frac(rect.X, rect.Y, rect.Width, rect.Height),
                    });
                }
                if let Some(rect) = union(&words) {
                    lines.push(OcrLine { words, rect });
                }
            }
            Ok(lines)
        }
    }

    /// Reads the language's spelling dictionary once, so it is in memory
    /// before the first phrase. The engine maps that file (13 MB for
    /// en-US) and touches the pages of each word it looks up, so words it
    /// had not met since the computer started waited for the disk: 440 to
    /// 485 ms for a page on a cold hosted runner, whatever was read before
    /// it, against 25 to 90 ms with the file read first. Returns the bytes
    /// read; none found only means a slower first phrase.
    fn page_in_dictionary(language: &str) -> u64 {
        let Some(windows) = std::env::var_os("SystemRoot") else {
            return 0;
        };
        let folder = std::path::Path::new(&windows).join("Globalization\\ELS\\SpellDictionaries");
        let Ok(entries) = std::fs::read_dir(folder) else {
            return 0;
        };
        entries
            .flatten()
            .filter(|entry| is_dictionary_of(&entry.file_name().to_string_lossy(), language))
            .filter_map(|entry| std::fs::File::open(entry.path()).ok())
            .filter_map(|file| {
                let mut file = std::io::BufReader::with_capacity(1 << 20, file);
                std::io::copy(&mut file, &mut std::io::sink()).ok()
            })
            .sum()
    }

    /// `MsSp7en-US.lex` is a dictionary of `en-US`, and of any other English.
    fn is_dictionary_of(file: &str, language: &str) -> bool {
        let primary = |tag: &str| tag.split('-').next().unwrap_or_default().to_lowercase();
        let file = file.to_lowercase();
        let of = file
            .strip_prefix("mssp7")
            .and_then(|rest| rest.strip_suffix(".lex"));
        !language.is_empty() && of.is_some_and(|of| primary(of) == primary(language))
    }

    /// The box around every word of a line (Windows gives words, not lines).
    pub(super) fn union(words: &[OcrWord]) -> Option<FracRect> {
        let first = words.first()?.rect;
        let (mut left, mut top) = (first.x, first.y);
        let (mut right, mut bottom) = (first.x + first.w, first.y + first.h);
        for word in &words[1..] {
            left = left.min(word.rect.x);
            top = top.min(word.rect.y);
            right = right.max(word.rect.x + word.rect.w);
            bottom = bottom.max(word.rect.y + word.rect.h);
        }
        Some(FracRect {
            x: left,
            y: top,
            w: right - left,
            h: bottom - top,
        })
    }

    /// Tight BGRA rows in a new `SoftwareBitmap`, row by row into its plane.
    fn software_bitmap(
        width: u32,
        height: u32,
        bgra: &[u8],
    ) -> windows::core::Result<SoftwareBitmap> {
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 || bgra.len() < w * h * 4 {
            return Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_INVALIDARG,
            ));
        }
        let bitmap = SoftwareBitmap::Create(BitmapPixelFormat::Bgra8, width as i32, height as i32)?;
        {
            let buffer = bitmap.LockBuffer(BitmapBufferAccessMode::Write)?;
            let plane = buffer.GetPlaneDescription(0)?;
            let reference: IMemoryBufferReference = buffer.CreateReference()?;
            let access: IMemoryBufferByteAccess = reference.cast()?;
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut capacity = 0_u32;
            unsafe { access.GetBuffer(&mut data, &mut capacity)? };
            let (start, stride) = (
                plane.StartIndex.max(0) as usize,
                plane.Stride.max(0) as usize,
            );
            if data.is_null()
                || stride < w * 4
                || start + stride * (h - 1) + w * 4 > capacity as usize
            {
                return Err(windows::core::Error::from_hresult(
                    windows::Win32::Foundation::E_UNEXPECTED,
                ));
            }
            for row in 0..h {
                // SAFETY: the plane holds `h` rows `stride` apart from
                // `start`, checked against `capacity` above, and the source
                // row is in `bgra` (checked against `w * h * 4`).
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        bgra.as_ptr().add(row * w * 4),
                        data.add(start + row * stride),
                        w * 4,
                    );
                }
            }
            // The reference goes before the lock (`Close` on drop).
            drop(access);
            let _ = reference.Close();
            let _ = buffer.Close();
        }
        Ok(bitmap)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The terminal shot as tight BGRA.
        fn terminal_bgra() -> (u32, u32, Vec<u8>) {
            let png = include_bytes!("../tests/fixtures/point/terminal-error-1080p.png");
            let image = image::load_from_memory(png).expect("png").to_rgba8();
            let (width, height) = image.dimensions();
            assert_eq!((width, height), (1920, 1080));
            let mut bgra = image.into_raw();
            for pixel in bgra.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            (width, height, bgra)
        }

        /// The plan's adapter test on Windows: the checked-in 1080p
        /// terminal error, read, finds rustc's error near the top left.
        #[test]
        fn the_terminal_screenshot_reads_its_error() {
            let (width, height, bgra) = terminal_bgra();
            let lines = Reader::new().read_bgra(width, height, &bgra).expect("read");
            super::super::tests::assert_the_mismatched_types_error(&lines);
        }

        #[test]
        fn the_dictionary_is_the_languages_own() {
            assert!(is_dictionary_of("MsSp7en-US.lex", "en-US"));
            assert!(is_dictionary_of("MsSp7en-US.lex", "en-GB"));
            assert!(!is_dictionary_of("MsSp7en-US.lex", "de-DE"));
            assert!(!is_dictionary_of("MsSp7en-US.lex", ""));
            assert!(!is_dictionary_of("MsSp7en-US.sub", "en-US"));
            assert!(!is_dictionary_of("other-en-US.lex", "en-US"));
        }

        /// The first read after the warm-up is within the budget: it is the
        /// first name the creator says. Beside the rest of the suite it
        /// times the other tests (1.3 s on the hosted runner), so it runs
        /// alone, in its own Windows CI step.
        #[test]
        #[ignore = "timed: run it alone"]
        fn a_warm_read_alone_is_in_budget() {
            let (width, height, bgra) = terminal_bgra();
            let started = std::time::Instant::now();
            let mut reader = Reader::new();
            let warmed = reader.read_warm_up().expect("warm-up");
            let warm = started.elapsed();
            let words: usize = warmed.iter().map(|line| line.words.len()).sum();
            let mut read = |width, height, bgra: &[u8]| {
                let started = std::time::Instant::now();
                reader.read_bgra(width, height, bgra).expect("read");
                started.elapsed()
            };
            let took = [(); 3].map(|()| read(width, height, &bgra));
            // A screen of another size, for the first time.
            let picture = image::RgbaImage::from_raw(width, height, bgra).expect("picture");
            let mut larger = image::RgbaImage::new(2560, 1440);
            image::imageops::replace(&mut larger, &picture, 0, 0);
            let other = read(2560, 1440, larger.as_raw());
            println!(
                "Windows warmed in {warm:?} on {words} words, then read the 1080p shot in \
                 {took:?} and a 1440p one in {other:?}; en-US dictionary: {} bytes",
                page_in_dictionary("en-US")
            );
            assert!(words > 100, "the warm-up read {words} words");
            assert!(took[0] < super::super::READ_BUDGET, "took {took:?}");
            assert!(other < super::super::READ_BUDGET, "1440p took {other:?}");
        }

        /// A CPU frame from the capture's store (what Windows Graphics
        /// Capture publishes, also while the D3D11 session draws) is read.
        #[test]
        fn a_captured_cpu_frame_is_read() {
            let (width, height, bgra) = terminal_bgra();
            let mut store = crate::frame_store::FrameStore::<
                crate::preview_screen::PreviewScreenPixelFormat,
            >::new(1);
            let frame = store.publish(
                1,
                width,
                height,
                crate::preview_screen::PreviewScreenPixelFormat::Bgra8,
                std::time::Instant::now(),
                bgra,
            );
            let view = ScreenFrameView::new(
                frame,
                0,
                std::sync::Arc::new(crate::screen_privacy::ScreenPrivacyGate::default()),
            );
            let lines = Reader::new()
                .read(view, &super::super::tests::ask())
                .expect("read");
            super::super::tests::assert_the_mismatched_types_error(&lines);
        }

        #[test]
        fn a_line_is_the_box_around_its_words() {
            let word = |x: f64, y: f64, w: f64, h: f64| OcrWord {
                text: "w".to_string(),
                rect: FracRect { x, y, w, h },
            };
            let rect =
                union(&[word(0.1, 0.2, 0.1, 0.05), word(0.3, 0.19, 0.2, 0.07)]).expect("box");
            assert!((rect.x - 0.1).abs() < 1e-9 && (rect.y - 0.19).abs() < 1e-9);
            assert!((rect.w - 0.4).abs() < 1e-9 && (rect.h - 0.07).abs() < 1e-9);
            assert!(union(&[]).is_none());
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ptr::NonNull;

    use objc2::encode::{Encode, Encoding};
    use objc2::msg_send;
    use objc2::rc::{Allocated, Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_core_foundation::CFRetained;
    use objc2_core_video::{
        CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddress,
        CVPixelBufferGetBytesPerRow, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
        CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
    };
    use objc2_foundation::{NSArray, NSDictionary, NSError, NSString};

    use crate::say_point_match::{FracRect, OcrLine, OcrWord};
    use crate::screen_frames::ScreenFrameView;

    #[link(name = "Vision", kind = "framework")]
    unsafe extern "C" {}

    /// `VNRequestTextRecognitionLevelFast`.
    const LEVEL_FAST: isize = 1;
    /// `VNRequestTextRecognitionLevelAccurate`.
    #[cfg(test)]
    const LEVEL_ACCURATE: isize = 0;
    /// A frame with CPU bytes is read at most this large.
    const MAX_READ_SIDE: u32 = 2560;

    /// `CGRect`, by value through the runtime.
    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    struct Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    unsafe impl Encode for Rect {
        const ENCODING: Encoding = Encoding::Struct(
            "CGRect",
            &[
                Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]),
                Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]),
            ],
        );
    }

    /// `NSRange`, by value through the runtime.
    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    struct Range {
        location: usize,
        length: usize,
    }

    unsafe impl Encode for Range {
        const ENCODING: Encoding =
            Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
    }

    /// Vision's lower-left normalised box as a top-left [`FracRect`].
    fn frac(rect: Rect) -> FracRect {
        FracRect {
            x: rect.x,
            y: 1.0 - rect.y - rect.height,
            w: rect.width,
            h: rect.height,
        }
    }

    pub(super) struct Reader {
        request: Option<Retained<AnyObject>>,
        level: isize,
    }

    impl Reader {
        pub(super) fn new() -> Self {
            Self {
                request: None,
                level: LEVEL_FAST,
            }
        }

        /// The accurate level, only for measuring it against the fast one
        /// (plan 274 §Risks: "S4 measures both").
        #[cfg(test)]
        fn accurate() -> Self {
            Self {
                request: None,
                level: LEVEL_ACCURATE,
            }
        }

        fn request(&mut self) -> Result<&Retained<AnyObject>, String> {
            if self.request.is_none() {
                let class = AnyClass::get(c"VNRecognizeTextRequest")
                    .ok_or_else(|| "Reading the screen needs a newer macOS.".to_string())?;
                AnyClass::get(c"VNImageRequestHandler")
                    .ok_or_else(|| "Reading the screen needs a newer macOS.".to_string())?;
                let request: Retained<AnyObject> = unsafe { msg_send![class, new] };
                unsafe {
                    let _: () = msg_send![&*request, setRecognitionLevel: self.level];
                    let _: () = msg_send![&*request, setUsesLanguageCorrection: false];
                }
                self.request = Some(request);
            }
            self.request
                .as_ref()
                .ok_or_else(|| "Reading the screen is unavailable.".to_string())
        }

        /// A first, throwaway read, so the model is ready before a phrase.
        pub(super) fn warm(&mut self, _model: Option<&std::path::Path>) {
            let blank = vec![0xFF_u8; 64 * 64 * 4];
            if let Some(buffer) = pixel_buffer_from_bgra(64, 64, &blank) {
                let _ = self.read_buffer(&buffer);
            }
        }

        pub(super) fn read(
            &mut self,
            view: ScreenFrameView,
            _ask: &super::Ask,
        ) -> Result<Vec<OcrLine>, String> {
            if let Some(buffer) = view.pixel_buffer() {
                return self.read_buffer(buffer);
            }
            let image = view
                .bgra(MAX_READ_SIDE)
                .map_err(|_| "The screen's frame could not be read.".to_string())?;
            let buffer = pixel_buffer_from_bgra(image.width, image.height, &image.bytes)
                .ok_or_else(|| "The screen's frame could not be read.".to_string())?;
            self.read_buffer(&buffer)
        }

        pub(super) fn read_buffer(
            &mut self,
            buffer: &CVPixelBuffer,
        ) -> Result<Vec<OcrLine>, String> {
            let request = Retained::clone(self.request()?);
            autoreleasepool(|_| {
                let class = AnyClass::get(c"VNImageRequestHandler")
                    .ok_or_else(|| "Reading the screen is unavailable.".to_string())?;
                let options = NSDictionary::<NSString, AnyObject>::new();
                let handler: Retained<AnyObject> = unsafe {
                    let allocated: Allocated<AnyObject> = msg_send![class, alloc];
                    msg_send![allocated, initWithCVPixelBuffer: buffer, options: &*options]
                };
                let requests = NSArray::from_retained_slice(std::slice::from_ref(&request));
                let performed: Result<(), Retained<NSError>> =
                    unsafe { msg_send![&*handler, performRequests: &*requests, error: _] };
                performed.map_err(|_| "Reading the screen failed.".to_string())?;
                let results: Option<Retained<NSArray<AnyObject>>> =
                    unsafe { msg_send![&*request, results] };
                let mut lines = Vec::new();
                if let Some(results) = results {
                    for index in 0..results.count() {
                        if let Some(line) = read_line(&results.objectAtIndex(index)) {
                            lines.push(line);
                        }
                    }
                }
                Ok(lines)
            })
        }
    }

    /// One observation's top candidate, split into words with their boxes.
    fn read_line(observation: &AnyObject) -> Option<OcrLine> {
        let candidates: Retained<NSArray<AnyObject>> =
            unsafe { msg_send![observation, topCandidates: 1_usize] };
        let candidate = candidates.firstObject()?;
        let text: Retained<NSString> = unsafe { msg_send![&*candidate, string] };
        let text = text.to_string();
        let line_box: Rect = unsafe { msg_send![observation, boundingBox] };
        let line_rect = frac(line_box);
        let total_units: usize = text.encode_utf16().count().max(1);
        let mut words = Vec::new();
        let mut unit = 0_usize;
        let mut start: Option<(usize, usize)> = None;
        // Words by whitespace, with their UTF-16 ranges (NSString's units).
        for (index, c) in text
            .char_indices()
            .chain(std::iter::once((text.len(), ' ')))
        {
            if c.is_whitespace() {
                if let Some((byte, first_unit)) = start.take() {
                    let word = &text[byte..index];
                    let range = Range {
                        location: first_unit,
                        length: unit - first_unit,
                    };
                    let found: Result<Retained<AnyObject>, Retained<NSError>> =
                        unsafe { msg_send![&*candidate, boundingBoxForRange: range, error: _] };
                    let rect = match found {
                        Ok(rectangle) => {
                            let rect: Rect = unsafe { msg_send![&*rectangle, boundingBox] };
                            frac(rect)
                        }
                        // No box for the range: its share of the line.
                        Err(_) => FracRect {
                            x: line_rect.x + line_rect.w * first_unit as f64 / total_units as f64,
                            y: line_rect.y,
                            w: line_rect.w * (unit - first_unit) as f64 / total_units as f64,
                            h: line_rect.h,
                        },
                    };
                    words.push(OcrWord {
                        text: word.to_string(),
                        rect,
                    });
                }
            } else if start.is_none() {
                start = Some((index, unit));
            }
            if index < text.len() {
                unit += c.len_utf16();
            }
        }
        if words.is_empty() {
            return None;
        }
        Some(OcrLine {
            words,
            rect: line_rect,
        })
    }

    /// Tight BGRA bytes in a new pixel buffer (a frame with no capture
    /// buffer, the warm-up, the tests).
    pub(super) fn pixel_buffer_from_bgra(
        width: u32,
        height: u32,
        bgra: &[u8],
    ) -> Option<CFRetained<CVPixelBuffer>> {
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 || bgra.len() < w * h * 4 {
            return None;
        }
        let mut buffer: *mut CVPixelBuffer = std::ptr::null_mut();
        let status = unsafe {
            CVPixelBufferCreate(
                None,
                w,
                h,
                kCVPixelFormatType_32BGRA,
                None,
                NonNull::new(&mut buffer)?,
            )
        };
        if status != 0 {
            return None;
        }
        let buffer = NonNull::new(buffer).map(|ptr| unsafe { CFRetained::from_raw(ptr) })?;
        unsafe {
            if CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags(0)) != 0 {
                return None;
            }
            let base = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
            let pitch = CVPixelBufferGetBytesPerRow(&buffer);
            let ok = !base.is_null() && pitch >= w * 4;
            if ok {
                for row in 0..h {
                    std::ptr::copy_nonoverlapping(
                        bgra.as_ptr().add(row * w * 4),
                        base.add(row * pitch),
                        w * 4,
                    );
                }
            }
            CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags(0));
            ok.then_some(buffer)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The plan's adapter test: a checked-in 1080p screenshot of a
        /// terminal error, read on the Mac runner, finds "error" within the
        /// budget (after the one warm-up a session does when names turn on).
        fn terminal_buffer() -> CFRetained<CVPixelBuffer> {
            let png = include_bytes!("../tests/fixtures/point/terminal-error-1080p.png");
            let image = image::load_from_memory(png).expect("png").to_rgba8();
            let (width, height) = image.dimensions();
            assert_eq!((width, height), (1920, 1080));
            let mut bgra = image.into_raw();
            for pixel in bgra.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            pixel_buffer_from_bgra(width, height, &bgra).expect("buffer")
        }

        /// A warmed read of the terminal shot: its time and its lines.
        fn timed_read(mut reader: Reader) -> (std::time::Duration, Vec<OcrLine>) {
            let buffer = terminal_buffer();
            reader.warm(None);
            let started = std::time::Instant::now();
            let lines = reader.read_buffer(&buffer).expect("read");
            (started.elapsed(), lines)
        }

        #[test]
        fn the_terminal_screenshot_reads_its_error_in_budget() {
            let (took, lines) = timed_read(Reader::new());
            assert!(took < super::super::READ_BUDGET, "took {took:?}");
            super::super::tests::assert_the_mismatched_types_error(&lines);
        }

        /// The accurate level against the fast one on the same shot (plan
        /// 274 §Risks). Not on CI: the first accurate request in a process
        /// can stall for many seconds while its model compiles. Run with
        /// `cargo test … -- --ignored --nocapture fast_and_accurate`.
        #[test]
        #[ignore = "measures the accurate level; run by hand on a Mac"]
        fn fast_and_accurate_on_the_terminal_shot() {
            let (fast, fast_lines) = timed_read(Reader::new());
            let (accurate, accurate_lines) = timed_read(Reader::accurate());
            println!(
                "fast {fast:?} ({} lines), accurate {accurate:?} ({} lines)",
                fast_lines.len(),
                accurate_lines.len()
            );
            super::super::tests::assert_the_mismatched_types_error(&accurate_lines);
        }

        /// A zero-copy frame (no CPU bytes, the capture's pixel buffer) is
        /// read from the buffer itself: no CPU copy is made.
        #[test]
        fn a_zero_copy_frame_is_read_without_a_cpu_copy() {
            let (w, h) = (320_u32, 180_u32);
            let white = vec![0xFF_u8; (w * h * 4) as usize];
            let buffer = pixel_buffer_from_bgra(w, h, &white).expect("buffer");
            let mut store = crate::frame_store::FrameStore::<
                crate::preview_screen::PreviewScreenPixelFormat,
            >::new(1);
            let frame = store.publish_with_source_handles(
                1,
                w,
                h,
                crate::preview_screen::PreviewScreenPixelFormat::Bgra8,
                std::time::Instant::now(),
                Vec::new(),
                None,
                Some(crate::frame_store::RetainedPixelBuffer::new(buffer)),
            );
            let view = ScreenFrameView::new(
                frame,
                0,
                std::sync::Arc::new(crate::screen_privacy::ScreenPrivacyGate::default()),
            );
            let before = crate::screen_frames::cpu_reads();
            let mut reader = Reader::new();
            reader
                .read(view, &super::super::tests::ask())
                .expect("read");
            assert_eq!(
                crate::screen_frames::cpu_reads(),
                before,
                "a CPU copy was made"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::say_point_match::OcrLine;

    /// A read with no model that nobody gives up on (Windows and macOS).
    #[cfg(not(target_os = "linux"))]
    pub(super) fn ask() -> super::Ask {
        super::Ask {
            model: None,
            until: std::time::Instant::now() + std::time::Duration::from_secs(60),
        }
    }

    /// rustc's first error, named by its words, is near the top left.
    pub(super) fn assert_the_mismatched_types_error(lines: &[OcrLine]) {
        // What was read, for a failure on the runner (a test fixture,
        // never a user's screen).
        let read: Vec<String> = lines
            .iter()
            .map(|line| {
                let text: Vec<&str> = line.words.iter().map(|word| word.text.as_str()).collect();
                format!(
                    "({:.3}, {:.3}, {:.3}×{:.3}) {}",
                    line.rect.x,
                    line.rect.y,
                    line.rect.w,
                    line.rect.h,
                    text.join(" ")
                )
            })
            .collect();
        let says_error = lines
            .iter()
            .flat_map(|line| &line.words)
            .any(|word| crate::say_point_match::fold(&word.text).starts_with("error"));
        assert!(says_error, "no word says error in {read:#?}");
        let query = crate::say_point_match::NameQuery {
            words: vec!["mismatched".to_string(), "types".to_string()],
            kind: Some(crate::say_point_match::NameKind::Error),
            ..Default::default()
        };
        let found = crate::say_point_match::find(&query, lines, None)
            .unwrap_or_else(|| panic!("no mismatched types error in {read:#?}"));
        // Its row, or on Windows (which drops "error[E0308]:" whole) its
        // message, which starts at x 0.078.
        assert!(found.y < 0.12 && found.x < 0.1, "{found:?} in {read:#?}");
    }
}
