//! What this process used: processor time on every thread, and memory.
//! Work the system does for us in another process is not in it (Apple's
//! Neural Engine service, for one); the report says so. Windows counts
//! processor time in steps of about 16 ms, so one short read says little there;
//! the report gives the mean of many.

use std::time::Duration;

#[cfg(unix)]
pub fn cpu() -> Duration {
    // SAFETY: a zeroed struct handed to getrusage.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    };
    let of = |t: libc::timeval| {
        Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64)
    };
    of(usage.ru_utime) + of(usage.ru_stime)
}

#[cfg(windows)]
pub fn cpu() -> Duration {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut times = [FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: valid out pointers and our own process.
    unsafe { GetProcessTimes(GetCurrentProcess(), created, ended, kernel, user) }
        .expect("process times");
    let of = |t: &FILETIME| {
        Duration::from_nanos(
            ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) * 100,
        )
    };
    of(kernel) + of(user)
}

/// Megabytes (MiB) this process holds now: the footprint on macOS, as
/// Activity Monitor shows it; private bytes on Windows.
#[cfg(target_os = "macos")]
pub fn memory() -> f64 {
    // SAFETY: a zeroed struct of the flavour asked for.
    let bytes = unsafe {
        let mut info: libc::rusage_info_v4 = std::mem::zeroed();
        let done =
            libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, (&raw mut info).cast());
        assert_eq!(done, 0, "macOS did not say how much memory this uses");
        info.ri_phys_footprint
    };
    bytes as f64 / 1_048_576.0
}

#[cfg(windows)]
pub fn memory() -> f64 {
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = std::mem::size_of_val(&counters) as u32;
    // SAFETY: the extended struct starts with the plain one, and `size` says
    // which it is.
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size,
        )
    }
    .expect("memory counters");
    counters.PrivateUsage as f64 / 1_048_576.0
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn memory() -> f64 {
    let status = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    status
        .split(' ')
        .nth(1)
        .and_then(|pages| pages.parse::<f64>().ok())
        .unwrap_or(0.0)
        * 4096.0
        / 1_048_576.0
}
