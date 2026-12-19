//! Library -> Cloud -> "Separate files" (plan 249 S22; Electron's
//! `useCloudIsoLibrary` in `library-cloud-iso.tsx`): which shows the Library
//! asks about their separate files, how the cloud's lists and this
//! computer's import journal become one take per cloud recording, and the
//! words for a refused import or cancel. The per-file logic is
//! [`crate::guests::iso`]'s; the shows rule is [`super::cloud_takes`]'s.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::client::RpcError;
use crate::guests::iso::{
    IsoImportJournal, IsoLibraryRow, IsoParsedTake, iso_error_text, iso_journal_rows,
    iso_library_rows,
};
use crate::user_error::{Failure, UserErrorContext, user_error_message};

/// One file of an import job moved.
pub const IMPORT_EVENT: &str = "cloud.iso.import";
/// `{ showId }`: a show's separate files in the cloud.
pub const STATUS: &str = "cloud.iso.status";
/// This computer's import journal, one per take.
pub const IMPORTS: &str = "cloud.iso.imports";
/// `{ showId, takeId, outputDirectoryCapability? }` -> `{ jobId }`.
pub const IMPORT: &str = "cloud.iso.import";
/// `{ jobId }`.
pub const CANCEL_IMPORT: &str = "cloud.iso.cancelImport";

/// Which shows are asked ([`super::cloud_takes::shows_to_ask`]).
pub use super::cloud_takes::shows_to_ask;

const IMPORT_CONTEXT: UserErrorContext = UserErrorContext {
    action: "import",
    object: "the separate files",
};
const CANCEL_CONTEXT: UserErrorContext = UserErrorContext {
    action: "cancel",
    object: "the import",
};

/// A take's separate files under its cloud recording's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudIsoTake {
    pub show_id: String,
    pub take_id: String,
    /// None when the cloud listed the take but its file list couldn't be read.
    pub rows: Option<Vec<IsoLibraryRow>>,
}

/// The takes by cloud recording id (the take's mixed program recording):
/// the journal first, then the cloud's list, which knows every file.
pub fn cloud_iso_takes(
    journals: &[IsoImportJournal],
    by_show: &BTreeMap<String, Vec<IsoParsedTake>>,
    now_ms: i64,
) -> BTreeMap<String, CloudIsoTake> {
    let mut takes = BTreeMap::new();
    for journal in journals {
        takes.insert(
            journal.program_recording_id.clone(),
            CloudIsoTake {
                show_id: journal.show_id.clone(),
                take_id: journal.take_id.clone(),
                rows: Some(iso_journal_rows(journal)),
            },
        );
    }
    for (show_id, parsed) in by_show {
        for take in parsed {
            match &take.take {
                Some(read) => {
                    takes.insert(
                        take.program_recording_id.clone(),
                        CloudIsoTake {
                            show_id: show_id.clone(),
                            take_id: read.manifest.take_id.clone(),
                            rows: Some(iso_library_rows(&read.manifest, now_ms)),
                        },
                    );
                }
                None => {
                    takes
                        .entry(take.program_recording_id.clone())
                        .or_insert_with(|| CloudIsoTake {
                            show_id: show_id.clone(),
                            take_id: String::new(),
                            rows: None,
                        });
                }
            }
        }
    }
    takes
}

/// `cloud.iso.import`'s params: the show, the take, and Output's folder as
/// the capability main issued (never a path).
pub fn import_params(show_id: &str, take_id: &str, output_capability: Option<&str>) -> Value {
    let mut params = json!({ "showId": show_id, "takeId": take_id });
    if let Some(capability) = output_capability.filter(|id| !id.is_empty()) {
        params["outputDirectoryCapability"] = json!(capability);
    }
    params
}

/// A refused import in plain words: the backend's known refusal, else the
/// generic next step. Never the method, the raw message or the code.
pub fn import_refusal_text(error: &RpcError) -> String {
    let copy = match iso_error_text(Some(error.code.as_str())) {
        Some(known) => user_error_message(
            Failure::Sentence {
                text: known,
                warning: false,
            },
            Some(IMPORT_CONTEXT),
        ),
        None => user_error_message(Failure::Rpc(error), Some(IMPORT_CONTEXT)),
    };
    format!("{}. {}", copy.title, copy.description)
}

/// A refused cancel in plain words.
pub fn cancel_refusal_text(error: &RpcError) -> String {
    let copy = user_error_message(Failure::Rpc(error), Some(CANCEL_CONTEXT));
    format!("{}. {}", copy.title, copy.description)
}

/// Words a caller already has (a folder that can't be used) as the
/// import's refusal line.
pub fn import_sentence(text: &str) -> String {
    let copy = user_error_message(
        Failure::Sentence {
            text,
            warning: false,
        },
        Some(IMPORT_CONTEXT),
    );
    format!("{}. {}", copy.title, copy.description)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guests::iso::iso_parsed_takes;
    use videorc_protocol::cloud_source_iso::{IsoDownloadRecord, IsoDownloadState};

    fn fixture_manifest() -> Value {
        let path = format!(
            "{}/../../protocol-fixtures/cloud-source-iso.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        fixture["valid"].clone()
    }

    /// Bug hunt 2026-12-19 record 3.1: the import names the show (the
    /// backend's `IsoImportParams` needs `showId`) and carries Output's
    /// folder as its capability when one is chosen.
    #[test]
    fn import_params_name_the_show_the_take_and_the_folder() {
        assert_eq!(
            import_params("sh_1", "tk_1", None),
            json!({ "showId": "sh_1", "takeId": "tk_1" })
        );
        assert_eq!(
            import_params("sh_1", "tk_1", Some("cap-9")),
            json!({ "showId": "sh_1", "takeId": "tk_1", "outputDirectoryCapability": "cap-9" })
        );
        assert_eq!(
            import_params("sh_1", "tk_1", Some("")),
            json!({ "showId": "sh_1", "takeId": "tk_1" })
        );
    }

    #[test]
    fn refusals_are_plain_words() {
        let known = RpcError::new(IMPORT, "cloud-iso-import-failed", "HTTP 503 from r2");
        assert_eq!(
            import_refusal_text(&known),
            "Couldn't import the separate files. The separate files couldn't be downloaded. Try again."
        );
        let raw = RpcError::new(IMPORT, "invalid-params", "missing field `showId`");
        let text = import_refusal_text(&raw);
        assert!(
            text.starts_with("Couldn't import the separate files."),
            "{text}"
        );
        assert!(!text.contains("showId"), "{text}");
        let cancel = cancel_refusal_text(&RpcError::new(CANCEL_IMPORT, "x", "boom"));
        assert!(
            cancel.starts_with("Couldn't cancel the import."),
            "{cancel}"
        );
        assert!(!cancel.contains("boom"), "{cancel}");
    }

    /// The cloud's list wins over the journal; an unreadable take with no
    /// journal still has its row (no files); a journal-only take shows.
    #[test]
    fn takes_come_from_the_journal_then_the_cloud() {
        let manifest = fixture_manifest();
        let status: crate::guests::iso::IsoStatus = serde_json::from_value(json!({
            "takes": [
                { "manifest": manifest, "programRecordingId": "rec_cloud" },
                { "manifest": { "bad": true }, "programRecordingId": "rec_bad" }
            ]
        }))
        .unwrap();
        let parsed = iso_parsed_takes(Some(&status));
        let take_id = parsed[0].take.as_ref().unwrap().manifest.take_id.clone();
        let now = parsed[0].take.as_ref().unwrap().manifest.created_at_ms + 120_000;
        let by_show = BTreeMap::from([("sh_1".to_string(), parsed)]);
        let journals = vec![
            IsoImportJournal {
                show_id: "sh_old".into(),
                take_id: "tk_old".into(),
                program_recording_id: "rec_old".into(),
                records: vec![IsoDownloadRecord {
                    entry_id: "host/host-microphone/g1".into(),
                    object_key: "k".into(),
                    expected_bytes: Some(10),
                    state: IsoDownloadState::Complete,
                    attempts: 1,
                    local_file_name: "a.m4a".into(),
                    bytes: Some(10),
                    error: None,
                }],
            },
            IsoImportJournal {
                show_id: "sh_1".into(),
                take_id: take_id.clone(),
                program_recording_id: "rec_cloud".into(),
                records: vec![],
            },
        ];
        let takes = cloud_iso_takes(&journals, &by_show, now);
        assert_eq!(takes.len(), 3);
        let cloud = &takes["rec_cloud"];
        assert_eq!(cloud.show_id, "sh_1");
        assert_eq!(cloud.take_id, take_id);
        assert_eq!(cloud.rows.as_ref().map(Vec::len), Some(6));
        assert_eq!(takes["rec_bad"].rows, None);
        assert_eq!(takes["rec_old"].show_id, "sh_old");
        assert_eq!(takes["rec_old"].rows.as_ref().map(Vec::len), Some(1));
    }
}
