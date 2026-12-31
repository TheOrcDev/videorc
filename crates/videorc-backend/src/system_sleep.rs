//! Whether this computer is going to sleep or has just woken (#3644).
//!
//! On its way into sleep Windows takes the monitors away and then holds every
//! graphics call until the computer is awake again. The media thread's waits
//! are counted in seconds and read that silence as a dead graphics device, so
//! a recording ended whenever the computer slept. Windows announces a sleep
//! before it stops the devices: around one, those waits go on.
//!
//! All times here are awake time: a night asleep counts as nothing.

use std::time::Duration;

/// How long after waking a graphics call may still be held.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub(crate) const GRAPHICS_ANSWER_AFTER_WAKE: Duration = Duration::from_secs(10);
/// How long after waking a monitor may take to come back. Measured: 1 to 16 s,
/// and 46 s once with the sign-in in between.
pub(crate) const MONITOR_RETURN_AFTER_WAKE: Duration = Duration::from_secs(60);
/// A sleep that was announced and never happened is over after this long
/// awake, should Windows not say so.
#[cfg(any(target_os = "windows", test))]
const ANNOUNCED_SLEEP_LIMIT: Duration = Duration::from_secs(60);

/// The last thing Windows said about sleep, and when, in awake time.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastNotice {
    None,
    GoingToSleep(Duration),
    Woke(Duration),
}

#[cfg(any(target_os = "windows", test))]
impl LastNotice {
    fn is_near(self, now: Duration, after_wake: Duration) -> bool {
        match self {
            Self::None => false,
            Self::GoingToSleep(at) => now.saturating_sub(at) < ANNOUNCED_SLEEP_LIMIT,
            Self::Woke(at) => now.saturating_sub(at) < after_wake,
        }
    }
}

/// Whether this computer is going to sleep, sleeps, or woke less than
/// `after_wake` ago. Always false where nothing announces a sleep to us.
pub(crate) fn is_near(after_wake: Duration) -> bool {
    #[cfg(target_os = "windows")]
    {
        platform::last_notice().is_near(platform::awake_time(), after_wake)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = after_wake;
        false
    }
}

#[cfg(target_os = "windows")]
pub(crate) use platform::install;

#[cfg(target_os = "windows")]
mod platform {
    use std::ffi::c_void;
    use std::sync::Mutex;
    use std::time::Duration;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Power::{
        DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, PowerRegisterSuspendResumeNotification,
    };
    use windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime;
    use windows::Win32::UI::WindowsAndMessaging::{
        DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND,
    };

    use super::LastNotice;

    static LAST_NOTICE: Mutex<LastNotice> = Mutex::new(LastNotice::None);

    pub(super) fn last_notice() -> LastNotice {
        *LAST_NOTICE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Time since Windows started, without the time it slept.
    pub(super) fn awake_time() -> Duration {
        let mut ticks_100ns = 0_u64;
        // SAFETY: the pointer names a live local for the call.
        let _ = unsafe { QueryUnbiasedInterruptTime(&mut ticks_100ns) };
        Duration::from_nanos(ticks_100ns.saturating_mul(100))
    }

    /// Asks Windows to announce sleep and wake for the life of the process.
    pub(crate) fn install() {
        // Leaked: Windows may call back for as long as the process lives.
        let parameters = Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(power_notice),
            Context: std::ptr::null_mut(),
        }));
        let mut registration: *mut c_void = std::ptr::null_mut();
        // SAFETY: the parameters live for the rest of the process, and the
        // callback touches only this module's static.
        let result = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                HANDLE(std::ptr::from_mut(parameters).cast()),
                &mut registration,
            )
        };
        if result.is_err() {
            tracing::warn!(
                "[system-sleep] Windows will not announce sleep: error {}",
                result.0
            );
        }
    }

    unsafe extern "system" fn power_notice(
        _context: *const c_void,
        kind: u32,
        _setting: *const c_void,
    ) -> u32 {
        let (notice, message) = match kind {
            PBT_APMSUSPEND => (
                LastNotice::GoingToSleep(awake_time()),
                "this computer is going to sleep",
            ),
            PBT_APMRESUMEAUTOMATIC => (LastNotice::Woke(awake_time()), "this computer woke"),
            _ => return 0,
        };
        *LAST_NOTICE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = notice;
        tracing::info!("[system-sleep] {message}");
        0
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn windows_notices_mark_a_sleep_and_the_waking_from_it() {
            let near = || super::super::is_near(Duration::from_secs(60));
            assert!(!near(), "nothing announced yet");
            // SAFETY: the callback reads neither pointer.
            unsafe { power_notice(std::ptr::null(), PBT_APMSUSPEND, std::ptr::null()) };
            assert!(near());
            assert!(super::super::is_near(Duration::ZERO), "not awake yet");
            // SAFETY: as above.
            unsafe { power_notice(std::ptr::null(), PBT_APMRESUMEAUTOMATIC, std::ptr::null()) };
            assert!(near());
            assert!(!super::super::is_near(Duration::ZERO));
            *LAST_NOTICE.lock().unwrap() = LastNotice::None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn no_notice_is_never_near_a_sleep() {
        assert!(!LastNotice::None.is_near(at(0), at(60)));
        assert!(!LastNotice::None.is_near(at(5_000), at(60)));
    }

    #[test]
    fn an_announced_sleep_is_near_until_the_wake_or_its_limit() {
        let going = LastNotice::GoingToSleep(at(100));
        assert!(going.is_near(at(100), at(10)));
        // The window after waking says nothing about the way into sleep.
        assert!(going.is_near(at(159), at(10)));
        assert!(!going.is_near(at(160), at(10)));
    }

    #[test]
    fn a_wake_is_near_for_the_window_asked_about() {
        let woke = LastNotice::Woke(at(200));
        assert!(woke.is_near(at(209), GRAPHICS_ANSWER_AFTER_WAKE));
        assert!(!woke.is_near(at(210), GRAPHICS_ANSWER_AFTER_WAKE));
        assert!(woke.is_near(at(259), MONITOR_RETURN_AFTER_WAKE));
        assert!(!woke.is_near(at(260), MONITOR_RETURN_AFTER_WAKE));
    }
}
