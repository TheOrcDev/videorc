//! What Windows says about one exact PID, asked in this process.
//!
//! These questions went to `tasklist` and PowerShell. A PowerShell takes about
//! half a second to start, and every launch asked twice: once before the app
//! read the backend's stdout, and once between READY and connecting to it.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows_sys::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, FILETIME, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Threading::{
    GetProcessId, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
    WaitForSingleObject,
};

/// .NET counts its ticks from the year 1, a `FILETIME` from 1601; both are
/// 100 ns.
const FILETIME_EPOCH_TICKS: u64 = 504_911_232_000_000_000;
/// The longest path Windows names, in UTF-16 units.
const PATH_UNITS: usize = 32_768;

enum Opened {
    Running(OwnedHandle),
    /// No process has this PID, or the one that did has ended (a handle
    /// someone still holds keeps its PID).
    Gone,
    /// Another user's or a protected process, or no answer.
    Refused,
}

fn open(pid: u32) -> Opened {
    // SAFETY: plain calls on a PID; a returned handle is owned here, once.
    unsafe {
        let handle = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        );
        if handle.is_null() {
            return if GetLastError() == ERROR_INVALID_PARAMETER {
                Opened::Gone
            } else {
                Opened::Refused
            };
        }
        let process = OwnedHandle::from_raw_handle(handle as _);
        // OpenProcess rounds a PID down to a multiple of four.
        if GetProcessId(handle) != pid || WaitForSingleObject(handle, 0) == WAIT_OBJECT_0 {
            return Opened::Gone;
        }
        Opened::Running(process)
    }
}

/// Whether `pid` is a process that has not ended. One that cannot be asked
/// counts as alive (never assumed gone).
pub(crate) fn is_alive(pid: u32) -> bool {
    !matches!(open(pid), Opened::Gone)
}

/// When the process started, in the .NET ticks PowerShell's `StartTime.Ticks`
/// printed (the ledgers earlier versions wrote hold those), and its executable.
pub(crate) fn birth_and_executable(pid: u32) -> Option<(String, String)> {
    let Opened::Running(process) = open(pid) else {
        return None;
    };
    let handle = process.as_raw_handle() as HANDLE;
    let mut created = FILETIME::default();
    let (mut exited, mut kernel, mut user) = (created, created, created);
    let mut path = vec![0_u16; PATH_UNITS];
    let mut units = PATH_UNITS as u32;
    // SAFETY: `process` keeps the handle open, and every pointer is to a live
    // local of the size the call is told.
    let read = unsafe {
        GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) != 0
            && QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut units)
                != 0
    };
    if !read || units == 0 {
        return None;
    }
    let filetime = u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime);
    Some((
        filetime.checked_add(FILETIME_EPOCH_TICKS)?.to_string(),
        String::from_utf16_lossy(path.get(..units as usize)?),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    /// Ends its process on every way out of a test, a failed one too.
    struct WaitingChild(Child);

    impl WaitingChild {
        fn end(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    impl Drop for WaitingChild {
        fn drop(&mut self) {
            self.end();
        }
    }

    fn waiting_child(program: &std::path::Path) -> WaitingChild {
        WaitingChild(
            Command::new(program)
                .args(["-n", "31", "127.0.0.1"])
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn system32() -> std::path::PathBuf {
        std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32")
    }

    fn ping() -> std::path::PathBuf {
        system32().join("ping.exe")
    }

    #[test]
    fn a_pid_is_alive_until_its_process_ends_even_while_a_handle_is_held() {
        let mut child = waiting_child(&ping());
        let pid = child.0.id();
        assert!(is_alive(pid));
        assert!(!is_alive(pid + 1), "a PID of its own, not the rounded one");
        child.end();
        // `child` still holds the process handle, so the PID cannot be reused.
        assert!(!is_alive(pid));
        assert_eq!(birth_and_executable(pid), None);
    }

    #[test]
    fn a_protected_process_is_alive_and_has_no_identity() {
        // The System process: always there, never opened.
        assert!(is_alive(4));
        assert_eq!(birth_and_executable(4), None);
    }

    #[test]
    fn a_path_outside_the_console_code_page_is_read_whole() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Übung 録画.exe");
        std::fs::copy(ping(), &program).unwrap();
        let mut child = waiting_child(&program);
        let (_, executable) = birth_and_executable(child.0.id()).unwrap();
        child.end();
        assert!(executable.ends_with("Übung 録画.exe"), "{executable}");
    }

    /// A ledger an earlier version wrote names its processes by what
    /// PowerShell printed: the same process must read the same here.
    #[test]
    fn the_identity_is_the_one_powershell_printed() {
        let mut child = waiting_child(&ping());
        let script = format!(
            "$target = Get-Process -Id {}; $target.StartTime.ToUniversalTime().Ticks.ToString() + '|' + $target.Path",
            child.0.id()
        );
        let output = Command::new(system32().join(r"WindowsPowerShell\v1.0\powershell.exe"))
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &script,
            ])
            .output();
        let identity = birth_and_executable(child.0.id());
        child.end();
        let (birth, executable) = identity.unwrap();
        let printed = String::from_utf8_lossy(&output.unwrap().stdout).into_owned();
        assert_eq!(
            printed.trim().to_lowercase(),
            format!("{birth}|{executable}").to_lowercase()
        );
    }
}
