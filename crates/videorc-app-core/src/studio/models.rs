//! Plan 278 F3b: the on-device models (`model_store.rs`), as the Studio
//! holds them for Settings and for the features that ask for one.
//!
//! Once connected, the core reads `models.status` until an answer lands,
//! then follows `models.changed`. Lagged events read it again. Every read
//! and change carries a revision, so an answer older than the last event or
//! change is dropped.

use std::time::Duration;

use serde_json::json;
use videorc_protocol::{ModelFailure, ModelRow, ModelStatus, ModelsState};

use super::{Studio, StudioBackend};
use crate::user_error::{self, Failure, UserErrorContext};

pub const STATUS_METHOD: &str = "models.status";
pub const ENSURE_METHOD: &str = "models.ensure";
pub const REMOVE_METHOD: &str = "models.remove";
pub const CHANGED_EVENT: &str = "models.changed";

const FIRST_READ_RETRY: Duration = Duration::from_secs(1);
const MAX_READ_RETRY: Duration = Duration::from_secs(10);

pub mod copy {
    pub const TITLE: &str = "On-device models";
    pub const DESCRIPTION: &str =
        "Downloaded the first time a feature needs them. They run on this computer.";
    pub const REMOVE: &str = "Remove";
    pub const CANCEL: &str = "Cancel";
    pub const TRY_AGAIN: &str = "Try again";
}

/// "13 MB": decimal megabytes, never less than one.
fn size(bytes: u64) -> String {
    format!(
        "{} MB",
        ((bytes as f64 / 1_000_000.0).round() as u64).max(1)
    )
}

/// What a feature says before its model is here.
pub fn needs_download(row: &ModelRow) -> String {
    format!("This needs a one-time download of {}.", size(row.bytes))
}

pub(super) fn failure(reason: ModelFailure) -> &'static str {
    match reason {
        ModelFailure::Offline => "The download stopped. Check your internet connection.",
        ModelFailure::Server => "The download isn't available right now.",
        ModelFailure::Checksum => "The download was damaged, so it was deleted.",
        ModelFailure::DiskFull => "There isn't enough free disk space.",
        ModelFailure::Disk => "The download couldn't be saved.",
    }
}

/// One row of Settings' On-device models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelLine {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub error: Option<&'static str>,
    /// The row's Remove, or Cancel while it downloads.
    pub remove: &'static str,
}

/// The rows: every model that was asked for. One that never was takes no
/// room, so the section is absent until a feature downloads something.
pub fn lines(state: Option<&ModelsState>) -> Vec<ModelLine> {
    state
        .into_iter()
        .flat_map(|state| &state.models)
        .filter(|row| row.status != ModelStatus::Missing)
        .map(|row| {
            let facts = format!("{} · Used by {}", size(row.bytes), row.used_by);
            ModelLine {
                id: row.id.clone(),
                name: row.name.clone(),
                detail: match row.status {
                    ModelStatus::Downloading { pct } => format!("Downloading {pct}% · {facts}"),
                    _ => facts,
                },
                error: match row.status {
                    ModelStatus::Failed { reason } => Some(failure(reason)),
                    _ => None,
                },
                remove: match row.status {
                    ModelStatus::Downloading { .. } => copy::CANCEL,
                    _ => copy::REMOVE,
                },
            }
        })
        .collect()
}

/// The state and the revision that drops stale answers.
#[derive(Debug, Default)]
pub(super) struct ModelsCore {
    /// `None` until the backend answers.
    pub state: Option<ModelsState>,
    revision: u64,
    stale: bool,
}

impl ModelsCore {
    fn begin(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }

    fn changed(&mut self, state: ModelsState) {
        self.revision += 1;
        self.stale = false;
        self.state = Some(state);
    }

    fn answered(&mut self, revision: u64, state: ModelsState) {
        if revision == self.revision {
            self.stale = false;
            self.state = Some(state);
        }
    }

    pub fn mark_stale(&mut self) {
        self.revision += 1;
        self.stale = true;
    }

    pub fn forget(&mut self) {
        self.revision += 1;
        self.stale = false;
        self.state = None;
    }

    fn wants_read(&self) -> bool {
        self.stale || self.state.is_none()
    }
}

impl<B: StudioBackend> Studio<B> {
    /// Reads the state once kicked (a new connection, lost events), until it
    /// lands. [`Self::drive`] runs it.
    pub(super) async fn read_models_when_kicked(&self) {
        loop {
            self.models_kick.notified().await;
            let mut delay = FIRST_READ_RETRY;
            while self.is_connected() && self.lock().models.wants_read() {
                let revision = self.lock().models.begin();
                let answer = self
                    .backend
                    .sources_request(STATUS_METHOD, json!({}))
                    .await
                    .and_then(|value| {
                        super::backend::read_json::<ModelsState>(STATUS_METHOD, value)
                    });
                match answer {
                    Ok(state) => {
                        self.lock().models.answered(revision, state);
                        self.publish();
                    }
                    Err(error) => {
                        self.config.logger.warn(format!(
                            "[models] status failed ({}): {}",
                            error.code, error.message
                        ));
                        tokio::select! {
                            () = tokio::time::sleep(delay) => {
                                delay = (delay * 2).min(MAX_READ_RETRY);
                            }
                            () = self.models_kick.notified() => delay = FIRST_READ_RETRY,
                        }
                    }
                }
            }
        }
    }

    pub(super) fn models_changed(&self, payload: serde_json::Value) {
        match serde_json::from_value::<ModelsState>(payload) {
            Ok(state) => {
                self.lock().models.changed(state);
                self.publish();
            }
            Err(error) => self
                .config
                .logger
                .warn(format!("[models] {CHANGED_EVENT} did not read: {error}")),
        }
    }

    /// Starts the download of `id`, or joins it. `Err` carries the sentence
    /// the surface shows.
    pub async fn ensure_model(&self, id: &str) -> Result<(), String> {
        self.change_models(ENSURE_METHOD, id, "download").await
    }

    /// Deletes `id`, ending its download first.
    pub async fn remove_model(&self, id: &str) -> Result<(), String> {
        self.change_models(REMOVE_METHOD, id, "remove").await
    }

    async fn change_models(
        &self,
        method: &'static str,
        id: &str,
        action: &'static str,
    ) -> Result<(), String> {
        if !self.is_connected() {
            return Err(crate::editor::inspector::copy::OFFLINE_LOCK_REASON.to_string());
        }
        let revision = self.lock().models.begin();
        let answer = self
            .backend
            .sources_request(method, json!({ "id": id }))
            .await
            .and_then(|value| super::backend::read_json::<ModelsState>(method, value));
        match answer {
            Ok(state) => {
                self.lock().models.answered(revision, state);
                self.publish();
                Ok(())
            }
            Err(error) => {
                // The state may have changed before the refusal: read it.
                self.lock().models.mark_stale();
                self.models_kick.notify_one();
                let copy = user_error::user_error_message(
                    Failure::Rpc(&error),
                    Some(UserErrorContext {
                        action,
                        object: "the model",
                    }),
                );
                Err(format!("{}. {}", copy.title, copy.description))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: ModelStatus) -> ModelRow {
        ModelRow {
            id: "point-ocr".to_string(),
            name: "Words on screen".to_string(),
            used_by: "Point".to_string(),
            bytes: 12_703_349,
            status,
        }
    }

    fn line(status: ModelStatus) -> Option<ModelLine> {
        let state = ModelsState {
            models: vec![row(status)],
        };
        lines(Some(&state)).into_iter().next()
    }

    #[test]
    fn the_list_says_each_model_in_words() {
        assert_eq!(lines(None), []);
        assert_eq!(line(ModelStatus::Missing), None);
        let ready = line(ModelStatus::Ready).unwrap();
        assert_eq!(ready.name, "Words on screen");
        assert_eq!(ready.detail, "13 MB · Used by Point");
        assert_eq!((ready.error, ready.remove), (None, "Remove"));
        let downloading = line(ModelStatus::Downloading { pct: 42 }).unwrap();
        assert_eq!(
            downloading.detail,
            "Downloading 42% · 13 MB · Used by Point"
        );
        assert_eq!((downloading.error, downloading.remove), (None, "Cancel"));
    }

    #[test]
    fn every_failure_has_its_own_plain_sentence() {
        let all = [
            ModelFailure::Offline,
            ModelFailure::Server,
            ModelFailure::Checksum,
            ModelFailure::DiskFull,
            ModelFailure::Disk,
        ];
        let words: std::collections::HashSet<_> = all
            .into_iter()
            .map(|reason| line(ModelStatus::Failed { reason }).unwrap().error.unwrap())
            .collect();
        assert_eq!(words.len(), all.len());
        for word in words {
            assert!(word.ends_with('.') && !word.contains("http"), "{word}");
        }
    }

    #[test]
    fn a_feature_names_the_size_before_it_downloads() {
        assert_eq!(
            needs_download(&row(ModelStatus::Missing)),
            "This needs a one-time download of 13 MB."
        );
        let mut tiny = row(ModelStatus::Missing);
        tiny.bytes = 10;
        assert_eq!(
            needs_download(&tiny),
            "This needs a one-time download of 1 MB."
        );
    }

    #[test]
    fn an_answer_older_than_an_event_is_dropped() {
        let state = |status| ModelsState {
            models: vec![row(status)],
        };
        let mut core = ModelsCore::default();
        assert!(core.wants_read());
        let read = core.begin();
        core.changed(state(ModelStatus::Ready));
        core.answered(read, state(ModelStatus::Missing));
        assert_eq!(core.state, Some(state(ModelStatus::Ready)));
        assert!(!core.wants_read());
        core.mark_stale();
        assert!(core.wants_read());
        let read = core.begin();
        core.answered(read, state(ModelStatus::Missing));
        assert!(!core.wants_read());
        core.forget();
        assert_eq!(core.state, None);
    }
}
