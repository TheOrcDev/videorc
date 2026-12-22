//! GPUI app crash evidence that survives unexpected panics and app relaunches
//! (plan 260 S4.M2): `userData/app-crashes.json`, the last 5 records, most
//! recent first. Written atomically (temp file + rename) by a process-wide
//! panic hook installed at startup.
//!
//! On the next launch, [`take_unnotified_app_crash`] returns the newest crash
//! that has not yet been shown and marks existing records notified so clean
//! subsequent launches do not repeat the same notice.

use std::any::Any;
use std::ffi::c_void;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::crash_log::truncate_stderr_line;
use crate::log::strip_ansi;

/// Records kept on disk. Matches `backend-crashes.json`.
pub const APP_CRASH_LOG_LIMIT: usize = 5;
/// Maximum characters kept for the panic message.
pub const APP_CRASH_MESSAGE_CHARS: usize = 800;
/// Maximum characters kept for the panic source location.
pub const APP_CRASH_LOCATION_CHARS: usize = 300;
/// Maximum characters kept for the thread name.
pub const APP_CRASH_THREAD_CHARS: usize = 120;
/// Maximum backtrace lines kept per crash record.
pub const APP_CRASH_BACKTRACE_LINES: usize = 60;
/// Maximum characters kept per backtrace line.
pub const APP_CRASH_BACKTRACE_LINE_CHARS: usize = 400;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static IN_PANIC_HOOK: AtomicBool = AtomicBool::new(false);
/// Set when a panic hits the app's main thread (GPUI's UI thread): the app is
/// going down (it aborts at an `extern "C"` boundary or unwinds out of
/// `main`). Plan 260 S4.M1 leaves a dropped backend generation to its own
/// watch then; a panic in a tokio task or another thread never sets it.
static APP_CRASHING: AtomicBool = AtomicBool::new(false);

/// Whether the app is going down from a fatal panic ([`APP_CRASHING`]).
pub fn app_crashing() -> bool {
    APP_CRASHING.load(Ordering::SeqCst)
}

/// Whether a panic on the thread named `thread_name` takes the app down:
/// only the main (UI) thread's. A tokio worker's task panic is caught by the
/// runtime and the app lives on. Pure.
pub fn panic_is_fatal(thread_name: Option<&str>) -> bool {
    thread_name == Some("main")
}

/// One GPUI app panic record in `userData/app-crashes.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppCrashRecord {
    /// ISO 8601 UTC timestamp.
    pub at: String,
    pub app_version: String,
    pub pid: u32,
    pub thread: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// Executable identifier for matching external symbols (ELF GNU Build ID
    /// on Linux, Mach-O `LC_UUID` on macOS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backtrace: Vec<String>,
    /// True once a subsequent launch has surfaced the bell notice for this crash.
    #[serde(default)]
    pub notified: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppCrashLogFile {
    schema_version: u32,
    records: Vec<AppCrashRecord>,
}

/// Extracts a bounded, ANSI-free panic message from a panic payload.
pub fn panic_message(payload: &(dyn Any + Send)) -> String {
    let raw = if let Some(text) = payload.downcast_ref::<&str>() {
        *text
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.as_str()
    } else {
        "unknown panic payload"
    };
    let clean = strip_ansi(raw.trim());
    if clean.is_empty() {
        "panic without message".to_string()
    } else {
        truncate_stderr_line(&clean, APP_CRASH_MESSAGE_CHARS)
    }
}

/// Builds a bounded, sanitized crash record ready to persist.
pub fn build_app_crash_record(
    app_version: &str,
    thread: &str,
    message: &str,
    location: Option<&str>,
    backtrace: Option<&str>,
) -> AppCrashRecord {
    let thread_clean = strip_ansi(thread.trim());
    let thread = if thread_clean.is_empty() {
        "unnamed".to_string()
    } else {
        truncate_stderr_line(&thread_clean, APP_CRASH_THREAD_CHARS)
    };
    let message_clean = strip_ansi(message.trim());
    let message = if message_clean.is_empty() {
        "panic without message".to_string()
    } else {
        truncate_stderr_line(&message_clean, APP_CRASH_MESSAGE_CHARS)
    };
    let location = location
        .map(|loc| strip_ansi(loc.trim()))
        .filter(|loc| !loc.is_empty())
        .map(|loc| truncate_stderr_line(&loc, APP_CRASH_LOCATION_CHARS));
    let backtrace = backtrace
        .map(|bt| {
            bt.lines()
                .map(|line| strip_ansi(line.trim_end()))
                .filter(|line| !line.trim().is_empty())
                .take(APP_CRASH_BACKTRACE_LINES)
                .map(|line| truncate_stderr_line(&line, APP_CRASH_BACKTRACE_LINE_CHARS))
                .collect()
        })
        .unwrap_or_default();

    AppCrashRecord {
        at: crate::log::iso8601_utc_now(),
        app_version: truncate_stderr_line(&strip_ansi(app_version.trim()), 64),
        pid: std::process::id(),
        thread,
        message,
        location,
        build_id: None,
        backtrace,
        notified: false,
    }
}

/// Missing or corrupt evidence never blocks startup: returns an empty list.
pub fn read_app_crash_log(path: &Path) -> Vec<AppCrashRecord> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let records = match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(serde_json::Value::Array(items)) => items,
        Ok(serde_json::Value::Object(object)) => match object.get("records") {
            Some(serde_json::Value::Array(items)) => items.clone(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    records
        .into_iter()
        .filter_map(|value| serde_json::from_value::<AppCrashRecord>(value).ok())
        .filter(|record| !record.at.is_empty())
        .take(APP_CRASH_LOG_LIMIT)
        .collect()
}

fn write_app_crash_log(path: &Path, records: &[AppCrashRecord]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("could not create {}", parent.display()))?;
    }
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(&AppCrashLogFile {
        schema_version: 1,
        records: records.to_vec(),
    })?;
    std::fs::write(&temp, format!("{text}\n"))
        .with_context(|| format!("could not write {}", temp.display()))?;
    let renamed = match std::fs::rename(&temp, path) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(_) if path.exists() => {
            let _ = std::fs::remove_file(path);
            std::fs::rename(&temp, path)
        }
        Err(error) => Err(error),
    };
    if let Err(error) = renamed {
        let _ = std::fs::remove_file(&temp);
        return Err(error)
            .with_context(|| format!("could not move {} to {}", temp.display(), path.display()));
    }
    Ok(())
}

/// Prepends `record` to `path`, keeps the newest [`APP_CRASH_LOG_LIMIT`]
/// records, and writes atomically.
pub fn append_app_crash_record(path: &Path, record: AppCrashRecord) -> Result<Vec<AppCrashRecord>> {
    let existing = read_app_crash_log(path);
    let mut next = Vec::with_capacity(APP_CRASH_LOG_LIMIT);
    next.push(record);
    next.extend(existing.into_iter().take(APP_CRASH_LOG_LIMIT - 1));
    write_app_crash_log(path, &next)?;
    Ok(next)
}

/// Returns the newest unnotified crash record for the next launch's bell
/// notice, marking all currently stored records notified on disk so later
/// clean launches do not repeat the same notice.
pub fn take_unnotified_app_crash(path: &Path) -> Option<AppCrashRecord> {
    let mut records = read_app_crash_log(path);
    let latest = records.iter().find(|record| !record.notified)?.clone();
    for record in &mut records {
        record.notified = true;
    }
    let _ = write_app_crash_log(path, &records);
    Some(latest)
}

/// Adjusts a backtrace frame's return address (`frame.ip()`) back by one byte
/// so it points inside the `call` instruction that produced the frame rather
/// than the instruction after it. For diverging calls such as `panic!`, the
/// instruction after the call can belong to an unrelated basic block or
/// function and lose its file/line mapping in `addr2line` and `atos`.
#[inline]
fn call_site_ip(return_ip: *mut c_void) -> *mut c_void {
    (return_ip as usize).saturating_sub(1) as *mut c_void
}

/// Returns `(module_basename, offset_from_load_base)` for a call-site `ip`
/// (`frame.ip() - 1`).
///
/// On Unix, the offset is relative to `dladdr`'s `dli_fbase` (the module's
/// runtime load address): feed it directly to `addr2line -f -C -i -e
/// <name>.debug 0x<offset>` on Linux or `atos -o <name>.dSYM/.../<name>
/// -offset 0x<offset>` on macOS.
#[cfg(unix)]
fn module_offset_for_ip(ip: *mut c_void) -> Option<(String, usize)> {
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    // SAFETY: `dladdr` queries the dynamic loader for the object containing
    // `ip` without dereferencing `ip`.
    if unsafe { libc::dladdr(ip, &mut info) } == 0 || info.dli_fbase.is_null() {
        return None;
    }
    let offset = (ip as usize).checked_sub(info.dli_fbase as usize)?;
    let module = if info.dli_fname.is_null() {
        "<unknown>".to_string()
    } else {
        // SAFETY: `dladdr` returned non-null `dli_fname` pointing to a NUL-
        // terminated static path owned by the dynamic loader.
        let raw = unsafe { std::ffi::CStr::from_ptr(info.dli_fname) }.to_string_lossy();
        // Keep only the basename so user install paths never leak into logs.
        Path::new(raw.as_ref())
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| raw.into_owned())
    };
    Some((module, offset))
}

#[cfg(windows)]
fn module_offset_for_ip(ip: *mut c_void) -> Option<(String, usize)> {
    use windows_sys::Win32::Foundation::HMODULE;
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleFileNameW, GetModuleHandleExW,
    };

    let mut module: HMODULE = std::ptr::null_mut();
    // SAFETY: `FROM_ADDRESS | UNCHANGED_REFCOUNT` resolves the module owning
    // `ip` without dereferencing `ip` or altering its reference count.
    let ok = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            ip as *const u16,
            &mut module,
        )
    };
    if ok == 0 || module.is_null() {
        return None;
    }
    let offset = (ip as usize).checked_sub(module as usize)?;
    let mut buf = [0u16; 1024];
    // SAFETY: `module` is a valid loaded module handle and `buf` has length
    // `buf.len()`.
    let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let module_name = if len > 0 && len < buf.len() {
        let raw = String::from_utf16_lossy(&buf[..len]);
        Path::new(&raw)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or(raw)
    } else {
        "<unknown>".to_string()
    };
    Some((module_name, offset))
}

#[cfg(not(any(unix, windows)))]
fn module_offset_for_ip(_ip: *mut c_void) -> Option<(String, usize)> {
    None
}

fn format_module_offset(ip: *mut c_void) -> String {
    match module_offset_for_ip(ip) {
        Some((module, offset)) => format!("{module}+0x{offset:x}"),
        None => format!("0x{:x}", ip as usize),
    }
}

fn format_backtrace_line(
    frame_index: usize,
    symbol_name: Option<&str>,
    file: Option<&Path>,
    line: Option<u32>,
    location_tag: &str,
) -> String {
    let name = symbol_name.unwrap_or("<unknown>");
    let mut out = format!("{frame_index}: {name}");
    if let Some(file) = file {
        if let Some(line) = line {
            out.push_str(&format!(" at {}:{line}", file.display()));
        } else {
            out.push_str(&format!(" at {}", file.display()));
        }
    }
    out.push_str(&format!(" [{location_tag}]"));
    out
}

/// Captures a bounded backtrace whose every line carries a module-relative
/// call-site offset (`[Videorc+0x...]`, computed from `frame.ip() - 1` minus
/// the module load base), so stripped release binaries remain
/// offline-symbolicatable with their external `.debug` / `.dSYM` / `.pdb`.
pub fn capture_backtrace_text() -> Option<String> {
    let bt = backtrace::Backtrace::new();
    let mut lines = Vec::new();
    for (frame_index, frame) in bt.frames().iter().enumerate() {
        if lines.len() >= APP_CRASH_BACKTRACE_LINES {
            break;
        }
        let location_tag = format_module_offset(call_site_ip(frame.ip()));
        let symbols = frame.symbols();
        if symbols.is_empty() {
            lines.push(format_backtrace_line(
                frame_index,
                None,
                None,
                None,
                &location_tag,
            ));
            continue;
        }
        for symbol in symbols {
            if lines.len() >= APP_CRASH_BACKTRACE_LINES {
                break;
            }
            let name = symbol.name().map(|name| name.to_string());
            lines.push(format_backtrace_line(
                frame_index,
                name.as_deref(),
                symbol.filename(),
                symbol.lineno(),
                &location_tag,
            ));
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Parses an ELF `PT_NOTE` payload for `NT_GNU_BUILD_ID` (`name = "GNU\0"`,
/// `type = 3`), returning lowercase hex matching `readelf -n`.
#[cfg(any(target_os = "linux", test))]
fn parse_elf_gnu_build_id(notes: &[u8]) -> Option<String> {
    const NT_GNU_BUILD_ID: u32 = 3;
    let align4 = |n: usize| (n + 3) & !3;
    let mut pos = 0usize;
    while pos.checked_add(12).is_some_and(|end| end <= notes.len()) {
        let namesz = u32::from_ne_bytes(notes[pos..pos + 4].try_into().ok()?) as usize;
        let descsz = u32::from_ne_bytes(notes[pos + 4..pos + 8].try_into().ok()?) as usize;
        let ntype = u32::from_ne_bytes(notes[pos + 8..pos + 12].try_into().ok()?);
        let name_start = pos + 12;
        let name_end = name_start.checked_add(namesz)?;
        let desc_start = name_start.checked_add(align4(namesz))?;
        let desc_end = desc_start.checked_add(descsz)?;
        let next = desc_start.checked_add(align4(descsz))?;
        if desc_end > notes.len() {
            break;
        }
        if ntype == NT_GNU_BUILD_ID && &notes[name_start..name_end] == b"GNU\0" && descsz > 0 {
            let mut hex = String::with_capacity(descsz * 2);
            for byte in &notes[desc_start..desc_end] {
                hex.push_str(&format!("{byte:02x}"));
            }
            return Some(hex);
        }
        if next <= pos {
            break;
        }
        pos = next;
    }
    None
}

/// Parses a 64-bit Mach-O header plus load commands for `LC_UUID` (`0x1b`),
/// returning uppercase `XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX` matching
/// `dwarfdump --uuid`.
#[cfg(any(target_os = "macos", test))]
fn parse_macho_uuid(bytes: &[u8]) -> Option<String> {
    const MH_MAGIC_64: u32 = 0xfeed_facf;
    const LC_UUID: u32 = 0x1b;
    const HEADER_SIZE: usize = 32;
    if bytes.len() < HEADER_SIZE {
        return None;
    }
    let magic = u32::from_ne_bytes(bytes[0..4].try_into().ok()?);
    if magic != MH_MAGIC_64 {
        return None;
    }
    let ncmds = u32::from_ne_bytes(bytes[16..20].try_into().ok()?) as usize;
    let sizeofcmds = u32::from_ne_bytes(bytes[20..24].try_into().ok()?) as usize;
    let end = HEADER_SIZE.checked_add(sizeofcmds)?.min(bytes.len());
    let mut pos = HEADER_SIZE;
    for _ in 0..ncmds {
        if pos.checked_add(8).is_none_or(|h| h > end) {
            break;
        }
        let cmd = u32::from_ne_bytes(bytes[pos..pos + 4].try_into().ok()?);
        let cmdsize = u32::from_ne_bytes(bytes[pos + 4..pos + 8].try_into().ok()?) as usize;
        if cmdsize < 8 || pos.checked_add(cmdsize).is_none_or(|next| next > end) {
            break;
        }
        if cmd == LC_UUID && cmdsize >= 24 {
            let u = &bytes[pos + 8..pos + 24];
            return Some(format!(
                "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
                u[0],
                u[1],
                u[2],
                u[3],
                u[4],
                u[5],
                u[6],
                u[7],
                u[8],
                u[9],
                u[10],
                u[11],
                u[12],
                u[13],
                u[14],
                u[15]
            ));
        }
        pos += cmdsize;
    }
    None
}

#[cfg(target_os = "linux")]
pub fn current_executable_build_id() -> Option<String> {
    unsafe extern "C" fn visit(
        info: *mut libc::dl_phdr_info,
        _size: libc::size_t,
        data: *mut c_void,
    ) -> libc::c_int {
        let Some(info) = (unsafe { info.as_ref() }) else {
            return 0;
        };
        // The main executable is always reported with an empty `dlpi_name`.
        let is_main = info.dlpi_name.is_null()
            || unsafe { std::ffi::CStr::from_ptr(info.dlpi_name) }
                .to_bytes()
                .is_empty();
        if !is_main || info.dlpi_phdr.is_null() {
            return 0;
        }
        let phdrs = unsafe { std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum as usize) };
        for phdr in phdrs {
            if phdr.p_type != libc::PT_NOTE || phdr.p_memsz == 0 || phdr.p_memsz > 64 * 1024 {
                continue;
            }
            let ptr = (info.dlpi_addr as usize).wrapping_add(phdr.p_vaddr as usize) as *const u8;
            let bytes = unsafe { std::slice::from_raw_parts(ptr, phdr.p_memsz as usize) };
            if let Some(id) = parse_elf_gnu_build_id(bytes) {
                let slot = unsafe { &mut *(data as *mut Option<String>) };
                *slot = Some(id);
                return 1;
            }
        }
        1
    }

    let mut found: Option<String> = None;
    // SAFETY: `dl_iterate_phdr` invokes `visit` synchronously with our `found`
    // pointer and read-only program header pointers for the live executable.
    unsafe {
        libc::dl_iterate_phdr(Some(visit), (&raw mut found).cast::<c_void>());
    }
    found
}

#[cfg(target_os = "macos")]
pub fn current_executable_build_id() -> Option<String> {
    const HEADER_SIZE: usize = 32;
    const MAX_CMDS_SIZE: usize = 1024 * 1024;
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    let ip = current_executable_build_id as *const c_void;
    // SAFETY: `dladdr` resolves the Mach-O header (`dli_fbase`) of the image
    // containing this function without dereferencing `ip`.
    if unsafe { libc::dladdr(ip, &mut info) } == 0 || info.dli_fbase.is_null() {
        return None;
    }
    let base = info.dli_fbase as *const u8;
    // SAFETY: `dli_fbase` points to the mapped `mach_header_64` of this image.
    let header = unsafe { std::slice::from_raw_parts(base, HEADER_SIZE) };
    let sizeofcmds = u32::from_ne_bytes(header[20..24].try_into().ok()?) as usize;
    if sizeofcmds > MAX_CMDS_SIZE {
        return None;
    }
    let total = HEADER_SIZE.checked_add(sizeofcmds)?;
    // SAFETY: The Mach-O load commands sit contiguously after the header in
    // the mapped `__TEXT` segment.
    let bytes = unsafe { std::slice::from_raw_parts(base, total) };
    parse_macho_uuid(bytes)
}

// Windows panic records omit `build_id` (matched offline by `appVersion` +
// release commit in `symbols-manifest.json`; native WER minidumps embed the
// PE CodeView PDB GUID and age directly).
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn current_executable_build_id() -> Option<String> {
    None
}

/// Captures panic details from `info` and writes them into `path`.
pub fn record_panic_info(
    path: &Path,
    app_version: &str,
    info: &PanicHookInfo<'_>,
) -> Result<AppCrashRecord> {
    let thread = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_string();
    let message = panic_message(info.payload());
    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()));
    let bt_text = capture_backtrace_text();
    let mut record = build_app_crash_record(
        app_version,
        &thread,
        &message,
        location.as_deref(),
        bt_text.as_deref(),
    );
    record.build_id = current_executable_build_id();
    append_app_crash_record(path, record.clone())?;
    Ok(record)
}

struct PanicHookGuard;
impl Drop for PanicHookGuard {
    fn drop(&mut self) {
        IN_PANIC_HOOK.store(false, Ordering::SeqCst);
    }
}

/// Installs a process-wide panic hook that records panics to `path` and then
/// delegates to the previously registered panic hook.
pub fn install_panic_hook(path: PathBuf, app_version: String) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if panic_is_fatal(std::thread::current().name()) {
            APP_CRASHING.store(true, Ordering::SeqCst);
        }
        if IN_PANIC_HOOK
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let _guard = PanicHookGuard;
            match record_panic_info(&path, &app_version, info) {
                Ok(record) => {
                    eprintln!(
                        "[videorc-app] crash recorded to {}: {}",
                        path.display(),
                        describe_app_crash_record(&record)
                    );
                }
                Err(error) => {
                    eprintln!(
                        "[videorc-app] failed to record crash to {}: {error}",
                        path.display()
                    );
                }
            }
        }
        previous(info);
    }));
}

/// One-line human summary for `backend.log` and stderr.
pub fn describe_app_crash_record(record: &AppCrashRecord) -> String {
    match &record.location {
        Some(location) => format!(
            "v{} pid {} thread \"{}\" at {location}: {}",
            record.app_version, record.pid, record.thread, record.message
        ),
        None => format!(
            "v{} pid {} thread \"{}\": {}",
            record.app_version, record.pid, record.thread, record.message
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(at: &str, message: &str) -> AppCrashRecord {
        AppCrashRecord {
            at: at.to_string(),
            app_version: "0.38.0".to_string(),
            pid: 4242,
            thread: "main".to_string(),
            message: message.to_string(),
            location: Some("apps/videorc/src/main.rs:10:5".to_string()),
            build_id: None,
            backtrace: vec!["0: videorc::main".to_string()],
            notified: false,
        }
    }

    #[test]
    fn append_keeps_five_newest_first_and_leaves_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("app-crashes.json");
        let mut records = Vec::new();
        for index in 0..7 {
            records = append_app_crash_record(
                &path,
                sample(
                    &format!("2026-11-28T20:00:0{index}Z"),
                    &format!("boom {index}"),
                ),
            )
            .unwrap();
        }
        assert_eq!(records.len(), APP_CRASH_LOG_LIMIT);
        assert_eq!(records[0].message, "boom 6");
        assert_eq!(records[4].message, "boom 2");
        let read = read_app_crash_log(&path);
        assert_eq!(read, records);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"schemaVersion\": 1"));
        assert!(
            std::fs::read_dir(path.parent().unwrap())
                .unwrap()
                .all(|entry| !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp"))
        );
    }

    #[test]
    fn read_ignores_missing_and_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app-crashes.json");
        assert!(read_app_crash_log(&path).is_empty());
        std::fs::write(&path, "not valid json").unwrap();
        assert!(read_app_crash_log(&path).is_empty());
        std::fs::write(&path, r#"{"schemaVersion":1,"records":[{"at":""}]}"#).unwrap();
        assert!(read_app_crash_log(&path).is_empty());
    }

    #[test]
    fn take_unnotified_returns_newest_once_and_keeps_evidence_for_support_bundles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app-crashes.json");
        assert_eq!(take_unnotified_app_crash(&path), None);

        append_app_crash_record(&path, sample("2026-11-28T20:00:01Z", "first crash")).unwrap();
        append_app_crash_record(&path, sample("2026-11-28T20:00:02Z", "second crash")).unwrap();

        let next = take_unnotified_app_crash(&path).expect("newest unnotified crash");
        assert_eq!(next.message, "second crash");
        assert!(!next.notified);

        // A clean next launch does not repeat the same notice, while the crash
        // history stays readable for Health support bundles.
        assert_eq!(take_unnotified_app_crash(&path), None);
        let kept = read_app_crash_log(&path);
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().all(|record| record.notified));

        // A fresh crash later triggers the notice again on the next launch.
        append_app_crash_record(&path, sample("2026-11-28T20:05:00Z", "third crash")).unwrap();
        let again = take_unnotified_app_crash(&path).expect("new crash notifies again");
        assert_eq!(again.message, "third crash");
        assert_eq!(take_unnotified_app_crash(&path), None);
    }

    #[test]
    fn build_record_strips_ansi_and_bounds_message_location_and_backtrace() {
        let huge_message = format!(
            "\x1b[31m{}\x1b[0m",
            "a".repeat(APP_CRASH_MESSAGE_CHARS + 50)
        );
        let huge_location = "x".repeat(APP_CRASH_LOCATION_CHARS + 40);
        let huge_bt = (0..100)
            .map(|i| format!("\x1b[33mframe {i} {}\x1b[0m", "y".repeat(500)))
            .collect::<Vec<_>>()
            .join("\n");
        let record = build_app_crash_record(
            "0.38.0",
            "   ",
            &huge_message,
            Some(&huge_location),
            Some(&huge_bt),
        );
        assert_eq!(record.thread, "unnamed");
        assert!(!record.message.contains('\x1b'));
        assert_eq!(record.message.chars().count(), APP_CRASH_MESSAGE_CHARS);
        assert_eq!(
            record.location.as_deref().unwrap().chars().count(),
            APP_CRASH_LOCATION_CHARS
        );
        assert_eq!(record.backtrace.len(), APP_CRASH_BACKTRACE_LINES);
        assert!(record.backtrace.iter().all(|line| !line.contains('\x1b')));
        assert!(
            record
                .backtrace
                .iter()
                .all(|line| line.chars().count() <= APP_CRASH_BACKTRACE_LINE_CHARS)
        );
        assert!(!record.notified);
    }

    #[test]
    fn panic_message_extracts_str_string_and_unknown_payloads() {
        let s: Box<dyn Any + Send> = Box::new("bad borrow");
        assert_eq!(panic_message(&*s), "bad borrow");
        let owned: Box<dyn Any + Send> = Box::new("\x1b[31moops\x1b[0m".to_string());
        assert_eq!(panic_message(&*owned), "oops");
        let num: Box<dyn Any + Send> = Box::new(123usize);
        assert_eq!(panic_message(&*num), "unknown panic payload");
    }

    #[test]
    fn call_site_ip_subtracts_one_without_underflow() {
        assert_eq!(call_site_ip(std::ptr::null_mut()) as usize, 0);
        assert_eq!(call_site_ip(0x1000 as *mut c_void) as usize, 0x0fff);
    }

    #[test]
    fn format_backtrace_line_keeps_module_offsets_when_stripped() {
        assert_eq!(
            format_backtrace_line(0, None, None, None, "Videorc+0x1a2b"),
            "0: <unknown> [Videorc+0x1a2b]"
        );
        assert_eq!(
            format_backtrace_line(
                2,
                Some("videorc::main"),
                Some(Path::new("apps/videorc/src/main.rs")),
                Some(42),
                "Videorc+0x3c4d"
            ),
            "2: videorc::main at apps/videorc/src/main.rs:42 [Videorc+0x3c4d]"
        );
    }

    #[test]
    fn capture_backtrace_text_includes_module_relative_offsets() {
        let text = capture_backtrace_text().expect("backtrace captured");
        let lines: Vec<&str> = text.lines().collect();
        assert!(!lines.is_empty());
        assert!(lines.len() <= APP_CRASH_BACKTRACE_LINES);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("+0x") && line.ends_with(']')),
            "expected at least one module+0xoffset frame for offline symbolication, got:\n{text}"
        );
    }

    #[test]
    fn parse_elf_gnu_build_id_extracts_hex_id() {
        let mut note = Vec::new();
        // First a non-build-id note to ensure iteration advances cleanly.
        note.extend_from_slice(&4u32.to_ne_bytes()); // namesz ("GNU\0")
        note.extend_from_slice(&4u32.to_ne_bytes()); // descsz
        note.extend_from_slice(&1u32.to_ne_bytes()); // NT_GNU_ABI_TAG
        note.extend_from_slice(b"GNU\0");
        note.extend_from_slice(&[0, 0, 0, 0]);
        // Then NT_GNU_BUILD_ID (type 3) with 4 bytes: de ad be ef.
        note.extend_from_slice(&4u32.to_ne_bytes());
        note.extend_from_slice(&4u32.to_ne_bytes());
        note.extend_from_slice(&3u32.to_ne_bytes());
        note.extend_from_slice(b"GNU\0");
        note.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]);

        assert_eq!(parse_elf_gnu_build_id(&note).as_deref(), Some("deadbeef"));
        assert_eq!(parse_elf_gnu_build_id(&note[..20]), None);
    }

    #[test]
    fn parse_macho_uuid_extracts_standard_uuid() {
        let mut buf = Vec::new();
        // mach_header_64 (32 bytes): magic, cputype, cpusubtype, filetype, ncmds=2, sizeofcmds=32
        buf.extend_from_slice(&0xfeed_facfu32.to_ne_bytes());
        buf.extend_from_slice(&0u32.to_ne_bytes());
        buf.extend_from_slice(&0u32.to_ne_bytes());
        buf.extend_from_slice(&2u32.to_ne_bytes());
        buf.extend_from_slice(&2u32.to_ne_bytes()); // ncmds
        buf.extend_from_slice(&32u32.to_ne_bytes()); // sizeofcmds
        buf.extend_from_slice(&0u32.to_ne_bytes());
        buf.extend_from_slice(&0u32.to_ne_bytes());
        // Dummy 8-byte command (cmd=0x1, cmdsize=8)
        buf.extend_from_slice(&1u32.to_ne_bytes());
        buf.extend_from_slice(&8u32.to_ne_bytes());
        // LC_UUID (cmd=0x1b, cmdsize=24)
        buf.extend_from_slice(&0x1bu32.to_ne_bytes());
        buf.extend_from_slice(&24u32.to_ne_bytes());
        buf.extend_from_slice(&[
            0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54,
            0x32, 0x10,
        ]);

        assert_eq!(
            parse_macho_uuid(&buf).as_deref(),
            Some("01234567-89AB-CDEF-FEDC-BA9876543210")
        );
        assert_eq!(parse_macho_uuid(&buf[..16]), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn current_executable_build_id_is_present_on_linux() {
        let id = current_executable_build_id().expect("Linux ELF has GNU Build ID");
        assert!(id.len() >= 16);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
