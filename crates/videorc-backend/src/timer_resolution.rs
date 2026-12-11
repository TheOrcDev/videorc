//! The compositor's frame clock on Windows (#2786).
//!
//! Windows wakes a waiting thread on its system timer, which ticks every
//! 15.6 ms unless a process asks for a finer one. Tokio's timers park on that
//! clock, so a 30 fps `interval` (33.3 ms) wakes after 31.25 or 46.9 ms: the
//! mean stays 33.3 ms, but the slowest 5% of gaps sit at ~47 ms, 3 ms under
//! the Health page's "Uneven frames" line (1.5 frame budgets, 50 ms), so any
//! small hitch on top crosses it. Measured on the owner's desktop: p95 46.6 ms
//! by default, 34.4 ms with a 1 ms period. An EliteBook 840 G6 showed the
//! same 46–47 ms in every Health log line.
//!
//! `timeBeginPeriod` is per process on current Windows (10 2004 and later),
//! counted per call, and undone by the matching `timeEndPeriod`, so each
//! frame loop holds its own guard: the CPU compositor run, the D3D11 session
//! pump and the encoder bridge writer. One is held whenever any of them runs,
//! which is the whole time the Studio Preview is live, minimized included. On
//! a laptop that costs some battery, the price of even frame pacing.
//! Windows 11 also ignores the request from a process it treats as not
//! visible, which the windowless backend always is: measured on the desktop,
//! `timeBeginPeriod(1)` alone left p95 at 46.4 ms; after the process opts out
//! of timer-resolution throttling (`PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION`)
//! it was 34.7 ms. The opt-out only lets the request count; it changes
//! nothing while no period is held. Other platforms wake on time already:
//! the guard is empty there.

/// Holds a 1 ms timer period for as long as it lives (Windows only).
#[derive(Debug)]
pub(crate) struct FrameClockResolution {
    #[cfg(target_os = "windows")]
    raised: bool,
}

/// The period asked for, in milliseconds.
#[cfg(target_os = "windows")]
const FRAME_CLOCK_PERIOD_MS: u32 = 1;

impl FrameClockResolution {
    pub(crate) fn acquire() -> Self {
        #[cfg(target_os = "windows")]
        {
            honor_timer_resolution_requests();
            // SAFETY: plain Win32 call with no pointers; a failed call
            // (TIMERR_NOCANDO) leaves nothing to undo.
            let result = unsafe { windows::Win32::Media::timeBeginPeriod(FRAME_CLOCK_PERIOD_MS) };
            let raised = result == windows::Win32::Media::TIMERR_NOERROR;
            if !raised {
                tracing::warn!(
                    "The 1 ms timer period was refused ({result}); the compositor's frame clock keeps the 15.6 ms system tick"
                );
            }
            Self { raised }
        }
        #[cfg(not(target_os = "windows"))]
        {
            Self {}
        }
    }

    /// Whether the finer period is held (always false off Windows).
    #[cfg(test)]
    pub(crate) fn raised(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.raised
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }
}

/// Opts the process out of Windows 11 ignoring its timer-resolution requests
/// while it has no visible window; once per process.
#[cfg(target_os = "windows")]
fn honor_timer_resolution_requests() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        use windows::Win32::System::Threading::{
            GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
            ProcessPowerThrottling, SetProcessInformation,
        };
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            // The bit set in the control mask and clear here: never ignore.
            StateMask: 0,
        };
        // SAFETY: `state` is a live, correctly sized
        // PROCESS_POWER_THROTTLING_STATE for this call; the pseudo handle
        // needs no closing.
        let result = unsafe {
            SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                (&raw const state).cast(),
                std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        };
        if let Err(error) = result {
            // Older Windows without the flag honors the period anyway.
            tracing::info!("Timer-resolution throttling opt-out unavailable: {error}");
        }
    });
}

impl Drop for FrameClockResolution {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        if self.raised {
            // SAFETY: undoes this guard's own successful `timeBeginPeriod`.
            unsafe {
                windows::Win32::Media::timeEndPeriod(FRAME_CLOCK_PERIOD_MS);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guard_raises_the_period_on_windows_only() {
        let guard = FrameClockResolution::acquire();
        assert_eq!(guard.raised(), cfg!(target_os = "windows"));
        // Nested guards are counted by Windows: both drop cleanly.
        let nested = FrameClockResolution::acquire();
        drop(nested);
        drop(guard);
    }

    /// The effect itself, on this machine's clock: run by hand
    /// (`-- --ignored`); a loaded CI runner would make it flaky.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "timing measurement; run by hand on Windows"]
    async fn a_30_fps_interval_keeps_its_slowest_gaps_near_the_budget() {
        async fn p95_gap_ms() -> f64 {
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs_f64(1.0 / 30.0));
            ticker.tick().await;
            let mut last = std::time::Instant::now();
            let mut gaps = Vec::new();
            for _ in 0..120 {
                ticker.tick().await;
                let now = std::time::Instant::now();
                gaps.push(now.duration_since(last).as_secs_f64() * 1000.0);
                last = now;
            }
            gaps.sort_by(f64::total_cmp);
            gaps[(gaps.len() - 1) * 95 / 100]
        }
        let before = p95_gap_ms().await;
        let guard = FrameClockResolution::acquire();
        let with_guard = p95_gap_ms().await;
        drop(guard);
        eprintln!("p95 gap: default {before:.2} ms, with the guard {with_guard:.2} ms");
        if cfg!(target_os = "windows") {
            assert!(with_guard < 40.0, "{with_guard:.2} ms");
        }
    }
}
