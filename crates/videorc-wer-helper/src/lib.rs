//! Windows Error Reporting runtime-exception module for `videorc-backend`.
//!
//! The backend's in-process minidump (`windows_crash_dump.rs`) is an
//! unhandled-exception filter, and Windows never runs that filter for a
//! fail-fast termination. Heap corruption ends the process that way: the
//! 2026-11-01 field bundle (0.17.4, Intel Iris Xe) holds five backend exits
//! with 0xC0000374 and an empty dump folder, although the filter creates its
//! file before it writes a byte.
//!
//! WER does see those crashes. The backend registers this DLL with
//! `WerRegisterRuntimeExceptionModule`; on a crash WerFault.exe loads it and
//! calls [`OutOfProcessExceptionEventCallback`] with the crashed process's
//! handle, from outside the broken process. The callback reads the dump
//! directory from the backend's [`WerRegistration`], writes
//! `videorc-backend-<pid>-wer.dmp` beside the in-process dumps, and never
//! claims the crash, so WER's own reporting and the supervisor's crash
//! record are unchanged. A crash the in-process filter already dumped is
//! skipped.
//!
//! Windows calls these modules from 20H1 (build 19041) on, and only for DLLs
//! listed under `RuntimeExceptionHelperModules` (HKCU works, so a per-user
//! install needs no elevation).

/// The helper DLL's file name; it ships beside `videorc-backend.exe`.
pub const HELPER_DLL_NAME: &str = "videorc_wer_helper.dll";
/// "VWER", little endian.
pub const REGISTRATION_MAGIC: u32 = u32::from_le_bytes(*b"VWER");
pub const REGISTRATION_VERSION: u32 = 1;
/// UTF-16 units for the dump directory, its NUL included.
pub const DUMP_DIRECTORY_CAPACITY: usize = 520;

/// `MINIDUMP_TYPE` bits shared by both `windows_crash_dump.rs` and
/// `videorc_wer_helper.dll`: `MiniDumpWithUnloadedModules` (`0x20`) |
/// `MiniDumpWithThreadInfo` (`0x1000`).
///
/// Heap and indirectly referenced memory flags (such as
/// `MiniDumpWithIndirectlyReferencedMemory`, `MiniDumpWithFullMemory`, and
/// `MiniDumpWithDataSegs`) are intentionally excluded so heap memory—including
/// text read from the user's screen—is left out of `backend-dumps\*.dmp`.
/// Thread stacks, CPU contexts, exception records, loaded/unloaded modules,
/// and CodeView PDB records stay intact so crashes still symbolicate.
pub const CRASH_DUMP_TYPE_BITS: i32 = 0x0000_0020 | 0x0000_1000;

/// `MINIDUMP_TYPE` bits that pull heap, data segments, or indirectly
/// referenced memory into a minidump. Any dump whose header carries one of
/// these bits was written without this fix (0.39.11 and older used
/// `MiniDumpWithIndirectlyReferencedMemory`, `0x40`).
pub const FORBIDDEN_DUMP_MEMORY_BITS: u64 = 0x0000_0001 // MiniDumpWithDataSegs
    | 0x0000_0002 // MiniDumpWithFullMemory
    | 0x0000_0040 // MiniDumpWithIndirectlyReferencedMemory
    | 0x0000_0100 // MiniDumpWithProcessThreadData
    | 0x0000_0200 // MiniDumpWithPrivateReadWriteMemory
    | 0x0001_0000; // MiniDumpWithPrivateWriteCopyMemory

/// One-time marker written in `backend-dumps` after removing legacy dumps from
/// versions without this fix (0.39.11 and older).
pub const LEGACY_DUMP_CLEANUP_MARKER: &str = ".legacy-dumps-cleaned-v1";

/// `WerSetFlags` bits for `videorc-backend`: `WER_FAULT_REPORTING_FLAG_NOHEAP`
/// (`0x1`) | `WER_FAULT_REPORTING_NO_UI` (`0x20`) |
/// `WER_FAULT_REPORTING_FLAG_NO_HEAP_ON_QUEUE` (`0x40`).
///
/// Keeps WER headless and asks Windows Error Reporting not to attach heap dumps
/// when it handles a backend crash.
pub const WER_NO_HEAP_FLAGS_BITS: u32 = 0x0000_0001 | 0x0000_0020 | 0x0000_0040;

/// What the backend hands WER as the module context. WerFault reads it out of
/// the crashed process with `ReadProcessMemory`, so it is plain data with a
/// fixed layout and every bit pattern valid.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct WerRegistration {
    pub magic: u32,
    pub version: u32,
    pub dump_directory: [u16; DUMP_DIRECTORY_CAPACITY],
}

impl WerRegistration {
    /// `None` when the directory is empty, holds a NUL, or does not fit.
    pub fn new(dump_directory: &[u16]) -> Option<Self> {
        if dump_directory.is_empty()
            || dump_directory.len() >= DUMP_DIRECTORY_CAPACITY
            || dump_directory.contains(&0)
        {
            return None;
        }
        let mut registration = Self {
            magic: REGISTRATION_MAGIC,
            version: REGISTRATION_VERSION,
            dump_directory: [0; DUMP_DIRECTORY_CAPACITY],
        };
        registration.dump_directory[..dump_directory.len()].copy_from_slice(dump_directory);
        Some(registration)
    }

    /// The directory without its NUL, when this is a registration this
    /// helper version understands.
    pub fn dump_directory(&self) -> Option<&[u16]> {
        if self.magic != REGISTRATION_MAGIC || self.version != REGISTRATION_VERSION {
            return None;
        }
        let len = self.dump_directory.iter().position(|unit| *unit == 0)?;
        (len > 0).then(|| &self.dump_directory[..len])
    }
}

/// The in-process filter's dump for `pid` (`windows_crash_dump.rs`).
pub fn in_process_dump_file_name(pid: u32) -> String {
    format!("videorc-backend-{pid}.dmp")
}

/// This helper's dump for `pid`.
pub fn helper_dump_file_name(pid: u32) -> String {
    format!("videorc-backend-{pid}-wer.dmp")
}

/// Whether `name` matches the exact file name pattern written by
/// `windows_crash_dump.rs` (`videorc-backend-<pid>.dmp`) or
/// `videorc_wer_helper.dll` (`videorc-backend-<pid>-wer.dmp`).
pub fn is_backend_dump_file_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("videorc-backend-") else {
        return false;
    };
    let Some(stem) = rest.strip_suffix(".dmp") else {
        return false;
    };
    let pid = stem.strip_suffix("-wer").unwrap_or(stem);
    !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_link_or_reparse_point(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        metadata.file_type().is_symlink()
            || (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn open_file_no_follow(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path)
}

fn write_cleanup_marker(marker: &std::path::Path) {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let _ = options.open(marker);
}

/// One-time cleanup on the first start after updating past 0.39.11: removes
/// only Videorc's own dump files (`videorc-backend-<pid>.dmp` and
/// `videorc-backend-<pid>-wer.dmp`) directly inside `directory`, unless their
/// 32-byte `MDMP` header is a valid header carrying none of the forbidden heap
/// or indirectly-referenced-memory flags (so empty, truncated, or damaged
/// legacy dumps are also removed, while clean dumps written by a fixed version
/// stay).
///
/// Never follows symlinks or reparse points, never recurses, leaves foreign
/// and JSON/text files intact, retries at the next start if a matching file
/// could not be opened or removed (for example while another process is still
/// writing it), and swallows every I/O error so startup is never blocked.
/// Returns the count of removed dump files.
pub fn cleanup_legacy_dumps(directory: &std::path::Path) -> usize {
    cleanup_legacy_dumps_with(directory, |path| std::fs::remove_file(path))
}

fn cleanup_legacy_dumps_with<F>(directory: &std::path::Path, mut remove: F) -> usize
where
    F: FnMut(&std::path::Path) -> std::io::Result<()>,
{
    let Ok(dir_meta) = std::fs::symlink_metadata(directory) else {
        return 0;
    };
    if !dir_meta.file_type().is_dir() || is_link_or_reparse_point(&dir_meta) {
        return 0;
    }
    let marker = directory.join(LEGACY_DUMP_CLEANUP_MARKER);
    if std::fs::symlink_metadata(&marker).is_ok() {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        return 0;
    };

    let mut removed = 0usize;
    let mut all_removed = true;
    for entry in entries {
        let Ok(entry) = entry else {
            all_removed = false;
            continue;
        };
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !is_backend_dump_file_name(name) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            all_removed = false;
            continue;
        };
        if !meta.file_type().is_file() || is_link_or_reparse_point(&meta) {
            continue;
        }
        let mut header = [0_u8; 32];
        let keep_file = match open_file_no_follow(&path) {
            Ok(mut file) => {
                let safe_handle = file.metadata().is_ok_and(|open_meta| {
                    open_meta.file_type().is_file() && !is_link_or_reparse_point(&open_meta)
                });
                if !safe_handle {
                    true
                } else {
                    use std::io::Read;
                    file.read_exact(&mut header).is_ok()
                        && minidump::is_clean_fixed_dump_header(&header)
                }
            }
            Err(_) => {
                all_removed = false;
                true
            }
        };
        if keep_file {
            continue;
        }
        // Re-check before unlinking so we never remove a symlink or directory.
        let still_regular_file = std::fs::symlink_metadata(&path).is_ok_and(|current| {
            current.file_type().is_file() && !is_link_or_reparse_point(&current)
        });
        if !still_regular_file {
            continue;
        }
        if remove(&path).is_ok() {
            removed += 1;
        } else {
            all_removed = false;
        }
    }

    if all_removed {
        write_cleanup_marker(&marker);
    }
    removed
}

#[cfg(windows)]
mod windows_module;

#[cfg(windows)]
pub use windows_module::{crash_dump_type, disable_wer_heap_dumps, forget_helper_module, register};

/// Pure minidump inspection and marker helpers used by crash-dump tests across
/// `videorc-wer-helper` and `videorc-backend`.
pub mod minidump {
    const SIGNATURE: u32 = u32::from_le_bytes(*b"MDMP");
    const THREAD_LIST_STREAM: u32 = 3;
    const MODULE_LIST_STREAM: u32 = 4;
    const EXCEPTION_STREAM: u32 = 6;
    const UNLOADED_MODULE_LIST_STREAM: u32 = 14;
    const THREAD_INFO_LIST_STREAM: u32 = 17;

    /// `MINIDUMP_THREAD` size in `minidumpapiset.h` (`#[repr(C, packed(4))]`).
    const THREAD_ENTRY_SIZE: usize = 48;
    /// `MINIDUMP_MODULE` size in `minidumpapiset.h` (`#[repr(C, packed(4))]`).
    const MODULE_ENTRY_SIZE: usize = 108;

    /// Structural summary of a Windows minidump (`MDMP`) file, enough to verify
    /// that stacks, modules, CodeView PDB records, and exception info survived
    /// without needing WinDbg on the test host.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct MinidumpSummary {
        pub flags: u64,
        pub exception_code: Option<u32>,
        pub threads_with_stack: usize,
        pub modules_count: usize,
        pub modules_with_cv_record: usize,
        pub has_thread_info: bool,
        pub has_unloaded_modules: bool,
    }

    fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
        let end = offset.checked_add(4)?;
        Some(u32::from_le_bytes(bytes.get(offset..end)?.try_into().ok()?))
    }

    fn read_u64(bytes: &[u8], offset: usize) -> Option<u64> {
        let end = offset.checked_add(8)?;
        Some(u64::from_le_bytes(bytes.get(offset..end)?.try_into().ok()?))
    }

    fn has_range(bytes: &[u8], rva: usize, size: usize) -> bool {
        size > 0 && rva.checked_add(size).is_some_and(|end| end <= bytes.len())
    }

    /// Whether the first 32 bytes are a valid `MDMP` minidump header whose
    /// `Flags` include heap or indirectly referenced memory (as written by
    /// 0.39.11 and older).
    pub fn is_legacy_leaky_dump_header(header: &[u8]) -> bool {
        let Some(signature) = read_u32(header, 0) else {
            return false;
        };
        if signature != SIGNATURE {
            return false;
        }
        let Some(flags) = read_u64(header, 24) else {
            return false;
        };
        flags & crate::FORBIDDEN_DUMP_MEMORY_BITS != 0
    }

    /// Whether the first 32 bytes are a valid `MDMP` minidump header whose
    /// `Flags` carry none of the forbidden heap or indirectly-referenced-memory
    /// bits (as written by versions with this fix).
    pub fn is_clean_fixed_dump_header(header: &[u8]) -> bool {
        let Some(signature) = read_u32(header, 0) else {
            return false;
        };
        if signature != SIGNATURE {
            return false;
        }
        let Some(flags) = read_u64(header, 24) else {
            return false;
        };
        flags & crate::FORBIDDEN_DUMP_MEMORY_BITS == 0
    }

    /// Parses the header and key streams of a Windows minidump.
    pub fn parse_summary(bytes: &[u8]) -> Option<MinidumpSummary> {
        if read_u32(bytes, 0)? != SIGNATURE {
            return None;
        }
        let streams = read_u32(bytes, 8)? as usize;
        let directory = read_u32(bytes, 12)? as usize;
        let flags = read_u64(bytes, 24)?;
        let mut summary = MinidumpSummary {
            flags,
            exception_code: None,
            threads_with_stack: 0,
            modules_count: 0,
            modules_with_cv_record: 0,
            has_thread_info: false,
            has_unloaded_modules: false,
        };
        for index in 0..streams {
            let entry = directory.checked_add(index.checked_mul(12)?)?;
            let stream_type = read_u32(bytes, entry)?;
            let data_size = read_u32(bytes, entry.checked_add(4)?)? as usize;
            let rva = read_u32(bytes, entry.checked_add(8)?)? as usize;
            if data_size == 0 || !has_range(bytes, rva, data_size) {
                continue;
            }
            match stream_type {
                EXCEPTION_STREAM => {
                    // ThreadId (u32), alignment (u32), ExceptionRecord.ExceptionCode (u32).
                    summary.exception_code = read_u32(bytes, rva.checked_add(8)?);
                }
                THREAD_LIST_STREAM => {
                    let count = read_u32(bytes, rva)? as usize;
                    let list_start = rva.checked_add(4)?;
                    for i in 0..count {
                        let thread = list_start.checked_add(i.checked_mul(THREAD_ENTRY_SIZE)?)?;
                        if thread.checked_add(THREAD_ENTRY_SIZE)? > bytes.len() {
                            break;
                        }
                        // Stack: StartOfMemoryRange (u64 @ 24), DataSize (u32 @ 32), Rva (u32 @ 36).
                        let stack_size = read_u32(bytes, thread + 32)? as usize;
                        let stack_rva = read_u32(bytes, thread + 36)? as usize;
                        if has_range(bytes, stack_rva, stack_size) {
                            summary.threads_with_stack += 1;
                        }
                    }
                }
                MODULE_LIST_STREAM => {
                    let count = read_u32(bytes, rva)? as usize;
                    let list_start = rva.checked_add(4)?;
                    for i in 0..count {
                        let module = list_start.checked_add(i.checked_mul(MODULE_ENTRY_SIZE)?)?;
                        if module.checked_add(MODULE_ENTRY_SIZE)? > bytes.len() {
                            break;
                        }
                        summary.modules_count += 1;
                        // CvRecord: DataSize (u32 @ 76), Rva (u32 @ 80).
                        let cv_size = read_u32(bytes, module + 76)? as usize;
                        let cv_rva = read_u32(bytes, module + 80)? as usize;
                        if has_range(bytes, cv_rva, cv_size) {
                            summary.modules_with_cv_record += 1;
                        }
                    }
                }
                THREAD_INFO_LIST_STREAM => {
                    summary.has_thread_info = data_size >= 4;
                }
                UNLOADED_MODULE_LIST_STREAM => {
                    summary.has_unloaded_modules = data_size >= 4;
                }
                _ => {}
            }
        }
        Some(summary)
    }

    pub fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
        !needle.is_empty()
            && haystack
                .windows(needle.len())
                .any(|window| window == needle)
    }

    /// Searches `haystack` for `marker` encoded as UTF-8, UTF-16LE, or UTF-16BE.
    pub fn contains_marker(haystack: &[u8], marker: &str) -> bool {
        if contains_bytes(haystack, marker.as_bytes()) {
            return true;
        }
        let utf16le: Vec<u8> = marker.encode_utf16().flat_map(u16::to_le_bytes).collect();
        if contains_bytes(haystack, &utf16le) {
            return true;
        }
        let utf16be: Vec<u8> = marker.encode_utf16().flat_map(u16::to_be_bytes).collect();
        contains_bytes(haystack, &utf16be)
    }

    /// Generates a deterministic 32-character invented marker onto the heap so
    /// the marker string never appears in static binary data (`.rdata`).
    pub fn build_test_marker(salt: u32) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let mut out = String::with_capacity(32);
        let mut state = salt ^ 0x9E37_79B9;
        for _ in 0..32 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let idx = ((state >> 16) as usize) % ALPHABET.len();
            out.push(ALPHABET[idx] as char);
        }
        out
    }

    /// Generates the same invented marker directly as UTF-16 units without
    /// creating a UTF-8 `String` in the target process.
    pub fn build_test_marker_utf16(salt: u32) -> Vec<u16> {
        const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let mut out = Vec::with_capacity(32);
        let mut state = salt ^ 0x9E37_79B9;
        for _ in 0..32 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let idx = ((state >> 16) as usize) % ALPHABET.len();
            out.push(u16::from(ALPHABET[idx]));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn crash_dump_flags_exclude_heap_and_indirect_memory_while_keeping_modules_and_threads() {
        const MINI_DUMP_WITH_DATA_SEGS: i32 = 0x0000_0001;
        const MINI_DUMP_WITH_FULL_MEMORY: i32 = 0x0000_0002;
        const MINI_DUMP_WITH_UNLOADED_MODULES: i32 = 0x0000_0020;
        const MINI_DUMP_WITH_INDIRECTLY_REFERENCED_MEMORY: i32 = 0x0000_0040;
        const MINI_DUMP_WITH_PROCESS_THREAD_DATA: i32 = 0x0000_0100;
        const MINI_DUMP_WITH_PRIVATE_READ_WRITE_MEMORY: i32 = 0x0000_0200;
        const MINI_DUMP_WITH_THREAD_INFO: i32 = 0x0000_1000;
        const MINI_DUMP_WITH_PRIVATE_WRITE_COPY_MEMORY: i32 = 0x0001_0000;

        let forbidden = MINI_DUMP_WITH_DATA_SEGS
            | MINI_DUMP_WITH_FULL_MEMORY
            | MINI_DUMP_WITH_INDIRECTLY_REFERENCED_MEMORY
            | MINI_DUMP_WITH_PROCESS_THREAD_DATA
            | MINI_DUMP_WITH_PRIVATE_READ_WRITE_MEMORY
            | MINI_DUMP_WITH_PRIVATE_WRITE_COPY_MEMORY;
        assert_eq!(FORBIDDEN_DUMP_MEMORY_BITS, forbidden as u64);
        assert_eq!(CRASH_DUMP_TYPE_BITS & forbidden, 0);
        assert_ne!(CRASH_DUMP_TYPE_BITS & MINI_DUMP_WITH_UNLOADED_MODULES, 0);
        assert_ne!(CRASH_DUMP_TYPE_BITS & MINI_DUMP_WITH_THREAD_INFO, 0);

        const WER_NOHEAP: u32 = 0x0000_0001;
        const WER_NO_UI: u32 = 0x0000_0020;
        const WER_NO_HEAP_ON_QUEUE: u32 = 0x0000_0040;
        assert_ne!(WER_NO_HEAP_FLAGS_BITS & WER_NOHEAP, 0);
        assert_ne!(WER_NO_HEAP_FLAGS_BITS & WER_NO_UI, 0);
        assert_ne!(WER_NO_HEAP_FLAGS_BITS & WER_NO_HEAP_ON_QUEUE, 0);
    }

    fn fake_mdmp_header(flags: u64) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(32);
        bytes.extend_from_slice(b"MDMP");
        bytes.extend_from_slice(&0xA793_u32.to_le_bytes());
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&32_u32.to_le_bytes());
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes
    }

    fn temp_cleanup_dir(label: &str) -> std::path::PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "videorc-wer-cleanup-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn backend_dump_file_name_pattern_is_exact() {
        assert!(is_backend_dump_file_name("videorc-backend-1234.dmp"));
        assert!(is_backend_dump_file_name("videorc-backend-1234-wer.dmp"));
        assert!(!is_backend_dump_file_name("videorc-backend-.dmp"));
        assert!(!is_backend_dump_file_name("videorc-backend--wer.dmp"));
        assert!(!is_backend_dump_file_name("videorc-backend-abc.dmp"));
        assert!(!is_backend_dump_file_name(
            "videorc-backend-1234-wer-wer.dmp"
        ));
        assert!(!is_backend_dump_file_name("videorc-backend-1234.dmp.bak"));
        assert!(!is_backend_dump_file_name("backend-crashes.json"));
        assert!(!is_backend_dump_file_name("app-crashes.json"));
        assert!(!is_backend_dump_file_name("other-1234.dmp"));
    }

    #[test]
    fn legacy_dump_cleanup_removes_old_dumps_once() {
        const LEGACY_FLAGS: u64 = (CRASH_DUMP_TYPE_BITS as u64) | 0x40;
        let dir = temp_cleanup_dir("once");
        let old_in_process = dir.join(in_process_dump_file_name(1001));
        let old_wer = dir.join(helper_dump_file_name(1002));
        std::fs::write(&old_in_process, fake_mdmp_header(LEGACY_FLAGS)).unwrap();
        std::fs::write(&old_wer, fake_mdmp_header(LEGACY_FLAGS)).unwrap();

        assert_eq!(cleanup_legacy_dumps(&dir), 2);
        assert!(!old_in_process.exists());
        assert!(!old_wer.exists());
        assert!(dir.join(LEGACY_DUMP_CLEANUP_MARKER).is_file());

        // Second start: marker is already present, so cleanup does not run again.
        let later = dir.join(in_process_dump_file_name(1003));
        std::fs::write(&later, fake_mdmp_header(LEGACY_FLAGS)).unwrap();
        assert_eq!(cleanup_legacy_dumps(&dir), 0);
        assert!(later.is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_dump_stays() {
        const LEGACY_FLAGS: u64 = (CRASH_DUMP_TYPE_BITS as u64) | 0x40;
        let fixed_flags = CRASH_DUMP_TYPE_BITS as u64;
        let dir = temp_cleanup_dir("new-stays");
        let legacy = dir.join(in_process_dump_file_name(2000));
        let new_in_process = dir.join(in_process_dump_file_name(2001));
        let new_wer = dir.join(helper_dump_file_name(2002));
        std::fs::write(&legacy, fake_mdmp_header(LEGACY_FLAGS)).unwrap();
        std::fs::write(&new_in_process, fake_mdmp_header(fixed_flags)).unwrap();
        std::fs::write(&new_wer, fake_mdmp_header(fixed_flags)).unwrap();

        assert_eq!(cleanup_legacy_dumps(&dir), 1);
        assert!(!legacy.exists());
        assert!(new_in_process.is_file());
        assert!(new_wer.is_file());

        // A dump written after the first start also stays on later starts.
        let newer = dir.join(in_process_dump_file_name(2003));
        std::fs::write(&newer, fake_mdmp_header(fixed_flags)).unwrap();
        assert_eq!(cleanup_legacy_dumps(&dir), 0);
        assert!(newer.is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_foreign_file_stays() {
        const LEGACY_FLAGS: u64 = (CRASH_DUMP_TYPE_BITS as u64) | 0x40;
        let dir = temp_cleanup_dir("foreign-stays");
        let legacy = dir.join(in_process_dump_file_name(3000));
        let crash_json = dir.join("backend-crashes.json");
        let app_json = dir.join("app-crashes.json");
        let foreign_dmp = dir.join("other-app-3001.dmp");
        let wrong_pid = dir.join("videorc-backend-notapid.dmp");
        let text_report = dir.join("videorc-backend-3002.txt");
        let extra_suffix = dir.join("videorc-backend-3003.dmp.bak");
        let nested_dir = dir.join(in_process_dump_file_name(3004));
        let nested_dump = nested_dir.join(in_process_dump_file_name(3005));

        std::fs::write(&legacy, fake_mdmp_header(LEGACY_FLAGS)).unwrap();
        std::fs::write(&crash_json, r#"{"records":[]}"#).unwrap();
        std::fs::write(&app_json, r#"{"records":[]}"#).unwrap();
        std::fs::write(&foreign_dmp, fake_mdmp_header(LEGACY_FLAGS)).unwrap();
        std::fs::write(&wrong_pid, fake_mdmp_header(LEGACY_FLAGS)).unwrap();
        std::fs::write(&text_report, "crash summary").unwrap();
        std::fs::write(&extra_suffix, fake_mdmp_header(LEGACY_FLAGS)).unwrap();
        std::fs::create_dir_all(&nested_dir).unwrap();
        std::fs::write(&nested_dump, fake_mdmp_header(LEGACY_FLAGS)).unwrap();

        assert_eq!(cleanup_legacy_dumps(&dir), 1);
        assert!(!legacy.exists());
        assert!(crash_json.is_file());
        assert!(app_json.is_file());
        assert!(foreign_dmp.is_file());
        assert!(wrong_pid.is_file());
        assert!(text_report.is_file());
        assert!(extra_suffix.is_file());
        assert!(nested_dir.is_dir());
        assert!(nested_dump.is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncated_or_damaged_exact_name_dumps_are_removed() {
        let fixed_flags = CRASH_DUMP_TYPE_BITS as u64;
        let dir = temp_cleanup_dir("truncated");
        let empty = dir.join(in_process_dump_file_name(3101));
        let short = dir.join(in_process_dump_file_name(3102));
        let damaged = dir.join(helper_dump_file_name(3103));
        let clean_new = dir.join(in_process_dump_file_name(3104));

        std::fs::write(&empty, b"").unwrap();
        std::fs::write(&short, b"MDMPshort").unwrap();
        std::fs::write(&damaged, [0_u8; 64]).unwrap();
        std::fs::write(&clean_new, fake_mdmp_header(fixed_flags)).unwrap();

        assert_eq!(cleanup_legacy_dumps(&dir), 3);
        assert!(!empty.exists());
        assert!(!short.exists());
        assert!(!damaged.exists());
        assert!(clean_new.is_file());
        assert!(dir.join(LEGACY_DUMP_CLEANUP_MARKER).is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn locked_legacy_dump_retries_on_next_start_while_keeping_new_dumps() {
        const LEGACY_FLAGS: u64 = (CRASH_DUMP_TYPE_BITS as u64) | 0x40;
        let fixed_flags = CRASH_DUMP_TYPE_BITS as u64;
        let dir = temp_cleanup_dir("retry");
        let legacy = dir.join(in_process_dump_file_name(3201));
        let new_dump = dir.join(in_process_dump_file_name(3202));

        std::fs::write(&legacy, fake_mdmp_header(LEGACY_FLAGS)).unwrap();
        std::fs::write(&new_dump, fake_mdmp_header(fixed_flags)).unwrap();

        // First start: removing the legacy dump fails (e.g., locked by another
        // process). Cleanup leaves the marker unwritten so the next start retries.
        let removed_first = cleanup_legacy_dumps_with(&dir, |_| {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "simulated lock",
            ))
        });
        assert_eq!(removed_first, 0);
        assert!(legacy.is_file());
        assert!(new_dump.is_file());
        assert!(!dir.join(LEGACY_DUMP_CLEANUP_MARKER).exists());

        // Second start: the lock is gone, so the legacy dump is removed, the
        // marker is written, and the new dump stays intact.
        assert_eq!(cleanup_legacy_dumps(&dir), 1);
        assert!(!legacy.exists());
        assert!(new_dump.is_file());
        assert!(dir.join(LEGACY_DUMP_CLEANUP_MARKER).is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_ignores_missing_directory_without_error() {
        let missing = std::env::temp_dir().join(format!(
            "videorc-wer-cleanup-missing-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&missing);
        assert_eq!(cleanup_legacy_dumps(&missing), 0);
        assert!(!missing.exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_never_followed_or_removed() {
        use std::os::unix::fs::symlink;

        const LEGACY_FLAGS: u64 = (CRASH_DUMP_TYPE_BITS as u64) | 0x40;
        let root = temp_cleanup_dir("symlinks");
        let dump_dir = root.join("dumps");
        let outside_dir = root.join("outside");
        std::fs::create_dir_all(&dump_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let outside_dump = outside_dir.join("real.dmp");
        std::fs::write(&outside_dump, fake_mdmp_header(LEGACY_FLAGS)).unwrap();
        let file_link = dump_dir.join(in_process_dump_file_name(4001));
        symlink(&outside_dump, &file_link).unwrap();

        assert_eq!(cleanup_legacy_dumps(&dump_dir), 0);
        assert!(std::fs::symlink_metadata(&file_link).is_ok());
        assert!(outside_dump.is_file());

        // A symlinked dump directory is also never traversed.
        let dir_link = root.join("dir-link");
        let target_dir = root.join("target-dir");
        std::fs::create_dir_all(&target_dir).unwrap();
        let target_dump = target_dir.join(in_process_dump_file_name(4002));
        std::fs::write(&target_dump, fake_mdmp_header(LEGACY_FLAGS)).unwrap();
        symlink(&target_dir, &dir_link).unwrap();

        assert_eq!(cleanup_legacy_dumps(&dir_link), 0);
        assert!(target_dump.is_file());
        assert!(!target_dir.join(LEGACY_DUMP_CLEANUP_MARKER).exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn minidump_parser_reads_streams_and_detects_utf8_and_utf16_markers() {
        let mut dump = Vec::new();
        // Header (32 bytes): 4 streams, directory at offset 32.
        dump.extend_from_slice(b"MDMP");
        dump.extend_from_slice(&0xA793_u32.to_le_bytes());
        dump.extend_from_slice(&4_u32.to_le_bytes());
        dump.extend_from_slice(&32_u32.to_le_bytes());
        dump.extend_from_slice(&0_u32.to_le_bytes());
        dump.extend_from_slice(&0_u32.to_le_bytes());
        dump.extend_from_slice(&(CRASH_DUMP_TYPE_BITS as u64).to_le_bytes());

        // Reserve 4 * 12 = 48 bytes for the stream directory (32..80).
        dump.resize(80, 0);

        // Stream 0: ExceptionStream (6) with code 0xC0000005.
        let exc_rva = dump.len() as u32;
        dump.extend_from_slice(&1_u32.to_le_bytes()); // ThreadId
        dump.extend_from_slice(&0_u32.to_le_bytes()); // alignment
        dump.extend_from_slice(&0xC000_0005_u32.to_le_bytes()); // ExceptionCode
        let exc_size = dump.len() as u32 - exc_rva;

        // Payload bytes for stack and CodeView record.
        let stack_rva = dump.len() as u32;
        dump.extend_from_slice(&[0xAA; 16]);
        let cv_rva = dump.len() as u32;
        dump.extend_from_slice(b"RSDS0123456789abcdef");
        let cv_size = dump.len() as u32 - cv_rva;

        // Stream 1: ThreadListStream (3) with 1 thread referencing stack_rva.
        let thread_list_rva = dump.len() as u32;
        dump.extend_from_slice(&1_u32.to_le_bytes());
        let mut thread = [0_u8; 48];
        thread[32..36].copy_from_slice(&16_u32.to_le_bytes());
        thread[36..40].copy_from_slice(&stack_rva.to_le_bytes());
        dump.extend_from_slice(&thread);
        let thread_list_size = dump.len() as u32 - thread_list_rva;

        // Stream 2: ModuleListStream (4) with 1 module referencing cv_rva.
        let module_list_rva = dump.len() as u32;
        dump.extend_from_slice(&1_u32.to_le_bytes());
        let mut module = [0_u8; 108];
        module[76..80].copy_from_slice(&cv_size.to_le_bytes());
        module[80..84].copy_from_slice(&cv_rva.to_le_bytes());
        dump.extend_from_slice(&module);
        let module_list_size = dump.len() as u32 - module_list_rva;

        // Stream 3: ThreadInfoListStream (17).
        let thread_info_rva = dump.len() as u32;
        dump.extend_from_slice(&[0_u8; 12]);
        let thread_info_size = dump.len() as u32 - thread_info_rva;

        let entries = [
            (6_u32, exc_size, exc_rva),
            (3_u32, thread_list_size, thread_list_rva),
            (4_u32, module_list_size, module_list_rva),
            (17_u32, thread_info_size, thread_info_rva),
        ];
        for (i, (kind, size, rva)) in entries.into_iter().enumerate() {
            let at = 32 + i * 12;
            dump[at..at + 4].copy_from_slice(&kind.to_le_bytes());
            dump[at + 4..at + 8].copy_from_slice(&size.to_le_bytes());
            dump[at + 8..at + 12].copy_from_slice(&rva.to_le_bytes());
        }

        let summary = minidump::parse_summary(&dump).expect("valid summary");
        assert_eq!(summary.flags, CRASH_DUMP_TYPE_BITS as u64);
        assert_eq!(summary.exception_code, Some(0xC000_0005));
        assert_eq!(summary.threads_with_stack, 1);
        assert_eq!(summary.modules_count, 1);
        assert_eq!(summary.modules_with_cv_record, 1);
        assert!(summary.has_thread_info);
        assert!(!summary.has_unloaded_modules);

        let marker_a = minidump::build_test_marker(1);
        let marker_b = minidump::build_test_marker(2);
        assert_ne!(marker_a, marker_b);
        assert_eq!(
            minidump::build_test_marker_utf16(2),
            marker_b.encode_utf16().collect::<Vec<u16>>()
        );
        assert!(!minidump::contains_marker(&dump, &marker_a));
        assert!(!minidump::contains_marker(&dump, &marker_b));

        let mut with_utf8 = dump.clone();
        with_utf8.extend_from_slice(marker_a.as_bytes());
        assert!(minidump::contains_marker(&with_utf8, &marker_a));

        let mut with_utf16le = dump.clone();
        with_utf16le.extend(marker_b.encode_utf16().flat_map(u16::to_le_bytes));
        assert!(minidump::contains_marker(&with_utf16le, &marker_b));
    }

    #[test]
    fn a_registration_round_trips_its_dump_directory() {
        let directory = wide(r"C:\Users\Ana Lee\AppData\Roaming\Videorc\backend-dumps");
        let registration = WerRegistration::new(&directory).unwrap();
        assert_eq!(registration.dump_directory(), Some(directory.as_slice()));
    }

    #[test]
    fn a_registration_refuses_what_wer_could_not_read_back() {
        assert!(WerRegistration::new(&[]).is_none());
        assert!(WerRegistration::new(&wide("a\0b")).is_none());
        assert!(WerRegistration::new(&vec![u16::from(b'a'); DUMP_DIRECTORY_CAPACITY]).is_none());
        assert!(
            WerRegistration::new(&vec![u16::from(b'a'); DUMP_DIRECTORY_CAPACITY - 1]).is_some(),
            "the longest directory still leaves room for its NUL"
        );
    }

    #[test]
    fn foreign_or_unterminated_memory_is_not_a_registration() {
        let mut registration = WerRegistration::new(&wide(r"C:\dumps")).unwrap();
        registration.magic = 0;
        assert_eq!(registration.dump_directory(), None);
        let mut registration = WerRegistration::new(&wide(r"C:\dumps")).unwrap();
        registration.version += 1;
        assert_eq!(registration.dump_directory(), None);
        let mut registration = WerRegistration::new(&wide(r"C:\dumps")).unwrap();
        registration.dump_directory = [u16::from(b'a'); DUMP_DIRECTORY_CAPACITY];
        assert_eq!(registration.dump_directory(), None, "no NUL");
    }

    #[test]
    fn the_helper_dump_never_overwrites_the_in_process_dump() {
        assert_eq!(in_process_dump_file_name(42), "videorc-backend-42.dmp");
        assert_eq!(helper_dump_file_name(42), "videorc-backend-42-wer.dmp");
    }
}
