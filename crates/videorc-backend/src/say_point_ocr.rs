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
//!   candidate. The whole frame is read here and on Windows; a place word
//!   narrows the match, not the read.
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
//!   stop once the budget has passed. Each line costs time, so with a place
//!   word only the lines there are read ([`NameQuery::lines_that_matter`]).
//! - **A budget:** a read that takes longer than [`READ_BUDGET`] marks
//!   nothing: the plan's 300 ms, and 800 ms on Linux, where the processor
//!   does all the work (the coordinator's decision, 2026-12-22). The
//!   creator is told so privately, like a name that was not found.
//!
//! Privacy (plan 274 §5): the words live in memory for one match and are
//! dropped; they are never logged, stored, sent, or shown. The private
//! "Didn't find" line quotes only the spoken words.

use std::path::Path;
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
/// under the Point control for a few seconds: never on stream, in a
/// recording, or as a toast. With `"outOfTime": true` the screen had too much
/// text to read in time, and `"sayWhere"` is whether a place word would have
/// shortened it.
pub const NOT_FOUND_EVENT: &str = "point.notFound";

/// The longest a read may take before the phrase marks nothing.
pub const READ_BUDGET: Duration =
    Duration::from_millis(if cfg!(target_os = "linux") { 800 } else { 300 });

#[cfg(all(test, target_os = "linux"))]
tokio::task_local! {
    /// The limit for the names a test says inside this scope, when it is
    /// about what a name does and not about how fast it is read.
    pub(crate) static TEST_BUDGET: Duration;
}

/// [`READ_BUDGET`], unless a test set its own.
fn read_budget() -> Duration {
    #[cfg(all(test, target_os = "linux"))]
    if let Ok(budget) = TEST_BUDGET.try_with(|budget| *budget) {
        return budget;
    }
    READ_BUDGET
}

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
    /// The read took longer than [`READ_BUDGET`]: nothing on stream, the
    /// private line in the app. No line while the reader still warmed up.
    TooSlow,
    /// A newer phrase took its place before it was read.
    Replaced,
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
    let view = match crate::screen_frames::read_latest_screen(state).await {
        Ok(view) => view,
        Err(refused) => return Named::Refused(refused),
    };
    let shown = view.shown();
    let warm = worker::is_warm();
    let budget = read_budget();
    let read = match tokio::time::timeout(budget, read_words(view, query.clone(), budget)).await {
        Ok(Some(read)) => read,
        Ok(None) => return Named::Replaced,
        Err(_) => return out_of_time(state, &control, &query, shown.still_shown(), warm).await,
    };
    let lines = match read.lines {
        Ok(lines) => lines,
        Err(_) if read.late => {
            return out_of_time(state, &control, &query, read.still_shown, warm).await;
        }
        Err(_) => return Named::Failed,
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

/// Tell the creator, privately, that the screen has too much text to read in
/// time. Nothing is said if Point, names or the screen on air went away, or
/// if the reader was not `warm` when the name was said: then the wait was for
/// the reader, however little the screen shows (Neon review, #3311).
pub(crate) async fn out_of_time(
    state: &AppState,
    control: &crate::say_point::PointControl,
    query: &NameQuery,
    still_shown: bool,
    warm: bool,
) -> Named {
    if !still_shown {
        return Named::Refused(Refused::Hidden);
    }
    if !control.names_wanted() {
        return Named::Ignored;
    }
    if !on_air(state).await {
        return Named::OffAir;
    }
    if !warm {
        return Named::TooSlow;
    }
    state.emit_event(
        NOT_FOUND_EVENT,
        serde_json::json!({
            "words": query.spoken(),
            "outOfTime": true,
            "sayWhere": cfg!(target_os = "linux") && query.a_place_would_help(),
        }),
    );
    Named::TooSlow
}

/// One read's answer: the lines, and whether the screen was still shown in
/// the same span when the read ended.
struct Read {
    lines: Result<Vec<OcrLine>, String>,
    still_shown: bool,
    /// The read failed because its time was up.
    late: bool,
}

/// Read the words of `view` that `query` is looked for among, on the
/// worker. `None` when a newer read took this one's place before it began.
async fn read_words(view: ScreenFrameView, query: NameQuery, budget: Duration) -> Option<Read> {
    let (reply, answer) = tokio::sync::oneshot::channel();
    worker::submit(worker::ReadJob {
        view,
        query,
        until: Instant::now() + budget,
        reply,
    });
    answer.await.ok()
}

/// What a read needs besides the frame; only Linux looks at it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Ask<'a> {
    /// The model's checked files, if names are on and they are here.
    model: Option<&'a Path>,
    /// What the words are read for: a line that can't change what is found
    /// for it may be left out.
    query: &'a NameQuery,
    /// Whether nobody waits for the words any more: asked before each step
    /// that costs something.
    over: &'a (dyn Fn() -> bool + Sync),
    /// Whether `model` is not to be held any more, or Videorc quits: a load
    /// under way stops at its next file. A read that is only late lets it
    /// end, for the next one.
    unwanted: &'a (dyn Fn() -> bool + Sync),
}

/// The longest quitting waits for the word reader. It stops at its next
/// step, most of which take well under 100 ms.
const QUIT_WAIT: Duration = Duration::from_millis(500);

/// Videorc quits: nothing is loaded or read from here on, and what runs
/// stops at its next step.
pub fn stop() {
    worker::stop();
}

#[cfg(test)]
pub fn is_stopped() -> bool {
    worker::closed()
}

/// Waits a moment for the reader to have let its model go and ended, after
/// [`stop`]. Whether it has. ONNX Runtime's own shutdown code runs as the
/// process exits, and crashes under a thread that still loads a model (19 of
/// 400 tries on Linux; Neon review, #3305).
pub async fn stopped() -> bool {
    tokio::task::spawn_blocking(|| worker::wait_stopped(QUIT_WAIT))
        .await
        .unwrap_or(false)
}

/// The last thing `main` does. With the word reader still at work inside
/// ONNX Runtime (a slow computer, one long step), the process ends here,
/// without the libraries' shutdown code. Everything is saved by now. One that
/// ended since [`stopped`] gave up is waited for, so no thread is left (Neon
/// review, #3305).
pub fn leave_if_still_reading(result: &anyhow::Result<()>) {
    #[cfg(target_os = "linux")]
    if !worker::wait_stopped(Duration::ZERO) {
        // As `main` itself reports it.
        if let Err(error) = result {
            eprintln!("Error: {error:?}");
        }
        // SAFETY: ends the process; nothing of it runs after this.
        unsafe { libc::_exit(i32::from(result.is_err())) };
    }
    // Windows stops the other threads before a library shuts down, and
    // macOS's reader is the system's own.
    #[cfg(not(target_os = "linux"))]
    let _ = result;
}

/// Bring the reader in line with the settings, after names were turned on or
/// off and after Linux's model was asked for or removed. macOS and Windows
/// warm theirs once (macOS compiles its model on the first request). Linux
/// loads its model, once a running download has ended, or lets the loaded one
/// go. Returns at once.
pub fn warm(state: &AppState) {
    if !available() {
        return;
    }
    let turn = worker::turn();
    let state = state.clone();
    tokio::spawn(async move { settle(&state, turn).await });
}

/// [`warm`]'s work. A later turn's answer stands, however long this one took
/// to find its own.
async fn settle(state: &AppState, turn: u64) {
    let wanted = state.compositor.lock().await.point.names_wanted();
    if !cfg!(target_os = "linux") {
        if wanted {
            worker::warm_once();
        }
        return;
    }
    // The model's files are checked (12.7 MB are hashed) only to be read
    // with.
    let model = if wanted {
        state.models.settled(MODEL).await;
        state.models.verified_folder(MODEL).await
    } else {
        None
    };
    worker::hold(turn, model);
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
    use std::path::{Path, PathBuf};
    use std::sync::{Condvar, Mutex, MutexGuard};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use super::{Ask, Read};
    use crate::say_point_match::{NameQuery, OcrLine};
    use crate::screen_frames::ScreenFrameView;

    type Reply = tokio::sync::oneshot::Sender<Read>;

    pub(super) struct ReadJob {
        pub view: ScreenFrameView,
        pub query: NameQuery,
        /// Nobody waits for the words after this.
        pub until: Instant,
        pub reply: Reply,
    }

    /// What the worker does next.
    pub(super) struct Work {
        /// The model to read with, on Linux; `None` holds none.
        pub model: Option<PathBuf>,
        /// Warm the reader up for `model`, or let go of what it held.
        pub settle: bool,
        pub read: Option<ReadJob>,
    }

    struct Waiting {
        /// The latest [`Queue::turn`] that was heard.
        turn: u64,
        model: Option<PathBuf>,
        settle: bool,
        /// macOS and Windows warm once per process.
        warmed: bool,
        /// The reader has read with `model`: its next read is not slowed by
        /// loading or by being the first.
        warm: bool,
        read: Option<ReadJob>,
        /// The worker's thread runs, or ran.
        started: bool,
        /// Videorc quits: nothing is taken any more.
        closed: bool,
        /// The thread has let everything go.
        ended: bool,
        thread: Option<JoinHandle<()>>,
    }

    /// What waits for the worker. The model to hold is apart from the one
    /// waiting read, so neither can push the other out (Neon review, #3305):
    /// names turned off always reach the reader.
    pub(super) struct Queue {
        turns: std::sync::atomic::AtomicU64,
        waiting: Mutex<Waiting>,
        ready: Condvar,
        done: Condvar,
    }

    static QUEUE: Queue = Queue::new();

    impl Queue {
        pub(super) const fn new() -> Self {
            Self {
                turns: std::sync::atomic::AtomicU64::new(0),
                waiting: Mutex::new(Waiting {
                    turn: 0,
                    model: None,
                    settle: false,
                    warmed: false,
                    warm: false,
                    read: None,
                    started: false,
                    closed: false,
                    ended: false,
                    thread: None,
                }),
                ready: Condvar::new(),
                done: Condvar::new(),
            }
        }

        fn waiting(&self) -> MutexGuard<'_, Waiting> {
            self.waiting.lock().unwrap_or_else(|p| p.into_inner())
        }

        /// A place in the order of changes, taken after the change was made.
        pub(super) fn turn(&self) -> u64 {
            1 + self
                .turns
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        }

        /// Linux: hold `model`, or none. An older turn than the last one
        /// heard says nothing. Whether the worker has something to do.
        pub(super) fn hold(&self, turn: u64, model: Option<PathBuf>) -> bool {
            let mut waiting = self.waiting();
            if waiting.closed || turn < waiting.turn {
                return false;
            }
            waiting.turn = turn;
            waiting.warm &= waiting.model == model;
            waiting.model = model;
            // With no thread yet there is nothing to let go.
            waiting.settle = waiting.model.is_some() || waiting.started;
            self.ready.notify_one();
            waiting.settle
        }

        /// macOS and Windows: warm the reader, once.
        pub(super) fn warm_once(&self) -> bool {
            let mut waiting = self.waiting();
            if waiting.closed || waiting.warmed {
                return false;
            }
            waiting.warmed = true;
            waiting.settle = true;
            self.ready.notify_one();
            true
        }

        /// A newer read replaces the one that waits: its caller hears
        /// nothing back, since its phrase is stale.
        pub(super) fn submit(&self, job: ReadJob) {
            let mut waiting = self.waiting();
            if !waiting.closed {
                waiting.read = Some(job);
                self.ready.notify_one();
            }
        }

        /// Waits until there is something to do; `None` once closed.
        pub(super) fn next(&self) -> Option<Work> {
            let mut waiting = self.waiting();
            loop {
                if waiting.closed {
                    return None;
                }
                if waiting.settle || waiting.read.is_some() {
                    break;
                }
                waiting = self.ready.wait(waiting).unwrap_or_else(|p| p.into_inner());
            }
            Some(Work {
                model: waiting.model.clone(),
                settle: std::mem::take(&mut waiting.settle),
                read: waiting.read.take(),
            })
        }

        pub(super) fn is_warm(&self) -> bool {
            self.waiting().warm
        }

        /// The reader has read with `model`, from [`Self::next`].
        fn has_read(&self, model: Option<&Path>) {
            let mut waiting = self.waiting();
            waiting.warm |= waiting.model.as_deref() == model;
        }

        /// Whether `model`, taken from [`Self::next`], is no longer the one
        /// to hold.
        fn unwanted(&self, model: Option<&Path>) -> bool {
            let waiting = self.waiting();
            waiting.closed || waiting.model.as_deref() != model
        }

        /// Takes nothing more; the thread ends at its next step.
        pub(super) fn close(&self) {
            let mut waiting = self.waiting();
            waiting.closed = true;
            waiting.model = None;
            waiting.settle = false;
            waiting.read = None;
            self.ready.notify_one();
        }

        /// Whether the thread has ended, or never ran, within `limit`.
        pub(super) fn wait_ended(&self, limit: Duration) -> bool {
            let (mut waiting, _) = self
                .done
                .wait_timeout_while(self.waiting(), limit, |it| it.started && !it.ended)
                .unwrap_or_else(|p| p.into_inner());
            if waiting.started && !waiting.ended {
                return false;
            }
            let thread = waiting.thread.take();
            drop(waiting);
            // It has nothing left to do but end.
            thread.is_none_or(|thread| thread.join().is_ok())
        }

        fn start(&'static self) {
            let mut waiting = self.waiting();
            if waiting.started || waiting.closed {
                return;
            }
            let spawned = std::thread::Builder::new()
                .name("videorc-point-ocr".to_string())
                .spawn(move || run(self, super::platform::Reader::new));
            match spawned {
                Ok(thread) => {
                    waiting.started = true;
                    waiting.thread = Some(thread);
                }
                Err(error) => {
                    // The frame that waits is let go.
                    waiting.read = None;
                    tracing::warn!(%error, "Point could not start its word reader");
                }
            }
        }
    }

    pub(super) fn turn() -> u64 {
        QUEUE.turn()
    }

    pub(super) fn hold(turn: u64, model: Option<PathBuf>) {
        if QUEUE.hold(turn, model) {
            QUEUE.start();
        }
    }

    pub(super) fn warm_once() {
        if QUEUE.warm_once() {
            QUEUE.start();
        }
    }

    pub(super) fn submit(job: ReadJob) {
        QUEUE.submit(job);
        QUEUE.start();
    }

    /// Whether a read asked for now is as fast as the reader can.
    pub(super) fn is_warm() -> bool {
        QUEUE.is_warm()
    }

    pub(super) fn stop() {
        QUEUE.close();
    }

    #[cfg(test)]
    pub(super) fn closed() -> bool {
        QUEUE.waiting().closed
    }

    pub(super) fn wait_stopped(limit: Duration) -> bool {
        QUEUE.wait_ended(limit)
    }

    /// Answers `job` with what `read` finds, unless nobody waits any more.
    /// Whether it was read to its end.
    pub(super) fn answer(
        job: ReadJob,
        model: Option<&Path>,
        unwanted: &(dyn Fn() -> bool + Sync),
        read: impl FnOnce(ScreenFrameView, &Ask) -> Result<Vec<OcrLine>, String>,
    ) -> bool {
        let ReadJob {
            view,
            query,
            until,
            reply,
        } = job;
        let late = || reply.is_closed() || Instant::now() >= until;
        let over = || late() || unwanted();
        let shown = view.shown();
        let lines = if over() {
            Err("It was over before it began.".to_string())
        } else {
            // The reader lets the frame go: nothing is kept.
            read(
                view,
                &Ask {
                    model,
                    query: &query,
                    over: &over,
                    unwanted,
                },
            )
        };
        let still_shown = shown.still_shown();
        let (done, late) = (lines.is_ok(), lines.is_err() && late());
        let _ = reply.send(Read {
            lines,
            still_shown,
            late,
        });
        done
    }

    /// What the thread does with its work ([`super::platform::Reader`]).
    pub(super) trait Reads {
        /// Hold `model`, warm, or none. Stops at its next step once it is
        /// `unwanted`. Whether it is warm now.
        fn warm(&mut self, model: Option<&Path>, unwanted: &(dyn Fn() -> bool + Sync)) -> bool;
        fn read(&mut self, view: ScreenFrameView, ask: &Ask) -> Result<Vec<OcrLine>, String>;
    }

    impl Reads for super::platform::Reader {
        #[cfg(target_os = "linux")]
        fn warm(&mut self, model: Option<&Path>, unwanted: &(dyn Fn() -> bool + Sync)) -> bool {
            Self::warm(self, model, unwanted)
        }

        /// The system's own reader, warmed once: nothing to hold or cancel.
        #[cfg(not(target_os = "linux"))]
        fn warm(&mut self, model: Option<&Path>, _unwanted: &(dyn Fn() -> bool + Sync)) -> bool {
            Self::warm(self, model)
        }

        fn read(&mut self, view: ScreenFrameView, ask: &Ask) -> Result<Vec<OcrLine>, String> {
            Self::read(self, view, ask)
        }
    }

    /// Says that the thread has ended, also after a panic.
    struct Ends<'a>(&'a Queue);

    impl Drop for Ends<'_> {
        fn drop(&mut self) {
            self.0.waiting().ended = true;
            self.0.done.notify_all();
        }
    }

    /// Until the queue is closed. The reader lives, and is dropped, here.
    fn run<R: Reads>(queue: &Queue, reader: impl FnOnce() -> R) {
        let _ends = Ends(queue);
        let mut reader = reader();
        while let Some(work) = queue.next() {
            let model = work.model.as_deref();
            let unwanted = || queue.unwanted(model);
            // A phrase first: reading it loads what it needs. With no model
            // it is refused at once.
            if let Some(job) = work.read
                && answer(job, model, &unwanted, |view, ask| reader.read(view, ask))
            {
                queue.has_read(model);
            }
            // A newer change comes with a turn of its own.
            if work.settle && !unwanted() && reader.warm(model, &unwanted) {
                queue.has_read(model);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn job(until: Instant) -> (ReadJob, tokio::sync::oneshot::Receiver<Read>) {
            let mut store = crate::frame_store::FrameStore::<
                crate::preview_screen::PreviewScreenPixelFormat,
            >::new(1);
            let frame = store.publish(
                1,
                1,
                1,
                crate::preview_screen::PreviewScreenPixelFormat::Bgra8,
                Instant::now(),
                vec![0; 4],
            );
            let view = ScreenFrameView::new(
                frame,
                0,
                std::sync::Arc::new(crate::screen_privacy::ScreenPrivacyGate::default()),
            );
            let (reply, answer) = tokio::sync::oneshot::channel();
            let query = NameQuery::default();
            let job = ReadJob {
                view,
                query,
                until,
                reply,
            };
            (job, answer)
        }

        fn later() -> Instant {
            Instant::now() + std::time::Duration::from_secs(60)
        }

        /// A queue whose worker runs, without the worker.
        fn running() -> Queue {
            let queue = Queue::new();
            queue.waiting().started = true;
            queue
        }

        fn model() -> Option<PathBuf> {
            Some(PathBuf::from("model"))
        }

        fn wanted() -> bool {
            false
        }

        /// A reader whose every step runs until it is told to stop, as the
        /// slowest load would, and that says when it starts one and when it
        /// is dropped.
        struct Slow(std::sync::mpsc::Sender<&'static str>);

        impl Slow {
            /// Whether it was stopped before a (very late) end of its own.
            fn step(&self, name: &'static str, over: &(dyn Fn() -> bool + Sync)) -> bool {
                self.0.send(name).unwrap();
                let end = later();
                while !over() && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(1));
                }
                over()
            }
        }

        impl Reads for Slow {
            fn warm(&mut self, model: Option<&Path>, unwanted: &(dyn Fn() -> bool + Sync)) -> bool {
                if model.is_none() {
                    self.0.send("let go").unwrap();
                } else {
                    assert!(self.step("load", unwanted), "the load was not stopped");
                }
                false
            }

            fn read(&mut self, _: ScreenFrameView, ask: &Ask) -> Result<Vec<OcrLine>, String> {
                assert!(self.step("read", ask.over), "the read was not stopped");
                Err("stopped".to_string())
            }
        }

        impl Drop for Slow {
            fn drop(&mut self) {
                let _ = self.0.send("dropped");
            }
        }

        /// A queue with a [`Slow`] reader at work, and what it says.
        fn at_work() -> (&'static Queue, impl Fn() -> &'static str) {
            let queue: &'static Queue = Box::leak(Box::new(Queue::new()));
            let (says, said) = std::sync::mpsc::channel();
            let mut waiting = queue.waiting();
            waiting.started = true;
            waiting.thread = Some(std::thread::spawn(move || run(queue, || Slow(says))));
            drop(waiting);
            (queue, move || {
                said.recv_timeout(Duration::from_secs(30)).expect("a step")
            })
        }

        const LONG: Duration = Duration::from_secs(30);

        /// Says when it is asked for a warm-up or a read, and waits to be
        /// told how that went.
        struct Told(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<bool>);

        impl Told {
            fn went_well(&self) -> bool {
                self.0.send(()).unwrap();
                self.1.recv_timeout(LONG).expect("told")
            }
        }

        impl Reads for Told {
            fn warm(&mut self, model: Option<&Path>, _: &(dyn Fn() -> bool + Sync)) -> bool {
                model.is_some() && self.went_well()
            }

            fn read(&mut self, _: ScreenFrameView, _: &Ask) -> Result<Vec<OcrLine>, String> {
                let well = self.went_well();
                well.then(Vec::new).ok_or_else(|| "it failed".to_string())
            }
        }

        /// Neon review (#3311): a name said while the reader still warmed up
        /// blamed the text on the screen.
        #[test]
        fn a_reader_is_warm_once_it_has_read_with_its_model() {
            let queue: &'static Queue = Box::leak(Box::new(Queue::new()));
            let (asks, asked) = std::sync::mpsc::channel();
            let (tell, told) = std::sync::mpsc::channel();
            let mut waiting = queue.waiting();
            waiting.started = true;
            waiting.thread = Some(std::thread::spawn(move || run(queue, || Told(asks, told))));
            drop(waiting);
            let asked = || asked.recv_timeout(LONG).expect("asked");
            let read = || {
                let (job, answer) = job(Instant::now() + LONG);
                queue.submit(job);
                asked();
                answer
            };
            let newer = || Some(PathBuf::from("newer"));

            assert!(!queue.is_warm(), "nothing is loaded");
            assert!(queue.hold(queue.turn(), model()));
            asked();
            assert!(!queue.is_warm(), "it still warms up");
            tell.send(true).unwrap();
            // The next step begins once the one before is noted.
            let _first = read();
            assert!(queue.is_warm());
            tell.send(false).unwrap();
            // The same settings again keep it so; another model does not.
            assert!(queue.hold(queue.turn(), model()));
            asked();
            assert!(queue.is_warm());
            assert!(queue.hold(queue.turn(), newer()));
            assert!(!queue.is_warm());
            tell.send(true).unwrap();
            asked();
            assert!(!queue.is_warm(), "the older model's warm-up counted");
            // A warm-up or a read that failed is not one; a read to its end
            // is as good as a warm-up.
            tell.send(false).unwrap();
            let _second = read();
            tell.send(false).unwrap();
            let _third = read();
            assert!(!queue.is_warm());
            tell.send(true).unwrap();
            let _fourth = read();
            assert!(queue.is_warm());
            assert!(queue.hold(queue.turn(), None));
            assert!(!queue.is_warm(), "names are off");
            tell.send(true).unwrap();
            queue.close();
            assert!(queue.wait_ended(LONG));
            assert!(!queue.is_warm(), "the last read counted");
        }

        /// Neon review (#3305): quitting left the thread inside ONNX Runtime
        /// while the library shut down under it.
        #[test]
        fn quitting_during_a_load_ends_the_thread() {
            let (queue, said) = at_work();
            assert!(queue.hold(queue.turn(), model()));
            assert_eq!(said(), "load");
            assert!(!queue.wait_ended(Duration::from_millis(20)), "a load runs");
            queue.close();
            assert!(queue.wait_ended(LONG));
            assert_eq!(said(), "dropped");
            // Nothing starts again.
            assert!(!queue.hold(queue.turn(), model()));
            queue.submit(job(later()).0);
            assert!(queue.next().is_none() && queue.wait_ended(Duration::ZERO));
        }

        #[test]
        fn quitting_during_a_read_or_a_wait_ends_the_thread() {
            let (queue, said) = at_work();
            let (reading, _answer) = job(later());
            queue.submit(reading);
            assert_eq!(said(), "read");
            queue.close();
            assert!(queue.wait_ended(LONG));
            assert_eq!(said(), "dropped");
            let (idle, said) = at_work();
            idle.close();
            assert!(idle.wait_ended(LONG));
            assert_eq!(said(), "dropped");
            // With no thread there is nothing to wait for.
            let never_used = Queue::new();
            never_used.close();
            assert!(never_used.wait_ended(LONG));
        }

        /// Neon review (#3305): names turned off waited for the whole load
        /// and its warm-up read.
        #[test]
        fn names_turned_off_stop_a_load_and_a_read_under_way() {
            let (queue, said) = at_work();
            assert!(queue.hold(queue.turn(), model()));
            assert_eq!(said(), "load");
            // The same model again is no reason to stop.
            assert!(!queue.unwanted(model().as_deref()));
            assert!(queue.hold(queue.turn(), None));
            assert_eq!(said(), "let go");
            assert!(queue.hold(queue.turn(), model()));
            assert_eq!(said(), "load");
            assert!(queue.hold(queue.turn(), Some(PathBuf::from("newer"))));
            assert_eq!(said(), "load");
            assert!(queue.hold(queue.turn(), None));
            assert_eq!(said(), "let go");
            queue.close();
            assert!(queue.wait_ended(LONG));
        }

        /// Neon review (#3305): an unload was dropped while a phrase or a
        /// warm-up waited.
        #[test]
        fn names_turned_off_reach_the_reader_past_what_waits() {
            let queue = running();
            assert!(queue.hold(queue.turn(), model()));
            queue.submit(job(later()).0);
            assert!(queue.hold(queue.turn(), None));
            let work = queue.next().expect("work");
            assert!(work.model.is_none() && work.settle && work.read.is_some());
        }

        /// Neon review (#3305): so was one after a phrase, not a warm-up,
        /// had loaded the model.
        #[test]
        fn names_turned_off_reach_a_reader_that_never_warmed_up() {
            let queue = running();
            queue.submit(job(later()).0);
            assert!(!queue.next().expect("work").settle);
            assert!(queue.hold(queue.turn(), None));
            let work = queue.next().expect("work");
            assert!(work.model.is_none() && work.settle && work.read.is_none());
        }

        /// Neon review (#3305): names turned on were heard after names
        /// turned off, when checking the files took longer.
        #[test]
        fn an_older_change_never_undoes_a_newer_one() {
            let queue = running();
            let (on, off) = (queue.turn(), queue.turn());
            assert!(queue.hold(off, None));
            assert!(!queue.hold(on, model()));
            assert!(queue.next().expect("work").model.is_none());
            // Also when the newer one came before the worker's thread.
            let queue = Queue::new();
            let (on, off) = (queue.turn(), queue.turn());
            assert!(!queue.hold(off, None), "a thread only to do nothing");
            assert!(!queue.hold(on, model()));
        }

        #[test]
        fn the_one_warm_up_is_not_lost_to_a_waiting_phrase() {
            let queue = running();
            queue.submit(job(later()).0);
            assert!(queue.warm_once());
            queue.submit(job(later()).0);
            let work = queue.next().expect("work");
            assert!(work.settle && work.read.is_some());
            assert!(!queue.warm_once());
        }

        /// Neon review (#3305): a read that nobody waits for is not begun.
        #[test]
        fn a_read_nobody_waits_for_is_not_begun() {
            let never = |_: ScreenFrameView, _: &Ask| -> Result<Vec<OcrLine>, String> {
                panic!("it was read")
            };
            let (expired, mut answered) = job(Instant::now());
            answer(expired, None, &wanted, never);
            assert!(answered.try_recv().is_ok_and(|read| read.late));
            let (left, gone) = job(later());
            drop(gone);
            answer(left, None, &wanted, never);
        }

        #[test]
        fn a_read_that_ran_out_of_time_is_late_and_not_failed() {
            let soon = Instant::now() + std::time::Duration::from_millis(50);
            let (slow, mut answered) = job(soon);
            answer(slow, None, &wanted, |_, ask| {
                while !(ask.over)() {
                    std::thread::yield_now();
                }
                Err("stopped".to_string())
            });
            assert!(answered.try_recv().is_ok_and(|read| read.late));
            let (broken, mut answered) = job(later());
            answer(broken, None, &wanted, |_, _| Err("broken".to_string()));
            assert!(answered.try_recv().is_ok_and(|read| !read.late));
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

        pub(super) fn warm(&mut self, _model: Option<&std::path::Path>) -> bool {
            false
        }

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

    use crate::say_point_match::{NameQuery, OcrLine};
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
        /// It has read once: the first read is the slow one.
        warm: bool,
    }

    impl Model {
        /// Stops with [`LATE`] before the next file once it is `unwanted`.
        fn load(folder: &Path, unwanted: &(dyn Fn() -> bool + Sync)) -> Result<Self, String> {
            let runtime = crate::ml_runtime::runtime().map_err(|why| why.reason())?;
            let threads =
                std::thread::available_parallelism().map_or(1, |it| it.get().min(THREADS));
            let session = |file: &str, threads: usize| {
                if unwanted() {
                    return Err(LATE.to_string());
                }
                #[cfg(test)]
                LOADS.set(LOADS.get() + 1);
                runtime.file_session(&folder.join(file), threads)
            };
            // The detector's threads are done before the lines are read.
            let detector = session("det.onnx", threads)?;
            let recognisers = (0..threads)
                .map(|_| session("rec.onnx", 1))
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
                warm: false,
            })
        }

        /// The lines `query` can be found among. Stops with [`LATE`] before
        /// the next step once it is `over`.
        fn read(
            &mut self,
            frame: &BgraImage,
            query: &NameQuery,
            over: &(dyn Fn() -> bool + Sync),
        ) -> Result<Vec<OcrLine>, String> {
            let lines = self.lines(frame, query, over);
            // Between two names only the model itself is held.
            crate::ml_pages::release();
            self.warm |= lines.is_ok();
            lines
        }

        fn lines(
            &mut self,
            frame: &BgraImage,
            query: &NameQuery,
            over: &(dyn Fn() -> bool + Sync),
        ) -> Result<Vec<OcrLine>, String> {
            if over() {
                return Err(LATE.to_string());
            }
            let seen = ppocr::detect_input(frame).ok_or(FAILED)?;
            // It can't be stopped once it runs.
            let (shape, map) = run(&mut self.detector, &seen.input)?;
            if over() {
                return Err(LATE.to_string());
            }
            if shape.last() != Some(&(seen.input.width as i64)) {
                return Err(FAILED.to_string());
            }
            let regions = ppocr::regions(&map, seen.input.width, seen.picture);
            // The longest first, so no thread is left alone with one at the
            // end.
            let mut order = query.lines_that_matter(&regions);
            order.sort_by(|&a, &b| regions[b].w.total_cmp(&regions[a].w));
            let next = AtomicUsize::new(0);
            let characters = &self.characters;
            let read_some = |session: &mut Session| -> Result<Vec<(usize, OcrLine)>, String> {
                let mut lines = Vec::new();
                while let Some(&index) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if over() {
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

    #[cfg(test)]
    thread_local! {
        /// Network runs on this thread: a reader's own runs the detector.
        static RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// Networks loaded on this thread.
        static LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// The network's one answer to its one picture.
    fn run(session: &mut Session, input: &Input) -> Result<(Vec<i64>, Vec<f32>), String> {
        #[cfg(test)]
        RUNS.set(RUNS.get() + 1);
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

        /// The model in `folder`, loaded once unless it is `unwanted`; `None`
        /// lets a loaded one go, and its memory with it.
        fn model(
            &mut self,
            folder: Option<&Path>,
            unwanted: &(dyn Fn() -> bool + Sync),
        ) -> Result<&mut Model, String> {
            if self.model.as_ref().map(|model| model.folder.as_path()) != folder {
                self.model = None;
                let loaded = folder.map(|it| Model::load(it, unwanted)).transpose();
                // What loading, or the dropped one, has left behind.
                crate::ml_pages::release();
                crate::ml_pages::trim();
                self.model = loaded.inspect_err(|why| {
                    if why != LATE {
                        tracing::warn!(%why, "Point's word reader did not load");
                    }
                })?;
            }
            self.model.as_mut().ok_or_else(|| NO_MODEL.to_string())
        }

        /// Loads the model before a phrase, and reads once with it. `None`
        /// lets a loaded one go. Stops at the next step once it is
        /// `unwanted`: names went off, the files went, or Videorc quits.
        /// Whether the model is warm now.
        pub(super) fn warm(
            &mut self,
            folder: Option<&Path>,
            unwanted: &(dyn Fn() -> bool + Sync),
        ) -> bool {
            let held = self.model.as_ref();
            if held.is_some_and(|it| it.warm && Some(it.folder.as_path()) == folder) {
                return true;
            }
            let until = Instant::now() + super::READ_BUDGET * 10;
            let Ok(model) = self.model(folder, unwanted) else {
                return false;
            };
            let over = || unwanted() || Instant::now() >= until;
            if !over()
                && let Some(picture) = super::warm_up_page()
            {
                let _ = model.read(&picture, &NameQuery::default(), &over);
            }
            model.warm
        }

        pub(super) fn read(
            &mut self,
            view: ScreenFrameView,
            ask: &super::Ask,
        ) -> Result<Vec<OcrLine>, String> {
            if ask.model.is_none() {
                self.model(None, ask.unwanted)?;
            }
            let frame = view
                .bgra(MAX_READ_SIDE)
                .map_err(|_| "The screen's frame could not be read.".to_string())?;
            // The capture has its frame back before anything is loaded or
            // read.
            drop(view);
            if (ask.over)() {
                return Err(LATE.to_string());
            }
            self.model(ask.model, ask.unwanted)?
                .read(&frame, ask.query, ask.over)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Set on the Linux CI job, where the runtime and the model must be.
        const REQUIRE_ENV: &str = "VIDEORC_REQUIRE_POINT_OCR";

        const NEVER: fn() -> bool = || false;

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

        /// The plan's adapter test on Linux: the checked-in 1080p terminal
        /// error, read, finds rustc's error near the top left.
        #[test]
        fn the_terminal_screenshot_reads_its_error() {
            let Some(folder) = model_folder() else {
                return;
            };
            let mut model = Model::load(&folder, &NEVER).expect("model");
            let lines = model
                .read(&terminal(), &NameQuery::default(), &|| false)
                .expect("read");
            super::super::tests::assert_the_mismatched_types_error(&lines);
            assert!(model.recognisers.len() <= THREADS);
        }

        /// A place word leaves lines out, and finds what the whole screen
        /// finds.
        #[test]
        fn a_named_part_is_read_alone_and_finds_the_same() {
            use crate::say_point_match::{NameKind, Place, find};
            let Some(folder) = model_folder() else {
                return;
            };
            let mut model = Model::load(&folder, &NEVER).expect("model");
            let frame = terminal();
            let whole = model
                .read(&frame, &NameQuery::default(), &|| false)
                .expect("read");
            let (mut marked, mut left_out) = (0, 0);
            for place in [Place::Top, Place::Bottom, Place::TopLeft, Place::Right] {
                for kind in [None, Some(NameKind::Error)] {
                    let query = NameQuery {
                        words: Vec::from_iter(kind.is_none().then(|| "compiling".to_string())),
                        kind,
                        place: Some(place),
                        ..NameQuery::default()
                    };
                    let part = model.read(&frame, &query, &|| false).expect("read");
                    left_out += whole.len() - part.len();
                    let found = find(&query, &part, None);
                    assert_eq!(found, find(&query, &whole, None), "{query:?}");
                    marked += usize::from(found.is_some());
                }
            }
            assert!(marked > 0, "nothing was found either way");
            assert!(left_out > 0, "every line was read each time");
        }

        /// Neon review (#3305): the detector ran for a read whose time was
        /// up, and the lines were begun after it.
        #[test]
        fn a_read_stops_before_its_next_step() {
            let Some(folder) = model_folder() else {
                return;
            };
            let mut model = Model::load(&folder, &NEVER).expect("model");
            // (asked, networks run on this thread) when it is over from the
            // `after`th time on that it asks.
            let mut stopped = |after: usize| {
                let (asked, before) = (AtomicUsize::new(0), RUNS.get());
                let over = || asked.fetch_add(1, Ordering::Relaxed) + 1 >= after;
                assert_eq!(
                    model.read(&terminal(), &NameQuery::default(), &over),
                    Err(LATE.to_string())
                );
                (asked.into_inner(), RUNS.get() - before)
            };
            assert_eq!(stopped(1), (1, 0), "the detector ran");
            assert_eq!(stopped(2), (2, 1), "the lines were begun");
            assert!(stopped(3).0 >= 3);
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
            reader.warm(Some(&folder), &NEVER);
            let ask = super::super::Ask {
                model: Some(&folder),
                query: &NameQuery::default(),
                over: &NEVER,
                unwanted: &NEVER,
            };
            let lines = reader.read(view, &ask).expect("read");
            super::super::tests::assert_the_mismatched_types_error(&lines);
        }

        #[test]
        fn without_its_model_a_read_says_so() {
            assert_eq!(
                Reader { model: None }.model(None, &NEVER).err().as_deref(),
                Some(NO_MODEL)
            );
        }

        /// Neon review (#3305): a load nobody wants any more read all five
        /// networks, and then the warm-up page.
        #[test]
        fn an_unwanted_load_stops_at_its_next_step() {
            let Some(folder) = model_folder() else {
                return;
            };
            // (networks loaded, networks run) when it is unwanted from the
            // `after`th time on that it asks.
            let warmed = |after: usize| {
                let (loads, runs) = (LOADS.get(), RUNS.get());
                let asked = AtomicUsize::new(0);
                let mut reader = Reader { model: None };
                reader.warm(Some(&folder), &|| {
                    asked.fetch_add(1, Ordering::Relaxed) + 1 >= after
                });
                (LOADS.get() - loads, RUNS.get() - runs)
            };
            assert_eq!(warmed(1), (0, 0));
            assert_eq!(warmed(2), (1, 0));
            let all =
                1 + std::thread::available_parallelism().map_or(1, |it| it.get().min(THREADS));
            assert_eq!(warmed(all), (all - 1, 0));
            // Loaded, but not warmed up with.
            assert_eq!(warmed(all + 1), (all, 0));
            assert_eq!(warmed(all + 2), (all, 0));
            assert_eq!(warmed(all + 3), (all, 1), "the lines were begun");
        }

        #[test]
        fn a_model_that_is_removed_leaves_the_memory() {
            let Some(folder) = model_folder() else {
                return;
            };
            let mut reader = Reader { model: None };
            reader.warm(Some(&folder), &NEVER);
            assert!(reader.model.is_some());
            reader.warm(None, &NEVER);
            assert!(reader.model.is_none());
        }

        /// Neon review (#3305): quitting while the model loads crashed about
        /// once in twenty times, in ONNX Runtime's own shutdown code. Here
        /// the test starts itself again and again, and each one quits as
        /// `main` does, a little later into the load.
        #[test]
        #[ignore = "timed: run it alone"]
        fn quitting_during_a_load_never_crashes() {
            const AFTER_ENV: &str = "VIDEORC_TEST_QUIT_AFTER_MS";
            const TRIES: u64 = 60;
            use super::super::worker;
            let folder = model_folder().expect("the model");
            if let Ok(after) = std::env::var(AFTER_ENV) {
                worker::hold(worker::turn(), Some(folder));
                std::thread::sleep(std::time::Duration::from_millis(after.parse().unwrap()));
                let asked = Instant::now();
                super::super::stop();
                let stopped = worker::wait_stopped(super::super::QUIT_WAIT);
                println!("QUIT {stopped} {}", asked.elapsed().as_millis());
                super::super::leave_if_still_reading(&Ok(()));
                std::process::exit(0);
            }
            let (mut stopped, mut longest) = (0, 0);
            for after in 0..TRIES {
                let child = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--ignored", "--exact", "--nocapture"])
                    .arg("say_point_ocr::platform::tests::quitting_during_a_load_never_crashes")
                    .env(AFTER_ENV, (after * 5).to_string())
                    .output()
                    .unwrap();
                assert!(child.status.success(), "after {after}: {}", child.status);
                let said = String::from_utf8_lossy(&child.stdout);
                let mut quit = said.split_once("QUIT ").unwrap().1.split_whitespace();
                stopped += u64::from(quit.next() == Some("true"));
                longest = longest.max(quit.next().unwrap().parse::<u64>().unwrap());
            }
            println!(
                "Quit {TRIES} times during a load: {stopped} stopped in time, {longest} ms at most"
            );
        }

        /// How long the two networks alone take for about one read's worth of
        /// work, always the same: blank pictures, four threads, none of the
        /// reader's own steps. A read took 0.84 to 0.99 of it on one to 32
        /// threads (119 to 358 ms), so it says how fast the machine is.
        fn bare_networks(folder: &Path) -> std::time::Duration {
            const AT_ONCE: usize = 4;
            const LINES_EACH: usize = 4;
            let runtime = crate::ml_runtime::runtime().expect("the runtime");
            let session = |file: &str, threads: usize| {
                let session = runtime.file_session(&folder.join(file), threads);
                session.expect("a session")
            };
            let blank = |width: usize, height: usize| Input {
                data: vec![0.0; 3 * width * height],
                width,
                height,
            };
            let mut detector = session("det.onnx", AT_ONCE);
            let mut recognisers = [(); AT_ONCE].map(|()| session("rec.onnx", 1));
            let (screen, line) = (&blank(1280, 736), &blank(640, ppocr::LINE_HEIGHT));
            let mut once = || {
                let started = Instant::now();
                run(&mut detector, screen).expect("the detector");
                std::thread::scope(|scope| {
                    for recogniser in &mut recognisers {
                        scope.spawn(move || {
                            for _ in 0..LINES_EACH {
                                run(recogniser, line).expect("a line");
                            }
                        });
                    }
                });
                started.elapsed()
            };
            // The first run is the slow one.
            once();
            once().min(once())
        }

        /// What a read may take on a machine that needs `bare` for
        /// [`bare_networks`]: the budget creators get, and more only where
        /// the networks alone nearly fill it, as on a slow hosted runner
        /// (970 ms where others take 630 to 710). Never more than half as
        /// much again, so a slower runtime can't hide behind its own time.
        fn limit_here(bare: std::time::Duration) -> std::time::Duration {
            let budget = super::super::READ_BUDGET;
            bare.mul_f64(1.15).clamp(budget, budget.mul_f64(1.5))
        }

        #[test]
        fn only_a_slow_machine_gets_more_time() {
            let ms = std::time::Duration::from_millis;
            assert_eq!(limit_here(ms(150)), ms(800));
            assert_eq!(limit_here(ms(690)), ms(800));
            assert_eq!(limit_here(ms(1000)), ms(1150));
            assert_eq!(limit_here(ms(5000)), ms(1200));
        }

        /// The first read after the warm-up is within the budget, as on
        /// Windows: timed, so it runs alone in its own Linux CI step.
        #[test]
        #[ignore = "timed: run it alone"]
        fn a_warm_read_alone_is_in_budget() {
            let folder = model_folder().expect("the model");
            let mut reader = Reader::new();
            let started = Instant::now();
            reader.warm(Some(&folder), &NEVER);
            let warm = started.elapsed();
            let frame = terminal();
            let model = reader.model(Some(&folder), &NEVER).expect("model");
            let took: Vec<_> = (0..3)
                .map(|_| {
                    let started = Instant::now();
                    model
                        .read(&frame, &NameQuery::default(), &|| false)
                        .expect("read");
                    started.elapsed()
                })
                .collect();
            // After the reads: the first one is the first name said.
            let bare = bare_networks(&folder);
            let limit = limit_here(bare);
            println!(
                "Linux warmed in {warm:?}, then read the 1080p shot in {took:?}; the networks \
                 alone: {bare:?}, so the limit is {limit:?}"
            );
            assert!(took[0] < limit, "took {took:?}, limit {limit:?}");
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
        pub(super) fn warm(&mut self, _model: Option<&std::path::Path>) -> bool {
            self.read_warm_up().is_ok()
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
                        text: hstring_to_single_alloc_string(&text),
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

    /// Converts a WinRT `HSTRING` into a single exact-capacity `String` so no
    /// intermediate reallocation leaves unwiped pieces on the heap.
    fn hstring_to_single_alloc_string(text: &HSTRING) -> String {
        let wide: &[u16] = text;
        let byte_len: usize = char::decode_utf16(wide.iter().copied())
            .map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER).len_utf8())
            .sum();
        let mut out = String::with_capacity(byte_len);
        for ch in char::decode_utf16(wide.iter().copied()) {
            out.push(ch.unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        out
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
        pub(super) fn warm(&mut self, _model: Option<&std::path::Path>) -> bool {
            let blank = vec![0xFF_u8; 64 * 64 * 4];
            pixel_buffer_from_bgra(64, 64, &blank)
                .is_some_and(|buffer| self.read_buffer(&buffer).is_ok())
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
        let text = crate::say_point_match::WipedString(text.to_string());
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
    pub(super) fn ask() -> super::Ask<'static> {
        use crate::say_point_match::NameQuery;

        static EVERYTHING: NameQuery = NameQuery {
            words: Vec::new(),
            kind: None,
            line_number: None,
            place: None,
        };
        super::Ask {
            model: None,
            query: &EVERYTHING,
            over: &|| false,
            unwanted: &|| false,
        }
    }

    /// Neon review (#3305): 12.7 MB were hashed at every change of Point's
    /// settings while names were off. Files of the right size with the wrong
    /// bytes tell: checking deletes them.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_models_files_are_not_checked_while_names_are_off() {
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../models/manifest.json")).unwrap();
        let model = manifest["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|model| model["id"] == super::MODEL)
            .unwrap();
        let data = std::env::temp_dir().join(format!("videorc-point-off-{}", std::process::id()));
        let folder = data
            .join("models")
            .join(super::MODEL)
            .join(model["version"].as_str().unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        let files = model["files"].as_array().unwrap();
        for file in files {
            std::fs::File::create(folder.join(file["name"].as_str().unwrap()))
                .and_then(|made| made.set_len(file["bytes"].as_u64().unwrap()))
                .unwrap();
        }
        let left = || std::fs::read_dir(&folder).unwrap().count();
        let (events, _) = tokio::sync::broadcast::channel(8);
        let mut state = crate::state::AppState::new(
            "test-token".to_string(),
            0,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        );
        state.models = crate::model_store::ModelStore::beside(&data.join("videorc.db"), |_| {});
        super::settle(&state, super::worker::turn()).await;
        assert_eq!(left(), files.len(), "the files were checked");
        // With names on they are.
        let names = crate::protocol::PointSetParams {
            enabled: Some(true),
            listen: Some(crate::protocol::PointListen::PointingAndNames),
            ..Default::default()
        };
        state.compositor.lock().await.point.set(&names);
        super::settle(&state, super::worker::turn()).await;
        assert!(left() < files.len());
        let _ = std::fs::remove_dir_all(data);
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
