//! In-process minidump on native crashes (Windows).
//!
//! The backend runs as an app child, and Windows Error Reporting does not
//! reliably write LocalDumps for it (observed: access violations with no dump
//! even with a per-exe LocalDumps key). Native faults (`0xC0000005` in FFI or
//! system DLL threads) never reach the Rust panic hook, so without a dump the
//! supervisor's crash record only has an exit code.
//!
//! This installs a top-level unhandled-exception filter that writes one
//! minidump (stacks, thread info, loaded AND unloaded modules, leaving out
//! heap and indirectly referenced memory) to
//! `%APPDATA%\Videorc\backend-dumps\videorc-backend-<pid>.dmp`, then returns
//! `EXCEPTION_CONTINUE_SEARCH` so the process still terminates with the
//! original exception code and the supervisor's restart/crash-record path is
//! unchanged.
//!
//! The filter never runs for fail-fast terminations (heap corruption,
//! 0xC0000374), so `install` also registers `videorc_wer_helper.dll` with
//! WER, which dumps those from WerFault.exe using the same dump flags. That
//! registration clears an inherited SEM_NOGPFAULTERRORBOX error-mode bit, with
//! which WER skips the process entirely: a backend started by cargo or Node
//! inherits it (0x3, 0x8003); the packaged app hands over 0x8001, which lacks
//! it. Both startup and registration also set WER's no-heap flags so OS WER
//! reports omit process heap memory.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

use windows::Win32::Foundation::{CloseHandle, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE,
};
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_POINTERS, LPTOP_LEVEL_EXCEPTION_FILTER, MINIDUMP_EXCEPTION_INFORMATION,
    MiniDumpWriteDump, SetUnhandledExceptionFilter,
};
use windows::Win32::System::Threading::{
    CreateThread, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
    THREAD_CREATION_FLAGS, WaitForSingleObject,
};
use windows::core::PCWSTR;

const EXCEPTION_CONTINUE_SEARCH: i32 = 0;

/// NUL-terminated wide path, computed once at install so the filter itself
/// does no allocation or path work inside a crashed process.
static DUMP_PATH: OnceLock<Vec<u16>> = OnceLock::new();
static PREVIOUS_FILTER: OnceLock<LPTOP_LEVEL_EXCEPTION_FILTER> = OnceLock::new();

pub fn dump_directory() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(|appdata| PathBuf::from(appdata).join("Videorc").join("backend-dumps"))
}

/// Install once at startup. Best-effort: failures are logged and ignored.
pub fn install() {
    // Ask OS WER not to collect heap dumps even if APPDATA is unset or the
    // dump directory cannot be created.
    videorc_wer_helper::disable_wer_heap_dumps();
    let Some(directory) = dump_directory() else {
        tracing::warn!("[crash-dump] APPDATA is unset; native crash dumps disabled");
        return;
    };
    if let Err(error) = std::fs::create_dir_all(&directory) {
        tracing::warn!(error = %error, "[crash-dump] could not create dump directory");
        return;
    }
    let removed = videorc_wer_helper::cleanup_legacy_dumps(&directory);
    if removed > 0 {
        tracing::info!(removed, "[crash-dump] removed legacy crash dumps");
    }
    if !install_exception_filter(&directory) {
        return;
    }
    register_wer_helper(&directory);
}

/// Installs the in-process unhandled-exception filter for `directory` and asks
/// Windows Error Reporting not to attach heap dumps for this process.
fn install_exception_filter(directory: &Path) -> bool {
    if let Err(error) = std::fs::create_dir_all(directory) {
        tracing::warn!(error = %error, "[crash-dump] could not create dump directory");
        return false;
    }
    let path = directory.join(videorc_wer_helper::in_process_dump_file_name(
        std::process::id(),
    ));
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    if DUMP_PATH.set(wide).is_err() {
        return false; // already installed
    }
    videorc_wer_helper::disable_wer_heap_dumps();
    // SAFETY: installs a process-wide filter; the callback only reads statics
    // initialised above and calls async-signal-tolerant Win32 APIs.
    let previous = unsafe { SetUnhandledExceptionFilter(Some(write_dump_filter)) };
    let _ = PREVIOUS_FILTER.set(previous);
    tracing::info!(path = %path.display(), "[crash-dump] native crash dumps enabled");
    true
}

/// Fail-fast terminations (heap corruption, 0xC0000374) never run the filter
/// above: the 2026-11-01 field bundle had five such exits and no dump file.
/// WER still sees them, so the helper DLL beside this exe is registered to
/// write `videorc-backend-<pid>-wer.dmp` into the same directory from
/// WerFault.exe. A dev run without the DLL built only loses that coverage.
fn register_wer_helper(directory: &std::path::Path) {
    let helper = match std::env::current_exe() {
        Ok(exe) => exe.with_file_name(videorc_wer_helper::HELPER_DLL_NAME),
        Err(error) => {
            tracing::warn!(error = %error, "[crash-dump] cannot locate the WER helper");
            return;
        }
    };
    match videorc_wer_helper::register(&helper, directory) {
        Ok(inherited_error_mode) => tracing::info!(
            helper = %helper.display(),
            inherited_error_mode = format_args!("{inherited_error_mode:#x}"),
            "[crash-dump] WER helper registered for fail-fast crashes"
        ),
        Err(reason) => tracing::warn!(
            "[crash-dump] fail-fast crashes (heap corruption) will leave no dump: {reason}"
        ),
    }
}

/// Longest the crashing thread waits for the dump. A crash can happen while
/// the loader or heap lock is held, and `MiniDumpWriteDump` (or even starting
/// the writer thread) then deadlocks: an earlier in-filter version turned a
/// crash into a permanent hang with a 0-byte dump (2026-10-23 18:52), so the
/// supervisor never restarted the backend. The dump is now written on its own
/// thread and abandoned after this bound, so the process always terminates.
const DUMP_WRITE_TIMEOUT_MS: u32 = 20_000;

static CRASH_EXCEPTION: AtomicPtr<EXCEPTION_POINTERS> = AtomicPtr::new(std::ptr::null_mut());
static CRASH_THREAD_ID: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn write_dump_filter(info: *const EXCEPTION_POINTERS) -> i32 {
    CRASH_EXCEPTION.store(info as *mut EXCEPTION_POINTERS, Ordering::SeqCst);
    CRASH_THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
    // SAFETY: the writer only reads the statics above and the dump path; the
    // crashing thread (and its exception record) stays parked in this filter
    // until the wait below returns.
    if let Ok(writer) = unsafe {
        CreateThread(
            None,
            0,
            Some(dump_writer_thread),
            None,
            THREAD_CREATION_FLAGS(0),
            None,
        )
    } {
        let _ = unsafe { WaitForSingleObject(writer, DUMP_WRITE_TIMEOUT_MS) };
        let _ = unsafe { CloseHandle(writer) };
    }
    match PREVIOUS_FILTER.get().copied().flatten() {
        // SAFETY: chaining to whatever filter was installed before ours.
        Some(previous) => unsafe { previous(info) },
        None => EXCEPTION_CONTINUE_SEARCH,
    }
}

unsafe extern "system" fn dump_writer_thread(_: *mut core::ffi::c_void) -> u32 {
    let Some(path) = DUMP_PATH.get() else {
        return 1;
    };
    // SAFETY: path is a NUL-terminated wide string owned by a static.
    let Ok(file) = (unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_MODE(0),
            None,
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }) else {
        return 1;
    };
    let exception = MINIDUMP_EXCEPTION_INFORMATION {
        ThreadId: CRASH_THREAD_ID.load(Ordering::SeqCst),
        ExceptionPointers: CRASH_EXCEPTION.load(Ordering::SeqCst),
        ClientPointers: false.into(),
    };
    let dump_type = videorc_wer_helper::crash_dump_type();
    // SAFETY: valid process/file handles; the exception pointers belong to
    // the crashing thread, which is blocked waiting for this thread.
    let _ = unsafe {
        MiniDumpWriteDump(
            GetCurrentProcess(),
            GetCurrentProcessId(),
            file,
            dump_type,
            Some(&exception),
            None,
            None,
        )
    };
    let _ = unsafe { CloseHandle(file) };
    0
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::{Child, Command, ExitStatus};
    use std::sync::{Arc, Barrier};
    use std::time::{Duration, Instant};

    use videorc_wer_helper::minidump::{
        build_test_marker, build_test_marker_utf16, contains_marker, parse_summary,
    };
    use windows::Win32::System::Diagnostics::Debug::{
        GetErrorMode, MINIDUMP_TYPE, MiniDumpWithIndirectlyReferencedMemory, RaiseException,
        SEM_NOGPFAULTERRORBOX, SetErrorMode, THREAD_ERROR_MODE,
    };
    use windows::core::HSTRING;

    use super::*;
    use crate::say_point_match::{FracRect, OcrWord};

    const CHILD_DIR_ENV: &str = "VIDEORC_CRASH_DUMP_TEXT_TEST_DIR";
    const CONTROL_DIR_ENV: &str = "VIDEORC_CRASH_DUMP_CONTROL_TEST_DIR";
    const STATUS_ACCESS_VIOLATION: u32 = 0xC000_0005;
    const EXCEPTION_NONCONTINUABLE: u32 = 0x0000_0001;
    /// Longer than `DUMP_WRITE_TIMEOUT_MS` (20 s) so a healthy child finishes
    /// its dump while a wedged child is killed and reaped instead of hanging
    /// the Windows test suite.
    const CHILD_WAIT_TIMEOUT: Duration = Duration::from_secs(35);

    const CRASH_UTF8_SALT: u32 = 0x72A1_0001;
    const CRASH_UTF16_SALT: u32 = 0x72A1_0002;
    const WORKER_UTF8_SALT: u32 = 0x72A1_0003;
    const WORKER_UTF16_SALT: u32 = 0x72A1_0004;
    const CONTROL_UTF8_SALT: u32 = 0x72A1_0005;
    const CONTROL_UTF16_SALT: u32 = 0x72A1_0006;

    fn wait_with_timeout(child: &mut Child, timeout: Duration, label: &str) -> ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = child.try_wait().expect("poll crash test child") {
                return status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("{label} did not exit within {timeout:?}");
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn build_hstring_marker(salt: u32) -> HSTRING {
        let mut wide = build_test_marker_utf16(salt);
        let hstring = HSTRING::from_wide(&wide);
        for unit in &mut wide {
            // SAFETY: `unit` is a valid, aligned, exclusively borrowed `u16`.
            unsafe { std::ptr::write_volatile(unit, 0) };
        }
        std::sync::atomic::compiler_fence(Ordering::SeqCst);
        hstring
    }

    fn sample_rect() -> FracRect {
        FracRect {
            x: 0.1,
            y: 0.1,
            w: 0.2,
            h: 0.05,
        }
    }

    #[inline(never)]
    fn crash_while_holding_read_text(word: OcrWord, winrt_word: HSTRING) -> ! {
        let utf8_ptr = word.text.as_ptr();
        let utf16_ptr = winrt_word.as_ptr();
        std::hint::black_box((utf8_ptr, utf16_ptr));
        // SAFETY: deliberate non-continuable exception in an isolated test
        // child to exercise the installed unhandled-exception filter.
        unsafe {
            RaiseException(STATUS_ACCESS_VIOLATION, EXCEPTION_NONCONTINUABLE, None);
        }
        std::hint::black_box((&word, &winrt_word, utf8_ptr, utf16_ptr));
        std::process::exit(3);
    }

    fn run_crashing_child(dump_dir: &Path) -> ! {
        // Keep the child headless so Windows terminates cleanly after our
        // filter writes the dump instead of waiting on a crash dialog or WER.
        // SAFETY: plain process-wide error mode flag update.
        unsafe {
            let mode = GetErrorMode();
            SetErrorMode(THREAD_ERROR_MODE(mode | SEM_NOGPFAULTERRORBOX.0));
        }
        assert!(
            install_exception_filter(dump_dir),
            "in-process crash filter must install in child"
        );

        // Simulate the Point OCR worker thread holding live UTF-8 `OcrWord`
        // and WinRT UTF-16 `HSTRING` buffers while another thread crashes.
        let worker_ready = Arc::new(Barrier::new(2));
        let worker_ready_bg = Arc::clone(&worker_ready);
        std::thread::spawn(move || {
            let worker_word = OcrWord {
                text: build_test_marker(WORKER_UTF8_SALT),
                rect: sample_rect(),
            };
            let worker_winrt = build_hstring_marker(WORKER_UTF16_SALT);
            let utf8_ptr = worker_word.text.as_ptr();
            let utf16_ptr = worker_winrt.as_ptr();
            std::hint::black_box((utf8_ptr, utf16_ptr));
            worker_ready_bg.wait();
            loop {
                std::thread::sleep(Duration::from_secs(60));
                std::hint::black_box((&worker_word, &worker_winrt, utf8_ptr, utf16_ptr));
            }
        });
        worker_ready.wait();

        // Also hold live UTF-8 `OcrWord` and WinRT UTF-16 `HSTRING` buffers
        // directly on the crashing thread's stack.
        let word = OcrWord {
            text: build_test_marker(CRASH_UTF8_SALT),
            rect: sample_rect(),
        };
        let winrt_word = build_hstring_marker(CRASH_UTF16_SALT);
        crash_while_holding_read_text(word, winrt_word);
    }

    /// Forces a real unhandled exception through the production
    /// `write_dump_filter` path while both a worker thread and the crashing
    /// thread hold live `OcrWord` (UTF-8) and `HSTRING` (UTF-16LE) buffers
    /// referenced from their stacks. Without removing
    /// `MiniDumpWithIndirectlyReferencedMemory`, this test fails because the
    /// markers land in `videorc-backend-<pid>.dmp`.
    #[test]
    fn in_process_crash_dump_excludes_live_screen_text_and_keeps_stacks_and_modules() {
        if let Some(dir) = std::env::var_os(CHILD_DIR_ENV) {
            run_crashing_child(Path::new(&dir));
        }

        let dump_dir = std::env::temp_dir().join(format!(
            "videorc-backend-crash-dump-text-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dump_dir);
        std::fs::create_dir_all(&dump_dir).unwrap();

        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "windows_crash_dump::tests::in_process_crash_dump_excludes_live_screen_text_and_keeps_stacks_and_modules",
                "--nocapture",
            ])
            .env(CHILD_DIR_ENV, &dump_dir)
            .spawn()
            .unwrap();
        let pid = child.id();
        let status = wait_with_timeout(&mut child, CHILD_WAIT_TIMEOUT, "crash dump child");
        let dump_path = dump_dir.join(videorc_wer_helper::in_process_dump_file_name(pid));
        let bytes = std::fs::read(&dump_path).unwrap_or_else(|error| {
            panic!("expected crash dump at {}: {error}", dump_path.display())
        });
        assert!(
            !videorc_wer_helper::minidump::is_legacy_leaky_dump_header(&bytes),
            "new fixed-version dump must not be classified as legacy"
        );
        // Verify on a real Windows fixed-version dump that one-time legacy
        // cleanup leaves it intact ("a new dump stays").
        let foreign = dump_dir.join("backend-crashes.json");
        std::fs::write(&foreign, r#"{"records":[]}"#).unwrap();
        assert_eq!(videorc_wer_helper::cleanup_legacy_dumps(&dump_dir), 0);
        assert!(dump_path.is_file(), "a new dump must stay");
        assert!(foreign.is_file(), "a foreign file must stay");
        let _ = std::fs::remove_dir_all(&dump_dir);

        assert_eq!(
            status.code().map(|code| code as u32),
            Some(STATUS_ACCESS_VIOLATION),
            "child must exit with STATUS_ACCESS_VIOLATION"
        );
        let summary = parse_summary(&bytes).expect("crash dump must be a valid MDMP minidump");
        assert_eq!(
            summary.exception_code,
            Some(STATUS_ACCESS_VIOLATION),
            "dump must keep the exception record"
        );
        assert_eq!(
            summary.flags & (MiniDumpWithIndirectlyReferencedMemory.0 as u64),
            0,
            "dump must not enable MiniDumpWithIndirectlyReferencedMemory"
        );
        assert!(
            summary.threads_with_stack >= 2,
            "dump must retain thread stacks for symbolication: {summary:?}"
        );
        assert!(
            summary.modules_count >= 1 && summary.modules_with_cv_record >= 1,
            "dump must retain loaded modules and CodeView PDB records: {summary:?}"
        );
        assert!(
            summary.has_thread_info,
            "dump must retain ThreadInfoListStream: {summary:?}"
        );

        for (label, salt) in [
            ("crashing-thread UTF-8", CRASH_UTF8_SALT),
            ("crashing-thread UTF-16", CRASH_UTF16_SALT),
            ("worker-thread UTF-8", WORKER_UTF8_SALT),
            ("worker-thread UTF-16", WORKER_UTF16_SALT),
        ] {
            let marker = build_test_marker(salt);
            assert!(
                !contains_marker(&bytes, &marker),
                "in-process crash dump leaked {label} screen-text marker"
            );
        }
    }

    fn run_control_child(dump_dir: &Path) -> ! {
        let control_path = dump_dir.join("control-indirect.dmp");
        let holder_ready = Arc::new(Barrier::new(2));
        let dump_done = Arc::new(Barrier::new(2));
        let holder_ready_bg = Arc::clone(&holder_ready);
        let dump_done_bg = Arc::clone(&dump_done);

        let holder = std::thread::spawn(move || {
            let word = OcrWord {
                text: build_test_marker(CONTROL_UTF8_SALT),
                rect: sample_rect(),
            };
            let winrt_word = build_hstring_marker(CONTROL_UTF16_SALT);
            let utf8_ptr = word.text.as_ptr();
            let utf16_ptr = winrt_word.as_ptr();
            std::hint::black_box((utf8_ptr, utf16_ptr));
            holder_ready_bg.wait();
            dump_done_bg.wait();
            std::hint::black_box((&word, &winrt_word, utf8_ptr, utf16_ptr));
        });

        holder_ready.wait();
        let wide_path: Vec<u16> = control_path
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        // SAFETY: isolated child process writes a minidump of itself to a
        // fresh temp file while `holder` is parked with live stack pointers to
        // `word` and `winrt_word`.
        unsafe {
            let file = CreateFileW(
                PCWSTR(wide_path.as_ptr()),
                GENERIC_WRITE.0,
                FILE_SHARE_MODE(0),
                None,
                CREATE_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .expect("create control dump");
            let leaky_flags = MINIDUMP_TYPE(
                videorc_wer_helper::crash_dump_type().0 | MiniDumpWithIndirectlyReferencedMemory.0,
            );
            MiniDumpWriteDump(
                GetCurrentProcess(),
                GetCurrentProcessId(),
                file,
                leaky_flags,
                None,
                None,
                None,
            )
            .expect("write control dump");
            let _ = CloseHandle(file);
        }
        dump_done.wait();
        holder.join().unwrap();
        std::process::exit(0);
    }

    /// Positive control: runs in its own isolated child process (so
    /// `MiniDumpWriteDump` never suspends threads in the shared test runner)
    /// and proves that the previous flag
    /// (`MiniDumpWithIndirectlyReferencedMemory`) captures both UTF-8
    /// `OcrWord` and UTF-16LE `HSTRING` buffers referenced from a thread stack.
    #[test]
    fn control_indirect_memory_flag_captures_live_screen_text_markers() {
        if let Some(dir) = std::env::var_os(CONTROL_DIR_ENV) {
            run_control_child(Path::new(&dir));
        }

        let dir = std::env::temp_dir().join(format!(
            "videorc-backend-crash-dump-control-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "windows_crash_dump::tests::control_indirect_memory_flag_captures_live_screen_text_markers",
                "--nocapture",
            ])
            .env(CONTROL_DIR_ENV, &dir)
            .spawn()
            .unwrap();
        let status = wait_with_timeout(&mut child, CHILD_WAIT_TIMEOUT, "control dump child");
        let control_path = dir.join("control-indirect.dmp");
        let bytes = std::fs::read(&control_path).unwrap_or_else(|error| {
            panic!(
                "expected control dump at {}: {error}",
                control_path.display()
            )
        });
        assert!(
            videorc_wer_helper::minidump::is_legacy_leaky_dump_header(&bytes),
            "real dump with MiniDumpWithIndirectlyReferencedMemory must be classified as legacy"
        );
        // Verify on a real Windows legacy dump that one-time cleanup removes
        // Videorc's matching dump name while keeping foreign files.
        let legacy_named = dir.join(videorc_wer_helper::in_process_dump_file_name(9001));
        let foreign = dir.join("other-app-9001.dmp");
        std::fs::write(&legacy_named, &bytes).unwrap();
        std::fs::write(&foreign, &bytes).unwrap();
        assert_eq!(videorc_wer_helper::cleanup_legacy_dumps(&dir), 1);
        assert!(!legacy_named.exists(), "legacy dump must be removed once");
        assert!(foreign.is_file(), "foreign dump file must stay");
        let _ = std::fs::remove_dir_all(&dir);

        assert!(
            status.success(),
            "control dump child must exit cleanly, got {status}"
        );
        let utf8_marker = build_test_marker(CONTROL_UTF8_SALT);
        let utf16_marker = build_test_marker(CONTROL_UTF16_SALT);
        assert!(
            contains_marker(&bytes, &utf8_marker),
            "control dump with MiniDumpWithIndirectlyReferencedMemory should capture UTF-8 OcrWord"
        );
        assert!(
            contains_marker(&bytes, &utf16_marker),
            "control dump with MiniDumpWithIndirectlyReferencedMemory should capture UTF-16 HSTRING"
        );
    }
}
