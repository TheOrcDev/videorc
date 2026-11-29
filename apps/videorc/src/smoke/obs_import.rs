//! `obs-import-read`: what Electron's `smoke:obs-import` reads with `eval-js
//! window.videorc.obsDiscover()`, `obsRead(collection, profile)` and
//! `obsReadStreamKey(profile)`, through the same admin reads the Settings →
//! Import from OBS dialog makes (`obs_import::reads`). Each answer is the
//! backend's JSON as the dialog receives it, after the dialog's own parse
//! has accepted it, so the smoke judges exactly what the app would show.
//!
//! `{ "operation": "discover" }`, `{ "operation": "read", "collection",
//! "profile" }`, `{ "operation": "stream-key", "profile" }`.

use serde_json::{Map, Value, json};
use tokio::sync::watch;
use videorc_app_core::settings_page::obs_import::{self as obs, ObsDiscovery, ObsSetup};
use videorc_app_core::smoke::{CommandFuture, SmokeCommandHandler};
use videorc_app_core::supervisor::BackendState;

pub const OBS_IMPORT_READ: &str = "obs-import-read";

pub struct ObsImportCommand {
    backend: watch::Receiver<BackendState>,
}

impl ObsImportCommand {
    pub fn new(backend: watch::Receiver<BackendState>) -> Self {
        Self { backend }
    }
}

fn text<'a>(params: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{OBS_IMPORT_READ} needs a {key}."))
}

impl SmokeCommandHandler for ObsImportCommand {
    fn handles(&self, command: &str) -> bool {
        command == OBS_IMPORT_READ
    }

    fn run<'a>(&'a self, _command: &'a str, params: Map<String, Value>) -> CommandFuture<'a> {
        Box::pin(async move {
            let bootstrap = self
                .backend
                .borrow()
                .bootstrap()
                .cloned()
                .ok_or("Videorc's engine isn't running.")?;
            match params.get("operation").and_then(Value::as_str) {
                Some("discover") => {
                    let value = obs::reads::discover(&bootstrap).await?;
                    serde_json::from_value::<ObsDiscovery>(value.clone())
                        .map_err(|error| format!("The dialog can't read obs.discover: {error}"))?;
                    Ok(value)
                }
                Some("read") => {
                    let collection = text(&params, "collection")?;
                    let profile = text(&params, "profile")?;
                    let value = obs::reads::read(&bootstrap, collection, profile).await?;
                    serde_json::from_value::<Option<ObsSetup>>(value.clone())
                        .map_err(|error| format!("The dialog can't read obs.read: {error}"))?;
                    Ok(value)
                }
                Some("stream-key") => {
                    let profile = text(&params, "profile")?;
                    Ok(json!(obs::reads::stream_key(&bootstrap, profile).await?))
                }
                _ => Err(format!(
                    "{OBS_IMPORT_READ} needs an operation: discover, read or stream-key."
                )),
            }
        })
    }
}
