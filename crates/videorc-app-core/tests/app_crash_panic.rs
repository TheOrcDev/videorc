//! End-to-end forced-panic proof for S4.M2: a child process installs the real
//! panic hook, panics, exits non-zero, and leaves `app-crashes.json`. The
//! simulated next launch consumes the crash into the notification store and
//! verifies it lands behind the bell only (never a toast at launch), while a
//! clean third launch does not repeat it.

use std::path::PathBuf;
use std::process::Command;

use videorc_app_core::app_crash_log::{
    install_panic_hook, read_app_crash_log, take_unnotified_app_crash,
};
use videorc_app_core::notices::sources::app::{
    APP_CRASH_KEY, APP_CRASH_TITLE, AppPress, app_crashed_previously, app_press,
};
use videorc_app_core::notices::{Effect, LAUNCH_QUIET_MS, Store, Tone};

const CHILD_PATH_ENV: &str = "VIDEORC_TEST_APP_CRASH_LOG_PATH";
const PANIC_SENTINEL: &str = "forced C7 panic verification";

#[test]
fn forced_panic_writes_crash_log_and_next_launch_notifies_bell_only() {
    if let Ok(path) = std::env::var(CHILD_PATH_ENV) {
        install_panic_hook(PathBuf::from(path), "0.38.0-test".to_string());
        panic!("{PANIC_SENTINEL}");
    }

    let dir = tempfile::tempdir().expect("temp dir");
    let crash_path = dir.path().join("app-crashes.json");
    let exe = std::env::current_exe().expect("test binary path");

    let output = Command::new(exe)
        .arg("--exact")
        .arg("forced_panic_writes_crash_log_and_next_launch_notifies_bell_only")
        .arg("--nocapture")
        .env(CHILD_PATH_ENV, &crash_path)
        .output()
        .expect("spawn panicking child");

    assert!(
        !output.status.success(),
        "forced panic child should exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("crash recorded to"),
        "panic hook should log the recorded crash to stderr; got: {stderr}"
    );
    assert!(
        stderr.contains(PANIC_SENTINEL),
        "default panic hook should still run and print the panic message; got: {stderr}"
    );

    let on_disk = read_app_crash_log(&crash_path);
    assert_eq!(on_disk.len(), 1, "expected one persisted crash record");
    assert_eq!(on_disk[0].app_version, "0.38.0-test");
    assert!(on_disk[0].message.contains(PANIC_SENTINEL));
    assert!(
        on_disk[0]
            .location
            .as_deref()
            .is_some_and(|loc| loc.contains("app_crash_panic.rs")),
        "expected panic source location, got {:?}",
        on_disk[0].location
    );
    assert!(!on_disk[0].notified);

    // Next launch: take the unnotified crash and publish it into a fresh launch
    // notification store.
    let crash = take_unnotified_app_crash(&crash_path).expect("next launch sees the crash");
    let mut store = Store::new(10_000, LAUNCH_QUIET_MS);
    store.publish(app_crashed_previously(&crash), 10_000);
    let effects = store.take_effects();

    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Show { .. })),
        "previous-crash notice must stay behind the bell, never pop a toast at launch: {effects:?}"
    );
    assert_eq!(store.count().unread, 1);
    assert_eq!(store.count().tone, Some(Tone::Warning));

    let entry = store
        .snapshot()
        .iter()
        .find(|entry| entry.key == APP_CRASH_KEY)
        .expect("crash notice in bell");
    assert_eq!(entry.title, APP_CRASH_TITLE);
    assert!(
        !entry.title.contains(PANIC_SENTINEL)
            && !entry
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains(PANIC_SENTINEL),
        "user-facing notice should stay calm and not dump raw panic internals"
    );
    assert_eq!(entry.actions.len(), 1);
    assert_eq!(entry.actions[0].id, "open-health");
    assert_eq!(
        app_press(&entry.key, &entry.actions[0].id),
        Some(AppPress::OpenHealth)
    );

    // Subsequent clean launch: no duplicate crash notice, while crash log
    // evidence stays on disk for Health support bundle export.
    assert_eq!(take_unnotified_app_crash(&crash_path), None);
    let after = read_app_crash_log(&crash_path);
    assert_eq!(after.len(), 1);
    assert!(after[0].notified);
}
