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
//! - **Windows and Linux** read nothing yet (plan 274 S5).
//! - **A budget:** a read that takes longer than [`READ_BUDGET`] marks
//!   nothing, as the plan's 300 ms says.
//!
//! Privacy (plan 274 §5): the words live in memory for one match and are
//! dropped; they are never logged, stored, sent, or shown. The private
//! "Didn't find" line quotes only the spoken words.

use std::time::{Duration, Instant};

use crate::protocol::PointLook;
use crate::say_point_match::{NameQuery, OcrLine};
use crate::screen_frames::{Refused, ScreenFrameView};
use crate::state::AppState;

/// Whether this computer can read the words on screen.
pub const AVAILABLE: bool = cfg!(target_os = "macos");

/// The private "Didn't find" event (`{ "words": … }`), which the app shows
/// under the Point control for 3 s.
pub const NOT_FOUND_EVENT: &str = "point.notFound";

/// The longest a read may take before the phrase marks nothing.
pub const READ_BUDGET: Duration = Duration::from_millis(300);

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
    if !AVAILABLE || !control.names_wanted() {
        return Named::Ignored;
    }
    if !on_air(state).await {
        return Named::OffAir;
    }
    let view = match crate::screen_frames::read_latest_screen(state).await {
        Ok(view) => view,
        Err(refused) => return Named::Refused(refused),
    };
    let read = match tokio::time::timeout(READ_BUDGET, read_words(view)).await {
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
async fn read_words(view: ScreenFrameView) -> Option<Read> {
    let (reply, answer) = tokio::sync::oneshot::channel();
    worker::submit(view, reply);
    answer.await.ok()
}

/// Warm the reader (macOS compiles its model on the first request), when
/// names are turned on. Off the caller's thread; once per process.
pub fn warm() {
    if AVAILABLE {
        worker::warm();
    }
}

mod worker {
    use std::sync::{Condvar, Mutex, OnceLock};

    use super::Read;
    use crate::screen_frames::ScreenFrameView;

    type Reply = tokio::sync::oneshot::Sender<Read>;

    enum Job {
        Read(ScreenFrameView, Reply),
        Warm,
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

    pub(super) fn submit(view: ScreenFrameView, reply: Reply) {
        put(Job::Read(view, reply));
    }

    pub(super) fn warm() {
        static WARMED: std::sync::Once = std::sync::Once::new();
        WARMED.call_once(|| put(Job::Warm));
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
                Job::Warm => reader.warm(),
                Job::Read(view, reply) => {
                    let lines = reader.read(&view);
                    let still_shown = view.still_shown();
                    // The frame goes before the answer: nothing is kept.
                    drop(view);
                    let _ = reply.send(Read { lines, still_shown });
                }
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use crate::say_point_match::OcrLine;
    use crate::screen_frames::ScreenFrameView;

    /// No reader on this platform yet (plan 274 S5).
    pub(super) struct Reader;

    impl Reader {
        pub(super) fn new() -> Self {
            Self
        }

        pub(super) fn warm(&mut self) {}

        pub(super) fn read(&mut self, _view: &ScreenFrameView) -> Result<Vec<OcrLine>, String> {
            Err("Reading the screen comes later on this computer.".to_string())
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
        pub(super) fn warm(&mut self) {
            let blank = vec![0xFF_u8; 64 * 64 * 4];
            if let Some(buffer) = pixel_buffer_from_bgra(64, 64, &blank) {
                let _ = self.read_buffer(&buffer);
            }
        }

        pub(super) fn read(&mut self, view: &ScreenFrameView) -> Result<Vec<OcrLine>, String> {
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
            reader.warm();
            let started = std::time::Instant::now();
            let lines = reader.read_buffer(&buffer).expect("read");
            (started.elapsed(), lines)
        }

        /// rustc's first error, named by its words, is near the top left.
        fn assert_the_mismatched_types_error(lines: &[OcrLine]) {
            // What was read, for a failure on the runner (a test fixture,
            // never a user's screen).
            let read: Vec<String> = lines
                .iter()
                .map(|line| {
                    let text: Vec<&str> =
                        line.words.iter().map(|word| word.text.as_str()).collect();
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
            assert!(found.y < 0.12 && found.x < 0.05, "{found:?} in {read:#?}");
        }

        #[test]
        fn the_terminal_screenshot_reads_its_error_in_budget() {
            let (took, lines) = timed_read(Reader::new());
            assert!(took < super::super::READ_BUDGET, "took {took:?}");
            assert_the_mismatched_types_error(&lines);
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
            assert_the_mismatched_types_error(&accurate_lines);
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
            reader.read(&view).expect("read");
            assert_eq!(
                crate::screen_frames::cpu_reads(),
                before,
                "a CPU copy was made"
            );
        }
    }
}
