//! `runtime-info`: what Electron's smokes read with
//! `eval-js window.videorc.getRuntimeInfo()`, as far as the support bundle
//! carries it ([`crate::app::runtime_info`]): the platform, the app, and the
//! backend crash records on disk. `smoke:backend-resilience` reads it after
//! a killed backend restarts, to see the crash a bundle would export.
//!
//! It also answers `captionsPlatformUnavailableReason`, the app's own reason
//! live captions can't run on this platform (none where they can), as the
//! caption smokes' probe asks Electron's renderer
//! (`scripts/lib/captions-platform-skip.mjs`).

use std::path::PathBuf;

use serde_json::{Map, Value};
use videorc_app_core::smoke::{CommandFuture, SmokeCommandHandler};

pub const RUNTIME_INFO: &str = "runtime-info";

pub struct RuntimeInfoCommand {
    backend_crash_log_path: PathBuf,
    app_crash_log_path: PathBuf,
}

impl RuntimeInfoCommand {
    pub fn new(backend_crash_log_path: PathBuf, app_crash_log_path: PathBuf) -> Self {
        Self {
            backend_crash_log_path,
            app_crash_log_path,
        }
    }
}

impl SmokeCommandHandler for RuntimeInfoCommand {
    fn handles(&self, command: &str) -> bool {
        command == RUNTIME_INFO
    }

    fn run<'a>(&'a self, _command: &'a str, params: Map<String, Value>) -> CommandFuture<'a> {
        Box::pin(async move {
            if !params.is_empty() {
                return Err(format!("{RUNTIME_INFO} takes no parameters."));
            }
            let backend_path = self.backend_crash_log_path.clone();
            let app_path = self.app_crash_log_path.clone();
            let mut info = tokio::task::spawn_blocking(move || {
                crate::app::runtime_info::runtime_info(&backend_path, &app_path)
            })
            .await
            .map_err(|error| format!("{RUNTIME_INFO}: {error}"))?;
            info["captionsPlatformUnavailableReason"] = Value::from(
                videorc_app_core::studio::captions_readiness::captions_platform_unavailable_reason(
                    crate::app::hotkeys::node_platform(),
                ),
            );
            Ok(info)
        })
    }
}
