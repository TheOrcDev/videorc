//! The part of Electron's `getRuntimeInfo()` the support bundle carries
//! (`runtimeInfo`): the platform, which app wrote it, and the backend crash
//! evidence that survives a supervisor restart (`userData/backend-crashes.json`,
//! most recent first). The Health page's export sends it, and the smoke
//! command `runtime-info` answers the same value, so a smoke reads exactly
//! what a support bundle exported after a crash would carry.

use std::path::Path;

use serde_json::{Value, json};
use videorc_app_core::crash_log;

/// `runtimeInfo` as the support bundle exports it. Reads the crash log from
/// disk: call it off the UI thread.
pub fn runtime_info(crash_log_path: &Path) -> Value {
    json!({
        "platform": crate::app::hotkeys::node_platform(),
        "app": "gpui",
        "backendCrashes": crash_log::read_crash_log(crash_log_path),
    })
}
