//! Freed picture memory goes back to the system at quiet moments (Linux).
//!
//! glibc keeps freed blocks in its heaps, one heap for each busy thread. After
//! cameras, scene changes and recordings that was 130 to 250 MB, with only
//! about 15 MB in use. So a trim follows when a camera, the Preview or the
//! Library's player closed, or a recording or live session ended: once,
//! [`QUIET`] after the last of them, and never while a recording or live
//! session runs or finalizes. Clips doesn't hold it back, since it runs
//! whenever Videorc is open.
//!
//! `M_ARENA_MAX` would make glibc keep less from the start. It isn't used:
//! in three comparisons recording took more processor time with it.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::ffmpeg_work::FfmpegWorkCoordinator;
use crate::state::AppState;

/// Cameras close and sessions end in groups; one trim serves them all.
const QUIET: Duration = Duration::from_secs(2);

/// Something that held pictures closed, or a session ended: give freed memory
/// back soon. Not while Videorc quits: then all of it goes back anyway.
pub fn give_back_soon(state: &AppState) {
    let work = Arc::clone(&state.ffmpeg_work);
    if work.shutting_down() {
        return;
    }
    let request = ask(&work);
    state.try_spawn_process_task(async move {
        if last_and_quiet(request, &work).await {
            // Not on an async worker: the first trim takes about 10 ms.
            let _ = tokio::task::spawn_blocking(trim).await;
        }
    });
}

fn ask(work: &FfmpegWorkCoordinator) -> u64 {
    work.memory_requests.fetch_add(1, Ordering::Relaxed) + 1
}

/// Waits for the quiet moment. False when a newer request took over or Videorc
/// quits.
async fn last_and_quiet(request: u64, work: &FfmpegWorkCoordinator) -> bool {
    let over = || work.memory_requests.load(Ordering::Relaxed) != request || work.shutting_down();
    loop {
        tokio::time::sleep(QUIET).await;
        if over() {
            return false;
        }
        if !work.session_runs() {
            return true;
        }
        work.wait_until_no_session().await;
        if over() {
            return false;
        }
    }
}

/// How often this engine asked, for the tests of the places that ask.
#[cfg(test)]
pub fn requests(state: &AppState) -> u64 {
    state.ffmpeg_work.memory_requests.load(Ordering::Relaxed)
}

fn trim() {
    let started = Instant::now();
    crate::ml_pages::trim();
    tracing::info!(
        "Gave freed memory back to the system in {:.1} ms",
        started.elapsed().as_secs_f64() * 1_000.0
    );
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use super::*;

    /// Asks as `give_back_soon` does; true when this request may trim.
    fn asked(work: &Arc<FfmpegWorkCoordinator>) -> tokio::task::JoinHandle<bool> {
        let (request, work) = (ask(work), Arc::clone(work));
        tokio::spawn(async move { last_and_quiet(request, &work).await })
    }

    async fn after(seconds: u64) {
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn many_requests_give_one_trim() {
        let work = Arc::new(FfmpegWorkCoordinator::new());
        let mut all = Vec::new();
        for _ in 0..5 {
            all.push(asked(&work));
            after(1).await;
        }
        assert!(
            !all[4].is_finished(),
            "it waits {QUIET:?} after the last request"
        );
        let mut trims = 0;
        for request in all {
            trims += u32::from(request.await.unwrap());
        }
        assert_eq!(trims, 1);
        assert!(asked(&work).await.unwrap(), "a later one trims");
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_holds_it_back_until_it_is_finalized() {
        let work = Arc::new(FfmpegWorkCoordinator::new());
        let recording = work.begin_capture_when_available().await;
        let cut = asked(&work);
        after(60).await;
        assert!(!cut.is_finished(), "not while recording");
        let finalizing = work.begin_finalizing();
        drop(recording);
        after(60).await;
        assert!(!cut.is_finished(), "not while finalizing");
        drop(finalizing);
        after(1).await;
        assert!(!cut.is_finished(), "not at the very end either");
        assert!(cut.await.unwrap());

        let live = work.begin_live_hold();
        let cut = asked(&work);
        after(60).await;
        assert!(!cut.is_finished(), "not during a cloud show");
        drop(live);
        assert!(cut.await.unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn an_overtaken_request_ends_with_the_session() {
        let work = Arc::new(FfmpegWorkCoordinator::new());
        let recording = work.begin_capture_when_available().await;
        let first = asked(&work);
        after(3).await;
        let second = asked(&work);
        drop(recording);
        after(1).await;
        assert!(first.is_finished(), "it doesn't wait another {QUIET:?}");
        assert!(!first.await.unwrap());
        assert!(second.await.unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn clips_does_not_hold_it_back() {
        let work = Arc::new(FfmpegWorkCoordinator::new());
        let _clips = work.begin_light_capture_when_available().await;
        let camera = asked(&work);
        after(3).await;
        assert!(camera.is_finished());
        assert!(camera.await.unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiting_request_ends_when_videorc_quits() {
        let work = Arc::new(FfmpegWorkCoordinator::new());
        let camera = asked(&work);
        after(1).await;
        work.cancel_maintenance_for_shutdown();
        assert!(!camera.await.unwrap());
    }

    /// The state is made outside a runtime here, so nothing can be spawned.
    #[test]
    fn asking_never_panics_and_stops_when_videorc_quits() {
        let (events, _) = tokio::sync::broadcast::channel(16);
        let state = AppState::new(
            "test-token".to_string(),
            1234,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        );
        give_back_soon(&state);
        assert_eq!(requests(&state), 1);
        state.ffmpeg_work.cancel_maintenance_for_shutdown();
        give_back_soon(&state);
        assert_eq!(requests(&state), 1, "not while quitting");
    }

    /// In the child: "plain" or "trim".
    const CHILD_ENV: &str = "VIDEORC_TEST_LINUX_MEMORY";
    const THREADS: usize = 8;
    const PICTURES: usize = 4;
    /// 1280x720 BGRA.
    const PICTURE_BYTES: usize = 1280 * 720 * 4;

    fn anonymous_kb() -> u64 {
        std::fs::read_to_string("/proc/self/smaps_rollup")
            .expect("smaps_rollup")
            .lines()
            .find_map(|line| line.strip_prefix("Anonymous:"))
            .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
            .expect("Anonymous")
    }

    /// Runs only as the child of the test below: the memory is the whole
    /// process's. The small block after each picture stays, as the engine's
    /// own do; without one glibc gives the pictures back by itself.
    #[test]
    fn kept_memory_child() {
        let Ok(mode) = std::env::var(CHILD_ENV) else {
            return;
        };
        let before = anonymous_kb();
        let step = Barrier::new(THREADS);
        let small = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..THREADS)
                .map(|_| {
                    scope.spawn(|| {
                        let mut small = Vec::new();
                        for _ in 0..3 {
                            step.wait();
                            let mut pictures = Vec::new();
                            for _ in 0..PICTURES {
                                pictures.push(std::hint::black_box(vec![1_u8; PICTURE_BYTES]));
                                small.push(std::hint::black_box(vec![1_u8; 2_000]));
                            }
                            step.wait();
                            drop(pictures);
                        }
                        small
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| thread.join().expect("picture thread"))
                .collect::<Vec<_>>()
        });
        if mode == "trim" {
            trim();
        }
        println!("KEPT {}", anonymous_kb().saturating_sub(before));
        drop(small);
    }

    fn kept_kb(mode: &str) -> u64 {
        let child = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", "--nocapture", "--test-threads=1"])
            .arg("linux_memory::tests::kept_memory_child")
            .env(CHILD_ENV, mode)
            .env_remove("GLIBC_TUNABLES")
            .output()
            .expect("child");
        assert!(child.status.success(), "{}", child.status);
        String::from_utf8_lossy(&child.stdout)
            .split_once("KEPT ")
            .and_then(|(_, rest)| rest.split_whitespace().next()?.parse().ok())
            .expect("the child's number")
    }

    #[test]
    fn freed_pictures_go_back_to_the_system() {
        let (plain, trimmed) = (kept_kb("plain"), kept_kb("trim"));
        assert!(plain > 100_000, "the fault shows without it: {plain} kB");
        // Not zero: a trim leaves the free end of each thread's heap, here two
        // pictures for each of the eight (173 MB before, 58 after).
        assert!(trimmed < plain / 2, "{trimmed} kB kept, {plain} before");
    }
}
