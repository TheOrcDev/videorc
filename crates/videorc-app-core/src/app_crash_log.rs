//! GPUI app crash evidence that survives unexpected panics and app relaunches
//! (plan 260 S4.M2): `userData/app-crashes.json`, the last 5 records, most
//! recent first. Written atomically (temp file + rename) by a process-wide
//! panic hook installed at startup.
//!
//! On the next launch, [`take_unnotified_app_crash`] returns the newest crash
//! that has not yet been shown and marks existing records notified so clean
//! subsequent launches do not repeat the same notice.

use std::any::Any;
use std::backtrace::{Backtrace, BacktraceStatus};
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
    let bt = Backtrace::force_capture();
    let bt_text = (bt.status() == BacktraceStatus::Captured).then(|| bt.to_string());
    let record = build_app_crash_record(
        app_version,
        &thread,
        &message,
        location.as_deref(),
        bt_text.as_deref(),
    );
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
}
