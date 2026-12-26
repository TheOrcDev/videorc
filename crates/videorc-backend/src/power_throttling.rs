//! The backend and its children keep full CPU speed on Windows (#3113).
//!
//! Windows 11 runs a process it judges invisible at "EcoQoS": the most
//! efficient clock speed, not the fastest, most of all on battery. The
//! backend never has a window, so Windows always judges it invisible, and
//! its FFmpeg children (camera, microphone, muxer) the same. A take is work
//! the user is watching, so the backend opts out (High QoS) for itself and
//! every child it owns, as Microsoft's Quality of Service guidance asks of
//! media work.
//!
//! The same call carries the timer-resolution opt-out the frame clock needs
//! (`timer_resolution.rs`): Windows takes the whole throttling state in one
//! call, so both bits are always set together. Windows 10 before 21H2 knows
//! only the execution-speed bit and refuses the pair; the speed bit alone
//! is then retried (that Windows honors timer requests anyway).
//!
//! Why: the Iris Xe tester's CPU-only 1080p30 check rung scored 30.0, 22.0
//! and 11.5 fps on three sittings of the same laptop, a swing the code
//! cannot make and a power state can. The cost is battery while the
//! backend works hidden; it does nothing while the backend sleeps.

use std::sync::OnceLock;

/// What became of this process's opt-out, once tried.
static PROCESS_OPT_OUT: OnceLock<Result<OptOut, String>> = OnceLock::new();

/// Which throttles a successful opt-out turned off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub(crate) enum OptOut {
    /// CPU speed and timer resolution.
    SpeedAndTimer,
    /// CPU speed only: this Windows has no timer-resolution throttling.
    SpeedOnly,
}

/// Opts this process out of CPU speed and timer-resolution throttling; the
/// first call does the work, later calls return its outcome.
pub(crate) fn opt_out_current_process() -> &'static Result<OptOut, String> {
    PROCESS_OPT_OUT.get_or_init(|| {
        #[cfg(target_os = "windows")]
        {
            // SAFETY: the pseudo handle of the current process needs no
            // closing and stays valid for the call.
            let process = unsafe { windows::Win32::System::Threading::GetCurrentProcess() };
            let outcome = platform::opt_out(process);
            match &outcome {
                Ok(opt_out) => tracing::info!("Power throttling opt-out applied: {opt_out:?}"),
                Err(error) => tracing::warn!("Power throttling opt-out refused: {error}"),
            }
            outcome
        }
        #[cfg(not(target_os = "windows"))]
        {
            Err("not Windows".to_string())
        }
    })
}

/// The process's opt-out for the support bundle and the power log line:
/// never tries it, only reports.
pub(crate) fn current_process_status() -> String {
    if !cfg!(target_os = "windows") {
        return "Windows only".to_string();
    }
    describe(PROCESS_OPT_OUT.get())
}

fn describe(outcome: Option<&Result<OptOut, String>>) -> String {
    match outcome {
        None => "not tried".to_string(),
        Some(Ok(OptOut::SpeedAndTimer)) => "opted out (speed and timer)".to_string(),
        Some(Ok(OptOut::SpeedOnly)) => "opted out (speed)".to_string(),
        Some(Err(error)) => format!("refused: {error}"),
    }
}

/// Opts an owned child out the same way. A refusal is logged and the child
/// runs on: it is still the child the caller asked for.
#[cfg(target_os = "windows")]
pub(crate) fn opt_out_child(raw_handle: std::os::windows::io::RawHandle) {
    let process = windows::Win32::Foundation::HANDLE(raw_handle);
    if let Err(error) = platform::opt_out(process) {
        tracing::warn!("A child process kept its power throttling: {error}");
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Threading::{
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
        ProcessPowerThrottling, SetProcessInformation,
    };

    use super::OptOut;

    pub(super) fn opt_out(process: HANDLE) -> Result<OptOut, String> {
        let both = PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
        match set(process, both) {
            Ok(()) => Ok(OptOut::SpeedAndTimer),
            Err(both_error) => set(process, PROCESS_POWER_THROTTLING_EXECUTION_SPEED)
                .map(|()| OptOut::SpeedOnly)
                .map_err(|speed_error| format!("{both_error}; speed alone: {speed_error}")),
        }
    }

    fn set(process: HANDLE, control_mask: u32) -> Result<(), String> {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: control_mask,
            // Each bit set in the control mask and clear here: never
            // throttle that way.
            StateMask: 0,
        };
        // SAFETY: `state` is a live, correctly sized
        // PROCESS_POWER_THROTTLING_STATE for the call, and `process` is a
        // handle the caller keeps open through it.
        unsafe {
            SetProcessInformation(
                process,
                ProcessPowerThrottling,
                (&raw const state).cast(),
                std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        }
        .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_names_each_outcome() {
        assert_eq!(describe(None), "not tried");
        assert_eq!(
            describe(Some(&Ok(OptOut::SpeedAndTimer))),
            "opted out (speed and timer)"
        );
        assert_eq!(describe(Some(&Ok(OptOut::SpeedOnly))), "opted out (speed)");
        assert_eq!(
            describe(Some(&Err("Access is denied.".to_string()))),
            "refused: Access is denied."
        );
    }

    #[test]
    fn the_process_opts_out_on_windows_only() {
        let outcome = opt_out_current_process();
        if cfg!(target_os = "windows") {
            // Windows 10 before 21H2 takes the speed bit alone.
            assert!(outcome.is_ok(), "{outcome:?}");
        } else {
            assert!(outcome.is_err());
        }
        // Later calls report the first outcome without trying again.
        assert!(std::ptr::eq(outcome, opt_out_current_process()));
    }

    /// A child spawned the way the backend spawns FFmpeg
    /// (`process_job::spawn_owned_std`) reads back High QoS, while a child
    /// spawned plainly reads back nothing set: the bit comes from the spawn
    /// path, not from Windows.
    #[cfg(target_os = "windows")]
    #[test]
    fn an_owned_child_reads_back_high_qos() {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Threading::{
            GetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
            ProcessPowerThrottling,
        };

        // findstr waits on its open stdin: alive, with no grandchild, until
        // it is killed.
        fn waiting_child() -> std::process::Command {
            let mut command = std::process::Command::new("findstr");
            command
                .arg("x")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null());
            command
        }
        /// The child's `(ControlMask, StateMask)` speed bits; kills and
        /// reaps it either way.
        fn speed_bits(mut child: std::process::Child) -> (u32, u32) {
            let mut state = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ..Default::default()
            };
            // SAFETY: `state` is a live, correctly sized struct; the
            // child's handle stays open until it is reaped below.
            let read = unsafe {
                GetProcessInformation(
                    HANDLE(child.as_raw_handle()),
                    ProcessPowerThrottling,
                    (&raw mut state).cast(),
                    std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
                )
            };
            child.kill().expect("kill the child");
            crate::process_job::reap_killed_child(
                &mut child,
                crate::process_job::KILLED_CHILD_REAP_LIMIT,
            )
            .expect("reap the child");
            read.expect("read the child's throttling state");
            (
                state.ControlMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            )
        }

        let plain = waiting_child().spawn().expect("spawn a plain child");
        assert_eq!(speed_bits(plain), (0, 0), "a plain child sets nothing");

        let owned = crate::process_job::spawn_owned_std(&mut waiting_child())
            .expect("spawn an owned child");
        assert_eq!(
            speed_bits(owned),
            (PROCESS_POWER_THROTTLING_EXECUTION_SPEED, 0),
            "an owned child is opted out: speed controlled, never throttled"
        );
    }
}
