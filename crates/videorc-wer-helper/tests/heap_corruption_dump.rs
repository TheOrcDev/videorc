//! End to end on a real Windows Error Reporting service: a child process
//! registers the built helper DLL, holds invented UTF-8 and UTF-16LE heap
//! markers referenced directly from its stacks (where read screen text lives),
//! corrupts its heap (the field crash's 0xC0000374), and the test verifies
//! `videorc-backend-<pid>-wer.dmp` carries stacks/modules/exception info while
//! containing neither marker.
//!
//! Ignored by default: it needs WER enabled on the host, crashes a process
//! on purpose, and writes an HKCU value it removes again. Start it from a
//! logged-in Windows desktop session (WER does not report crashes started from
//! a non-interactive SSH session / Session 0). Run it with
//! `cargo test -p videorc-wer-helper --test heap_corruption_dump -- --ignored`
//! after `cargo build -p videorc-wer-helper` built the DLL.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use videorc_wer_helper::minidump::{
    build_test_marker, build_test_marker_utf16, contains_marker, parse_summary,
};
use videorc_wer_helper::{HELPER_DLL_NAME, forget_helper_module, helper_dump_file_name, register};
use windows::Win32::System::Diagnostics::Debug::MiniDumpWithIndirectlyReferencedMemory;
use windows::Win32::System::Memory::{GetProcessHeap, HEAP_FLAGS, HeapAlloc, HeapFree};
use windows::core::HSTRING;

const CHILD_DIR_ENV: &str = "VIDEORC_WER_HELPER_TEST_DUMP_DIR";
const STATUS_HEAP_CORRUPTION: u32 = 0xC000_0374;
const CRASH_UTF8_SALT: u32 = 0x51A1_0001;
const CRASH_UTF16_SALT: u32 = 0x51A1_0002;
const WORKER_UTF8_SALT: u32 = 0x51A1_0003;
const WORKER_UTF16_SALT: u32 = 0x51A1_0004;

const CHILD_WAIT_TIMEOUT: Duration = Duration::from_secs(60);

fn wait_with_timeout(child: &mut Child, timeout: Duration) -> ExitStatus {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().expect("poll WER helper test child") {
            return status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("WER helper test child did not exit within {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn helper_dll() -> PathBuf {
    let deps = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let profile = deps.parent().unwrap().to_path_buf();
    [profile.join(HELPER_DLL_NAME), deps.join(HELPER_DLL_NAME)]
        .into_iter()
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "{HELPER_DLL_NAME} is not built next to {}; run `cargo build -p videorc-wer-helper` first",
                deps.display()
            )
        })
}

fn build_hstring_marker(salt: u32) -> HSTRING {
    let mut wide = build_test_marker_utf16(salt);
    let hstring = HSTRING::from_wide(&wide);
    for unit in &mut wide {
        // SAFETY: `unit` is a valid, aligned, exclusively borrowed `u16`.
        unsafe { std::ptr::write_volatile(unit, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    hstring
}

/// The child half: register, hold stack-referenced UTF-8 and UTF-16LE heap
/// markers on both a background worker thread and the crashing thread, then
/// free one heap block twice.
fn corrupt_heap_after_registering(dump_dir: &Path) -> ! {
    // `cargo test` hands this child error mode 0x3; registering must clear
    // SEM_NOGPFAULTERRORBOX or WER never reports the crash.
    let inherited = register(&helper_dll(), dump_dir).expect("register the WER helper");
    eprintln!("child inherited error mode {inherited:#x}");

    let worker_ready = Arc::new(Barrier::new(2));
    let worker_ready_bg = Arc::clone(&worker_ready);
    std::thread::spawn(move || {
        let utf8 = build_test_marker(WORKER_UTF8_SALT);
        let winrt = build_hstring_marker(WORKER_UTF16_SALT);
        let utf8_ptr = utf8.as_ptr();
        let utf16_ptr = winrt.as_ptr();
        std::hint::black_box((utf8_ptr, utf16_ptr));
        worker_ready_bg.wait();
        loop {
            std::thread::sleep(Duration::from_secs(60));
            std::hint::black_box((&utf8, &winrt, utf8_ptr, utf16_ptr));
        }
    });
    worker_ready.wait();

    let utf8 = build_test_marker(CRASH_UTF8_SALT);
    let winrt = build_hstring_marker(CRASH_UTF16_SALT);
    let utf8_ptr = utf8.as_ptr();
    let utf16_ptr = winrt.as_ptr();
    std::hint::black_box((utf8_ptr, utf16_ptr));

    // SAFETY: deliberately invalid; this process exists to die of it.
    unsafe {
        let heap = GetProcessHeap().unwrap();
        let block = HeapAlloc(heap, HEAP_FLAGS(0), 64);
        let _ = HeapFree(heap, HEAP_FLAGS(0), Some(block));
        let _ = HeapFree(heap, HEAP_FLAGS(0), Some(block));
    }
    std::hint::black_box((&utf8, &winrt, utf8_ptr, utf16_ptr));
    // Only reached when the heap did not notice the double free.
    std::process::exit(3);
}

#[test]
#[ignore = "crashes a process and needs the WER service; run with --ignored"]
fn a_heap_corruption_crash_leaves_a_helper_dump() {
    if let Some(dir) = std::env::var_os(CHILD_DIR_ENV) {
        corrupt_heap_after_registering(Path::new(&dir));
    }
    let dump_dir = std::env::temp_dir().join(format!("videorc-wer-helper-{}", std::process::id()));
    std::fs::create_dir_all(&dump_dir).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "a_heap_corruption_crash_leaves_a_helper_dump",
            "--nocapture",
        ])
        .env(CHILD_DIR_ENV, &dump_dir)
        .spawn()
        .unwrap();
    let pid = child.id();
    let status = wait_with_timeout(&mut child, CHILD_WAIT_TIMEOUT);
    let dump = dump_dir.join(helper_dump_file_name(pid));
    let deadline = Instant::now() + Duration::from_secs(60);
    while !dump.metadata().is_ok_and(|metadata| metadata.len() > 0) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
    }
    let _ = forget_helper_module(&helper_dll());
    assert_eq!(
        status.code().map(|code| code as u32),
        Some(STATUS_HEAP_CORRUPTION),
        "the child must die of heap corruption"
    );
    let size = dump.metadata().map(|metadata| metadata.len()).unwrap_or(0);
    assert!(size > 0, "no helper dump at {}", dump.display());
    let bytes = std::fs::read(&dump).unwrap();
    let summary = parse_summary(&bytes).expect("the helper dump must be a valid MDMP minidump");
    assert_eq!(
        summary.exception_code,
        Some(STATUS_HEAP_CORRUPTION),
        "the dump must carry the crash's exception record"
    );
    assert_eq!(
        summary.flags & (MiniDumpWithIndirectlyReferencedMemory.0 as u64),
        0,
        "the dump must not enable MiniDumpWithIndirectlyReferencedMemory"
    );
    assert!(
        summary.threads_with_stack >= 2,
        "the dump must retain thread stacks for symbolication: {summary:?}"
    );
    assert!(
        summary.modules_count >= 1 && summary.modules_with_cv_record >= 1,
        "the dump must retain modules and CodeView PDB records: {summary:?}"
    );
    assert!(
        summary.has_thread_info,
        "the dump must retain ThreadInfoListStream: {summary:?}"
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
            "WER helper dump leaked {label} heap marker"
        );
    }
    let _ = std::fs::remove_dir_all(&dump_dir);
}
