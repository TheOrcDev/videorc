mod cloud_archives;
mod cloud_clips;
mod cloud_latency;
pub(crate) use cloud_latency::LatencyMinuteRow;
mod cloud_recordings;
mod cloud_speech;
pub(crate) use cloud_speech::HostTranscriptCue;
mod cloud_source_iso;
pub(crate) mod compact;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::banners::{
    BannerUpdate, NewBanner, REFUSAL_FOUR_SHOWING, REFUSAL_TOO_MANY, banner_image_file_name,
    banner_thumbnail_file_name,
};
use crate::chat_commands::{ChatCommand, ChatCommandDraft, ChatCommandsState};
use crate::command_clock::{BusyClock, BusyGuard};
use crate::diagnostics::permission_pane_for_log;
use crate::live_chat::{
    CommentsSendOperation, CommentsSendOperationPhase, LiveChatAuthorVerified,
    LiveChatEventDetails, LiveChatEventType, LiveChatMessage, LiveChatMessageFragment,
    MembershipKind, SubscriptionKind,
};
use crate::live_chat_moderation::{ModerationOperation, ModerationPhase};
use crate::overlay_layout::OverlayRect;
use crate::process_job::output_owned_std_with_timeout;
use crate::protocol::{
    AiArtifact, AiArtifactKind, AiArtifactStatus, Banner, CleanCutEdl, CleanCutJob,
    CleanCutJobState, CleanCutMode, CohostReportChatPlatformCount, CohostSessionReport,
    DiagnosticStats, HealthEvent, HealthLevel, LayoutSettings, NoiseCleanupJob,
    NoiseCleanupJobStatus, OutputSettings, SessionAiArtifactsPage, SessionHealthEventsPage,
    SessionListItem, SessionListPage, SessionLogEntry, SessionLogsPage, SessionStorageTotals,
    SessionSummary, Sound, SoundMode, SoundboardSettingsParams, SoundboardState, SourceSelection,
    StreamScreen, StreamScreenStatus, StreamScreenVideo,
};
use crate::repair::{GateStatus, RepairJob, RepairJobStatus};
use crate::sound_store::{
    NewSound, REFUSAL_SOUND_TOO_MANY, REFUSAL_SOUNDS_TOTAL_TOO_LONG, SOUND_MAX_COUNT,
    SOUND_TOTAL_MAX_DURATION_MS, SoundSettings, SoundUpdate, lowest_free_hotkey, sound_file_name,
    starter_hotkey,
};
use crate::streaming::{
    PlatformAccount, PlatformAccountStatus, StreamMetadataDraft, StreamPlatform,
    UpsertPlatformAccount, default_stream_metadata_draft, normalize_stream_metadata_draft,
    stream_platform_from_id, stream_platform_id,
};

const MAX_NOISE_CLEANUP_JOB_LIST: usize = 1_000;
const MAX_CLEAN_CUT_JOB_LIST: usize = 1_000;
/// The states in which a Clean cut worker owns the job (plan 119). Must match
/// `CleanCutJobState::is_active` and the partial unique index.
const CLEAN_CUT_ACTIVE_STATES_SQL: &str =
    "('queued', 'transcribing', 'analyzing', 'rendering', 'validating')";
// Stays below both the renderer's 30s backend request contract and the
// backend's 30s post-finalization hard-exit grace. The child is killed/reaped
// by `output_owned_std_with_timeout` before this operation returns.
const SCREEN_IMAGE_OPTIMIZER_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    path: PathBuf,
    /// How long the connection was held or waited for (`command_clock`).
    busy: Arc<BusyClock>,
}

/// The connection, while its holder counts as busy with the disk.
pub(crate) struct ConnectionGuard<'a> {
    // Dropped in this order: the connection is free before the clock stops.
    conn: std::sync::MutexGuard<'a, Connection>,
    _busy: BusyGuard<'a>,
}

impl std::ops::Deref for ConnectionGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.conn
    }
}

impl std::ops::DerefMut for ConnectionGuard<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }
}

/// The `app_settings` namespace of the UI settings store (plan 220 S1.4a):
/// `ui:<renderer key>`. No backend-private row carries a colon, and the
/// generic `load_setting`/`save_setting` refuse the prefix, so the two can
/// never meet.
pub const UI_SETTINGS_KEY_PREFIX: &str = "ui:";
/// Backend-private row holding the store's revision (a JSON integer).
const UI_SETTINGS_REVISION_KEY: &str = "uiSettingsRevision";
/// Backend-private row holding the one-time `localStorage` migration mark.
const UI_SETTINGS_LOCAL_STORAGE_MIGRATED_KEY: &str = "uiSettingsLocalStorageMigrated";
/// Backend-private rows `uiSettingsDeleted/<renderer key>`: a deleted UI
/// setting's tombstone, whose `updated_at` is when it was deleted. Outside
/// the `ui:` namespace, so a `get` never lists them.
const UI_SETTINGS_TOMBSTONE_PREFIX: &str = "uiSettingsDeleted/";

fn reject_ui_settings_namespace(key: &str) -> Result<()> {
    if key.starts_with(UI_SETTINGS_KEY_PREFIX) {
        bail!(
            "app_settings key {key:?} is in the UI settings namespace ({UI_SETTINGS_KEY_PREFIX}); use the ui_settings_* helpers"
        );
    }
    Ok(())
}

/// What one UI settings batch landed, and the revision after it.
#[derive(Debug, Clone, PartialEq)]
pub struct UiSettingsApplied {
    pub revision: u64,
    pub put: BTreeMap<String, serde_json::Value>,
    pub delete: Vec<String>,
}

/// Persisted active-Screen selection before output reconciliation. An
/// unavailable selection deliberately carries only its id: a missing or
/// tampered path must never cross back into the compositor/recording output.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "plan 268: a takeover carries its video record; one selection is read per transition, never stored in bulk"
)]
pub(crate) enum ActiveStreamScreenSelection {
    Inactive,
    Ready(StreamScreen),
    Unavailable { screen_id: String },
}

#[derive(Debug, Clone)]
pub struct SessionCloneFacts {
    pub title: String,
    pub output_path: Option<String>,
    pub mp4_path: Option<String>,
}

/// When a session started and how long it ran, for readers that place events
/// on its timeline (plan 119: moments, the Buddy report).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTiming {
    pub started_at: String,
    pub duration_ms: Option<i64>,
}

const PERFORMANCE_CHECK_PROCESSING_KIND: &str = "performance-check";

/// `app_settings` key of the remembered capture: the last Record or Go Live
/// request, which the Windows encoder prewarm reads back for its video
/// profile. Written only through [`Database::save_last_capture_session`].
pub(crate) const LAST_CAPTURE_SESSION_SETTING_KEY: &str = "last_capture_session";

/// Written in the same transaction as the one-time scrub of the rows where
/// older builds stored stream credentials ([`scrub_stored_stream_credentials`]),
/// so the rows are scrubbed once per database.
pub(crate) const STORED_STREAM_CREDENTIALS_SCRUBBED_SETTING_KEY: &str =
    "stored_stream_credentials_scrubbed";

/// Written once the file itself holds no old copy of those credentials: after
/// the `VACUUM` and a checkpoint that completed ([`compact`]).
pub(crate) const STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY: &str =
    "stored_stream_credentials_purged";

/// Written in the same transaction as [`tidy_session_texts`].
const SESSION_TEXTS_TIDIED_SETTING_KEY: &str = "session_texts_tidied";

/// Written once the file was rebuilt after that ([`compact`]).
const SESSION_TEXTS_COMPACTED_SETTING_KEY: &str = "session_texts_compacted";

/// Clears every stream credential from a capture request (the JSON of a
/// `StartSessionParams`) before it is written to the database: each
/// destination's `streamKey`, the `serverUrl` of a full-URL destination (the
/// URL is the key there) and the legacy one-destination `output.rtmp` server
/// and key. Stream keys live in the secret store; a session start reads them
/// into its in-memory request, and a key typed but never saved there has no
/// business on disk either. Every field stays present (as an empty string)
/// and `streamKeySecretRef` stays, so the row still reads back as a request
/// and a later start fetches each saved key from the secret store again.
/// Returns whether anything was cleared.
fn clear_capture_request_credentials(request: &mut serde_json::Value) -> bool {
    let mut cleared = request
        .pointer_mut("/output/rtmp")
        .is_some_and(clear_rtmp_credentials);
    if let Some(targets) = request
        .pointer_mut("/streaming/targets")
        .and_then(serde_json::Value::as_array_mut)
    {
        for target in targets {
            cleared |= clear_string_field(target, "streamKey");
            if target.get("urlMode").and_then(serde_json::Value::as_str) == Some("full-url") {
                cleared |= clear_string_field(target, "serverUrl");
            }
        }
    }
    cleared
}

/// The legacy one-destination block (`RtmpSettings`): nothing reads its
/// server or key back from the database, and a custom server URL can carry
/// the key.
fn clear_rtmp_credentials(rtmp: &mut serde_json::Value) -> bool {
    let server = clear_string_field(rtmp, "serverUrl");
    let key = clear_string_field(rtmp, "streamKey");
    server || key
}

fn clear_string_field(object: &mut serde_json::Value, field: &str) -> bool {
    let Some(serde_json::Value::String(text)) = object.get_mut(field) else {
        return false;
    };
    if text.is_empty() {
        return false;
    }
    text.clear();
    true
}

/// `sessions.output_json` for a new row, without the legacy `rtmp` server
/// and key ([`clear_rtmp_credentials`]). No reader uses them, and the
/// renderer still sends a raw key there when moving it to the secret store
/// failed.
fn session_output_json(output: &OutputSettings) -> Result<String> {
    let mut output = serde_json::to_value(output)?;
    if let Some(rtmp) = output.get_mut("rtmp") {
        clear_rtmp_credentials(rtmp);
    }
    Ok(serde_json::to_string(&output)?)
}

/// One `app_settings` row's JSON, read on `conn` (inside its transaction).
fn setting_json<T: serde::de::DeserializeOwned>(conn: &Connection, key: &str) -> Result<Option<T>> {
    conn.query_row(
        "SELECT value_json FROM app_settings WHERE key = ?1",
        params![key],
        |row| row.get::<_, String>(0),
    )
    .optional()?
    .map(|value_json| serde_json::from_str::<T>(&value_json))
    .transpose()
    .with_context(|| format!("app setting {key} holds unreadable JSON"))
}

/// Every UI setting on `conn`, keyed by its renderer name (the `ui:` prefix
/// removed).
fn ui_settings_entries(conn: &Connection) -> Result<BTreeMap<String, serde_json::Value>> {
    let mut stmt = conn.prepare(
        "SELECT key, value_json FROM app_settings
         WHERE substr(key, 1, ?1) = ?2
         ORDER BY key ASC",
    )?;
    let prefix_len = UI_SETTINGS_KEY_PREFIX.len() as i64;
    let rows = stmt.query_map(params![prefix_len, UI_SETTINGS_KEY_PREFIX], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut entries = BTreeMap::new();
    for row in rows {
        let (key, value_json) = row?;
        let name = key[UI_SETTINGS_KEY_PREFIX.len()..].to_string();
        let value: serde_json::Value = serde_json::from_str(&value_json)
            .with_context(|| format!("UI setting {name} holds unreadable JSON"))?;
        entries.insert(name, value);
    }
    Ok(entries)
}

fn setting_exists(conn: &Connection, key: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM app_settings WHERE key = ?1",
            params![key],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// From 2026-10-23 (`c5033f622`) every Record or Go Live saved the remembered
/// capture after the start had read each destination's key from the secret
/// store, so `last_capture_session` held those keys in plain text; and a raw
/// key the renderer still held reached `sessions.output_json` as
/// `output.rtmp.streamKey`. This clears the rows, once, at open, before any
/// other connection exists, with `secure_delete` on, which zeroes what that
/// UPDATE frees. Every start since 2026-10-23 rewrote the row without it, so
/// older copies sit in freed pages until [`compact`] rebuilds the file.
///
/// Only a database that existed before this open runs it; one the open
/// creates is marked done instead ([`mark_new_database_purged`]). The marker
/// is written in the same transaction, so an interrupted launch leaves both
/// or neither.
fn scrub_stored_stream_credentials_once(conn: &mut Connection) -> Result<()> {
    if setting_exists(conn, STORED_STREAM_CREDENTIALS_SCRUBBED_SETTING_KEY)? {
        return Ok(());
    }
    with_secure_delete(conn, scrub_stored_stream_credentials)
}

/// Runs `work` with `secure_delete` on, which zeroes what it frees in the
/// file, and sets it back to what it was, after an error too.
fn with_secure_delete(
    conn: &mut Connection,
    work: impl FnOnce(&mut Connection) -> Result<()>,
) -> Result<()> {
    let set = |conn: &Connection, value: i64| {
        conn.pragma_update_and_check(None, "secure_delete", value, |row| row.get::<_, i64>(0))
    };
    let before: i64 = conn.pragma_query_value(None, "secure_delete", |row| row.get(0))?;
    set(conn, 1)?;
    let done = work(conn);
    set(conn, before)?;
    done
}

/// Brings the texts older builds saved with a session to what this build
/// saves, once. Only the text changes, and only where it has to.
fn tidy_session_texts(conn: &mut Connection) -> Result<()> {
    if setting_exists(conn, SESSION_TEXTS_TIDIED_SETTING_KEY)? {
        return Ok(());
    }
    with_secure_delete(conn, |conn| {
        let transaction = conn.transaction()?;
        for table in ["health_events", "session_logs"] {
            let mut texts = transaction.prepare(&format!(
                "SELECT rowid, message FROM {table}
                 WHERE message LIKE '%rtmp%://%' OR message LIKE '%srt://%'"
            ))?;
            let texts = texts
                .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get(1)?)))?
                .collect::<std::result::Result<Vec<(i64, String)>, _>>()?;
            let mut update = transaction
                .prepare(&format!("UPDATE {table} SET message = ?2 WHERE rowid = ?1"))?;
            for (row, text) in texts {
                let short = crate::state::redact_stream_urls(&text);
                if short != text {
                    update.execute(params![row, short])?;
                }
            }
        }
        transaction.execute(
            "INSERT INTO app_settings (key, value_json, updated_at) VALUES (?1, '1', ?2)",
            params![SESSION_TEXTS_TIDIED_SETTING_KEY, Utc::now().to_rfc3339()],
        )?;
        transaction.commit()?;
        Ok(())
    })?;
    // The log's old frames go too, unless a reader still uses them.
    let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        row.get::<_, i64>(0)
    });
    Ok(())
}

/// A database this open created has nothing to scrub, purge or tidy, so it
/// gets every marker, in the transaction that creates its schema, and never runs
/// the scrub, the `VACUUM` or the checkpoint: every unit test and every new
/// install opens one, and the purge's disk work there was pure load. A first
/// open cut off before that commit leaves an empty file, which the next open
/// creates again.
fn mark_new_database_purged(conn: &Connection) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    for key in [
        STORED_STREAM_CREDENTIALS_SCRUBBED_SETTING_KEY,
        STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY,
        SESSION_TEXTS_TIDIED_SETTING_KEY,
        SESSION_TEXTS_COMPACTED_SETTING_KEY,
    ] {
        conn.execute(
            "INSERT INTO app_settings (key, value_json, updated_at) VALUES (?1, '1', ?2)
             ON CONFLICT(key) DO NOTHING",
            params![key, now],
        )?;
    }
    Ok(())
}

/// The scrub itself, in one transaction with its marker. A remembered
/// capture that is not JSON is deleted: nothing can read it back, and it may
/// hold a key.
fn scrub_stored_stream_credentials(conn: &mut Connection) -> Result<()> {
    let transaction = conn.transaction()?;
    let remembered: Option<String> = transaction
        .query_row(
            "SELECT value_json FROM app_settings WHERE key = ?1",
            params![LAST_CAPTURE_SESSION_SETTING_KEY],
            |row| row.get(0),
        )
        .optional()?;
    let now = Utc::now().to_rfc3339();
    if let Some(remembered) = remembered {
        match serde_json::from_str::<serde_json::Value>(&remembered) {
            Ok(mut request) => {
                if clear_capture_request_credentials(&mut request) {
                    transaction.execute(
                        "UPDATE app_settings SET value_json = ?2, updated_at = ?3 WHERE key = ?1",
                        params![
                            LAST_CAPTURE_SESSION_SETTING_KEY,
                            serde_json::to_string(&request)?,
                            now
                        ],
                    )?;
                }
            }
            Err(_) => {
                transaction.execute(
                    "DELETE FROM app_settings WHERE key = ?1",
                    params![LAST_CAPTURE_SESSION_SETTING_KEY],
                )?;
            }
        }
    }
    // CASE, not AND: SQLite may evaluate AND terms in any order, and a JSON
    // function on a malformed row would fail the whole open.
    transaction.execute(
        "UPDATE sessions
            SET output_json = json_set(output_json, '$.rtmp.serverUrl', '', '$.rtmp.streamKey', '')
          WHERE CASE
                    WHEN NOT json_valid(output_json) THEN 0
                    WHEN json_type(output_json, '$.rtmp') IS NOT 'object' THEN 0
                    ELSE ifnull(json_extract(output_json, '$.rtmp.serverUrl'), '') <> ''
                      OR ifnull(json_extract(output_json, '$.rtmp.streamKey'), '') <> ''
                END",
        [],
    )?;
    transaction.execute(
        "INSERT INTO app_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)",
        params![STORED_STREAM_CREDENTIALS_SCRUBBED_SETTING_KEY, "1", now],
    )?;
    transaction.commit()?;
    Ok(())
}

/// Plan 200 C1/C3: the take facts an MP4 export stamps into the file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mp4ExportTakeRow {
    /// RFC 3339 take start (Combined's, copied onto the separate files).
    pub started_at: String,
    /// False for imports, duplicates and processed copies: their timing
    /// and start are not a Videorc capture's.
    pub captured_by_videorc: bool,
    /// The take's configured integer frame rate.
    pub fps: Option<u32>,
    /// Markers live on the Combined session; separate files read them there.
    pub marker_session_id: String,
}

#[derive(Debug, Clone)]
pub struct NewSession {
    pub id: String,
    pub title: String,
    pub started_at: String,
    pub mode: String,
    pub output_path: Option<String>,
    pub container: Option<String>,
    pub stream_preset: Option<String>,
    pub sources: SourceSelection,
    pub layout: LayoutSettings,
    pub output: OutputSettings,
}

#[derive(Debug, Clone)]
pub(crate) struct NoiseCleanupSource {
    pub id: String,
    pub title: String,
    pub status: String,
    pub mode: String,
    pub media_path: Option<String>,
    pub container: Option<String>,
    pub sources: SourceSelection,
    pub derived_from_session_id: Option<String>,
    pub processing_kind: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct PersistedNoiseCleanupJob {
    pub job: NoiseCleanupJob,
    pub source_identity: SessionFileBoundIdentity,
    pub source_full_sha256: String,
}

/// The session facts Clean cut eligibility reads (plan 119 decision 11), and
/// the title S13 names the derived session after.
#[derive(Debug, Clone)]
pub(crate) struct CleanCutSource {
    pub title: String,
    pub status: String,
    pub mode: String,
    pub mp4_path: Option<String>,
    pub duration_ms: Option<i64>,
    pub derived_from_session_id: Option<String>,
    pub processing_kind: Option<String>,
}

/// A `clean_cut_jobs` row: the renderer snapshot plus the JSON columns the
/// worker owns and the renderer never sees whole.
#[derive(Debug, Clone)]
pub(crate) struct PersistedCleanCutJob {
    pub job: CleanCutJob,
    pub source_identity_json: Option<String>,
    pub analysis_json: Option<String>,
    pub edl_json: Option<String>,
    /// Plan 119 S13: the render's staging and final paths, recorded before
    /// FFmpeg writes a byte so startup can sweep a stray partial file. Clean
    /// cut deliberately stays out of the shared `session_file_operations`
    /// journal (see `complete_clean_cut_derivative`).
    pub render_json: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum CleanCutJobCreation {
    Created(PersistedCleanCutJob),
    /// A worker already owns a job for this source and mode.
    AlreadyActive,
    /// The latest job for this source and mode has a cut list waiting for
    /// review; starting again returns it instead of discarding edits.
    Ready(PersistedCleanCutJob),
}

#[derive(Debug, Clone)]
pub struct PlatformAccountCredentials {
    pub account: PlatformAccount,
    pub token_secret_ref: Option<String>,
    pub refresh_token_secret_ref: Option<String>,
    pub stream_key_secret_ref: Option<String>,
    pub write_generation: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlatformAccountWriteExpectation {
    pub exists: bool,
    pub token_secret_ref: Option<String>,
    pub refresh_token_secret_ref: Option<String>,
    pub stream_key_secret_ref: Option<String>,
    pub generation: u64,
}

impl PlatformAccountWriteExpectation {
    pub fn absent(generation: u64) -> Self {
        Self {
            exists: false,
            token_secret_ref: None,
            refresh_token_secret_ref: None,
            stream_key_secret_ref: None,
            generation,
        }
    }

    pub fn from_credentials(credentials: &PlatformAccountCredentials) -> Self {
        Self {
            exists: true,
            token_secret_ref: credentials.token_secret_ref.clone(),
            refresh_token_secret_ref: credentials.refresh_token_secret_ref.clone(),
            stream_key_secret_ref: credentials.stream_key_secret_ref.clone(),
            generation: credentials.write_generation,
        }
    }

    pub fn for_account(account: &UpsertPlatformAccount, generation: u64) -> Self {
        Self {
            exists: true,
            token_secret_ref: account.token_secret_ref.clone(),
            refresh_token_secret_ref: account.refresh_token_secret_ref.clone(),
            stream_key_secret_ref: account.stream_key_secret_ref.clone(),
            generation,
        }
    }

    pub fn secret_refs(&self) -> impl Iterator<Item = &str> {
        self.token_secret_ref
            .iter()
            .chain(self.refresh_token_secret_ref.iter())
            .chain(self.stream_key_secret_ref.iter())
            .map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformAccountCasOutcome {
    Applied(PlatformAccount),
    AlreadyApplied(PlatformAccount),
    Stale(PlatformAccountWriteExpectation),
}

/// A row left in `finalizing` by an interrupted background export.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingRecordingFinalization {
    pub session_id: String,
    pub output_path: Option<String>,
    pub ended_at: Option<String>,
    pub duration_ms: Option<i64>,
    pub diagnostics_json: String,
    pub keep_original_mkv: bool,
    /// An interrupted take being recovered: its MKV is kept whatever the
    /// keep-original setting says.
    pub interrupted_take: bool,
}

/// How long after its start an interrupted take is still recovered
/// automatically. Older failed rows keep the manual Export MP4 action, so the
/// first launch of this version never re-exports a whole history.
pub const INTERRUPTED_TAKE_RECOVERY_WINDOW: chrono::Duration = chrono::Duration::days(7);

/// A capture file smaller than this holds no media worth recovering (a start
/// that failed before the first cluster).
pub const INTERRUPTED_TAKE_MIN_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionFinalization {
    pub session_id: String,
    pub status: String,
    pub ended_at: Option<String>,
    pub mp4_path: Option<String>,
    pub duration_ms: Option<i64>,
    pub diagnostics_json: String,
    /// Authoritative MKV produced by the capture process. Recovery retains it
    /// until an identity-matched MP4 is committed to SQLite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_identity: Option<SessionFileIdentity>,
    /// Stable object identity captured from the same open MKV handle as
    /// `output_identity`. Source cleanup requires both identities so a copied
    /// same-content replacement is never mistaken for the original capture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_object_identity: Option<SessionFileObjectIdentity>,
    /// Same-directory private export path. It is journaled before FFmpeg starts
    /// so a crash never leaves an unexplained publication window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mp4_staging_path: Option<String>,
    /// Identity captured and synced before the no-replace publication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mp4_identity: Option<SessionFileIdentity>,
    /// Stable filesystem-object identity captured before FFmpeg writes any
    /// bytes. Unlike the content identity above, this survives truncation and
    /// lets recovery discard an interrupted partial export without trusting a
    /// path alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mp4_staging_object_identity: Option<SessionFileObjectIdentity>,
    /// Same-directory private name used for move-first verification of an
    /// interrupted MP4 staging file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mp4_staging_cleanup_path: Option<String>,
    /// Private same-filesystem directory that owns the FFmpeg output name.
    /// The directory exists before FFmpeg starts, while `mp4_staging_path`
    /// deliberately does not, so FFmpeg can retain `-n` no-overwrite safety.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mp4_staging_directory_path: Option<String>,
    /// Stable identity of the private staging directory. Recovery verifies
    /// this object before removing an interrupted or empty export workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mp4_staging_directory_object_identity: Option<SessionFileObjectIdentity>,
    /// Same-directory quarantine name for move-first verification of the
    /// private staging directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mp4_staging_directory_cleanup_path: Option<String>,
    #[serde(default)]
    pub remove_output_after_commit: bool,
    /// Private same-directory name used for move-first, verify-second MKV
    /// cleanup. Persisting it makes a crash or mismatch retryable without ever
    /// deleting by the original user-visible path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cleanup_path: Option<String>,
    /// Background finalization state (`finalizing` | `finalized` | `failed`).
    /// `None` leaves the column untouched (legacy inline finalization).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finalization_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finalization_error: Option<String>,
}

impl SessionFinalization {
    pub fn new(
        session_id: impl Into<String>,
        status: impl Into<String>,
        ended_at: Option<String>,
        mp4_path: Option<String>,
        duration_ms: Option<i64>,
        diagnostics: &DiagnosticStats,
    ) -> Result<Self> {
        Ok(Self {
            session_id: session_id.into(),
            status: status.into(),
            ended_at,
            mp4_path,
            duration_ms,
            diagnostics_json: serde_json::to_string(diagnostics)?,
            output_path: None,
            output_identity: None,
            output_object_identity: None,
            mp4_staging_path: None,
            mp4_identity: None,
            mp4_staging_object_identity: None,
            mp4_staging_cleanup_path: None,
            mp4_staging_directory_path: None,
            mp4_staging_directory_object_identity: None,
            mp4_staging_directory_cleanup_path: None,
            remove_output_after_commit: false,
            output_cleanup_path: None,
            finalization_state: None,
            finalization_error: None,
        })
    }

    /// Marks the row's background finalization state alongside the commit.
    pub fn with_finalization_state(
        mut self,
        state: impl Into<String>,
        error: Option<String>,
    ) -> Self {
        self.finalization_state = Some(state.into());
        self.finalization_error = error;
        self
    }

    pub fn with_media_ownership(
        mut self,
        output_path: Option<String>,
        output_identity: Option<SessionFileIdentity>,
        mp4_staging_path: Option<String>,
        mp4_identity: Option<SessionFileIdentity>,
        remove_output_after_commit: bool,
    ) -> Self {
        self.output_path = output_path;
        self.output_identity = output_identity;
        self.mp4_staging_path = mp4_staging_path;
        self.mp4_identity = mp4_identity;
        self.remove_output_after_commit = remove_output_after_commit;
        if remove_output_after_commit
            && self.output_cleanup_path.is_none()
            && let Some(output_path) = self.output_path.as_deref()
        {
            self.output_cleanup_path = Some(
                Path::new(output_path)
                    .with_file_name(format!(".videorc-finalize-cleanup-{}", Uuid::new_v4()))
                    .display()
                    .to_string(),
            );
        }
        self
    }

    pub fn with_output_file_object_identity(
        mut self,
        object_identity: SessionFileObjectIdentity,
    ) -> Self {
        self.output_object_identity = Some(object_identity);
        self
    }

    #[cfg(test)]
    pub fn with_mp4_staging_object_ownership(
        mut self,
        object_identity: SessionFileObjectIdentity,
        cleanup_path: String,
    ) -> Self {
        self.mp4_staging_object_identity = Some(object_identity);
        self.mp4_staging_cleanup_path = Some(cleanup_path);
        self
    }

    pub fn with_mp4_staging_file_object_identity(
        mut self,
        object_identity: SessionFileObjectIdentity,
    ) -> Self {
        self.mp4_staging_object_identity = Some(object_identity);
        self
    }

    pub fn with_mp4_staging_directory_ownership(
        mut self,
        directory_path: String,
        object_identity: SessionFileObjectIdentity,
        cleanup_path: String,
    ) -> Self {
        self.mp4_staging_directory_path = Some(directory_path);
        self.mp4_staging_directory_object_identity = Some(object_identity);
        self.mp4_staging_directory_cleanup_path = Some(cleanup_path);
        self
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SessionFinalizationRecoverySummary {
    pub recovered: usize,
    pub pending: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionFileOperation {
    pub id: String,
    pub kind: String,
    pub session_id: String,
    pub staging_path: String,
    pub final_path: String,
    pub created_at: String,
    staging_cleanup_path: Option<String>,
    staging_object_identity: Option<SessionFileObjectIdentity>,
    published_identity: Option<SessionFileIdentity>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SessionFileReconciliationSummary {
    pub published: usize,
    pub discarded: usize,
    pub pending: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LiveChatMessagesPage {
    pub messages: Vec<LiveChatMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// Exact totals require coverage from session creation. Older histories are
/// retained, but erased gift metadata and past identity conflicts cannot be
/// reconstructed. Never turn their capped recent rows into a session total.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "status",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SessionChatTotals {
    Available {
        #[serde(deserialize_with = "deserialize_chat_identifier")]
        session_id: String,
        #[serde(deserialize_with = "deserialize_chat_total")]
        revision: u64,
        #[serde(deserialize_with = "deserialize_chat_total")]
        message_count: u64,
        #[serde(deserialize_with = "deserialize_chat_total")]
        chatters: u64,
        #[serde(deserialize_with = "deserialize_chat_platforms")]
        platforms: Vec<StreamPlatform>,
        #[serde(deserialize_with = "deserialize_chat_total")]
        follows: u64,
        #[serde(deserialize_with = "deserialize_chat_total")]
        supporters: u64,
        #[serde(deserialize_with = "deserialize_chat_total")]
        bits: u64,
        #[serde(deserialize_with = "deserialize_chat_tips")]
        tips: Vec<SessionChatTipTotal>,
        #[serde(deserialize_with = "deserialize_chat_total")]
        raids: u64,
    },
    LegacyUnavailable {
        #[serde(deserialize_with = "deserialize_chat_identifier")]
        session_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionChatTipTotal {
    #[serde(deserialize_with = "deserialize_chat_currency")]
    pub currency: String,
    #[serde(deserialize_with = "deserialize_chat_total")]
    pub amount_micros: u64,
}

fn deserialize_chat_total<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<u64, D::Error> {
    let value = u64::deserialize(deserializer)?;
    if value > MAX_CHAT_TOTAL {
        return Err(serde::de::Error::custom("unsafe chat total"));
    }
    Ok(value)
}

fn deserialize_chat_currency<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    if value.encode_utf16().count() > 64 {
        return Err(serde::de::Error::custom("unbounded chat currency"));
    }
    Ok(value)
}

fn deserialize_chat_platforms<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Vec<StreamPlatform>, D::Error> {
    let value = Vec::<StreamPlatform>::deserialize(deserializer)?;
    let mut seen = HashSet::new();
    if value.len() > 7
        || value
            .iter()
            .any(|platform| !seen.insert(stream_platform_id(*platform)))
    {
        return Err(serde::de::Error::custom(
            "unbounded or repeated chat platforms",
        ));
    }
    Ok(value)
}

fn deserialize_chat_tips<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Vec<SessionChatTipTotal>, D::Error> {
    let value = Vec::<SessionChatTipTotal>::deserialize(deserializer)?;
    let mut seen = HashSet::new();
    if value.len() > MAX_CHAT_CURRENCIES || value.iter().any(|tip| !seen.insert(&tip.currency)) {
        return Err(serde::de::Error::custom(
            "unbounded or repeated chat currencies",
        ));
    }
    Ok(value)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionChatTotalsParams {
    #[serde(deserialize_with = "deserialize_chat_identifier")]
    pub session_id: String,
}

fn deserialize_chat_identifier<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    if value.is_empty() || value.encode_utf16().count() > 4096 {
        return Err(serde::de::Error::custom("invalid chat session identifier"));
    }
    Ok(value)
}

impl SessionChatTotals {
    pub fn empty(session_id: &str) -> Self {
        Self::Available {
            session_id: session_id.to_string(),
            revision: 0,
            message_count: 0,
            chatters: 0,
            platforms: Vec::new(),
            follows: 0,
            supporters: 0,
            bits: 0,
            tips: Vec::new(),
            raids: 0,
        }
    }
}

/// This ledger keeps only accounting facts. Deletion clears active monetary
/// and chatter contributions, while known gift-group ownership survives so
/// deleted parents cannot promote their children. No deleted text, fragments,
/// recipient names or paid detail payloads are retained here.
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct ChatContribution {
    chatter: Option<String>,
    follows: i64,
    supporters: i64,
    bits: i64,
    currency: Option<String>,
    amount_micros: i64,
    raids: i64,
    gift_group: Option<String>,
    gift_parent: bool,
    gift_child: bool,
}

/// `app_settings` key: when YouTube was last disconnected. Written with the
/// account's removal, read by [`Database::youtube_numbers_allowed`].
const YOUTUBE_DISCONNECTED_AT: &str = "youtubeDisconnectedAt";

const MAX_CHAT_TOTAL: u64 = 9_007_199_254_740_991;
const MAX_CHAT_CURRENCIES: usize = 256;

#[derive(Debug, thiserror::Error)]
#[error("Live chat message identity belongs to a different persisted owner.")]
pub(crate) struct ConflictingLiveChatIdentity;

#[derive(Debug, thiserror::Error)]
#[error("Live chat message {message_id} references missing session {session_id}.")]
pub(crate) struct MissingLiveChatSession {
    message_id: String,
    session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PendingSessionDeletion {
    pub operation_id: String,
    pub session_id: String,
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct SessionDeletionPathRecord {
    #[serde(alias = "path")]
    original_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quarantine_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity: Option<SessionFileIdentity>,
    /// Stable identity of the exact filesystem object hidden for deletion.
    /// Legacy tombstones omit this field and therefore fail closed for every
    /// path that still exists instead of relying on sampled bytes alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    object_identity: Option<SessionFileObjectIdentity>,
}

#[derive(Debug)]
enum SessionDeletionPreparation {
    Existing {
        operation_id: String,
    },
    New {
        operation_id: String,
        session_id: String,
        status: String,
        mp4_path: Option<String>,
        output_path: Option<String>,
        path_records: Vec<SessionDeletionPathRecord>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionFileIdentity {
    len: u64,
    modified_unix_nanos: Option<i64>,
    sample_sha256: String,
}

impl SessionFileIdentity {
    /// Compare the durable byte evidence that survives a same-object rename.
    /// Timestamps remain part of strict identity equality for legacy records
    /// that do not carry an exact filesystem object identity.
    pub(crate) fn same_sampled_bytes(&self, other: &Self) -> bool {
        self.len == other.len && self.sample_sha256 == other.sample_sha256
    }
}

/// Identity of one filesystem object. It is recorded while the creating handle
/// is still open and remains stable across writes and same-filesystem renames.
/// On platforms where creation time is stable across renames, it distinguishes
/// a newly-created replacement that reuses a filesystem object ID.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionFileObjectIdentity {
    volume_id: u64,
    file_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    created_unix_nanos: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SessionFileBoundIdentity {
    pub content_identity: SessionFileIdentity,
    pub object_identity: SessionFileObjectIdentity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionMediaPathState {
    Present,
    Missing,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DeletionPathState {
    Missing,
    Ready(String),
    Blocked(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionDeletionCompletion {
    pub session_id: String,
    pub deleted: bool,
    pub pending_paths: Vec<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SessionDeletionReconciliationSummary {
    pub completed: usize,
    pub pending: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CaptionPrivateArtifactRecord {
    pub id: String,
    pub kind: String,
    pub path: String,
    pub owner_token: String,
    pub published_path: Option<String>,
    pub object_identity: Option<SessionFileObjectIdentity>,
}

fn parse_session_deletion_path_records(value: &str) -> Result<Vec<SessionDeletionPathRecord>> {
    let entries: Vec<serde_json::Value> = serde_json::from_str(value)?;
    entries
        .into_iter()
        .map(|entry| match entry {
            serde_json::Value::String(path) => Ok(SessionDeletionPathRecord {
                original_path: path,
                quarantine_path: None,
                // Legacy tombstones did not capture identity. Existing files
                // are therefore blocked rather than guessed safe to Trash.
                identity: None,
                object_identity: None,
            }),
            entry => serde_json::from_value(entry).map_err(Into::into),
        })
        .collect()
}

fn pending_session_deletion_from_records(
    operation_id: String,
    session_id: String,
    records: Vec<SessionDeletionPathRecord>,
) -> Result<PendingSessionDeletion> {
    let mut paths = Vec::new();
    let mut blocked_paths = Vec::new();
    for record in records {
        match deletion_path_state(&record)? {
            DeletionPathState::Missing => {
                remove_empty_session_deletion_quarantine_directory(&record)
            }
            DeletionPathState::Ready(path) => paths.push(path),
            DeletionPathState::Blocked(path) => blocked_paths.push(path),
        }
    }
    Ok(PendingSessionDeletion {
        operation_id,
        session_id,
        paths,
        blocked_paths,
    })
}

pub(crate) fn capture_session_file_content_identity_from_file(
    file: &mut File,
    path: &Path,
) -> Result<SessionFileIdentity> {
    const SAMPLE_BYTES: u64 = 64 * 1024;
    let metadata = file
        .metadata()
        .with_context(|| format!("Could not inspect session file {}", path.display()))?;
    if !metadata.is_file() {
        bail!(
            "Session media path {} is not a regular file.",
            path.display()
        );
    }
    let len = metadata.len();
    let modified_unix_nanos = metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map(|duration| i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX));
    let mut hasher = Sha256::new();
    hasher.update(len.to_le_bytes());
    file.seek(SeekFrom::Start(0))
        .with_context(|| format!("Could not seek session file {}", path.display()))?;
    let mut first = vec![0_u8; usize::try_from(len.min(SAMPLE_BYTES)).unwrap_or(0)];
    file.read_exact(&mut first)
        .with_context(|| format!("Could not sample session file {}", path.display()))?;
    hasher.update(&first);
    if len > SAMPLE_BYTES {
        file.seek(SeekFrom::Start(len.saturating_sub(SAMPLE_BYTES)))
            .with_context(|| format!("Could not seek session file {}", path.display()))?;
        let mut last = vec![0_u8; SAMPLE_BYTES as usize];
        file.read_exact(&mut last)
            .with_context(|| format!("Could not sample session file {}", path.display()))?;
        hasher.update(&last);
    }
    Ok(SessionFileIdentity {
        len,
        modified_unix_nanos,
        sample_sha256: format!("{:x}", hasher.finalize()),
    })
}

pub(crate) fn capture_session_file_identity(path: &Path) -> Result<Option<SessionFileIdentity>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("Could not inspect session file {}", path.display()));
        }
    };
    capture_session_file_content_identity_from_file(&mut file, path).map(Some)
}

pub(crate) fn capture_session_file_object_identity_from_file(
    file: &File,
    path: &Path,
) -> Result<SessionFileObjectIdentity> {
    let metadata = file
        .metadata()
        .with_context(|| format!("Could not inspect session file {}", path.display()))?;
    if !metadata.is_file() {
        bail!(
            "Session media path {} is not a regular file.",
            path.display()
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(SessionFileObjectIdentity {
            volume_id: metadata.dev(),
            file_id: metadata.ino(),
            created_unix_nanos: metadata_created_unix_nanos(&metadata),
        })
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;

        windows_session_object_identity_from_handle(HANDLE(file.as_raw_handle()), path)
    }

    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = metadata;
        bail!(
            "Stable session file object identities are unsupported on this platform for {}",
            path.display()
        )
    }
}

#[cfg(target_os = "windows")]
fn windows_session_object_identity_from_handle(
    handle: windows::Win32::Foundation::HANDLE,
    path: &Path,
) -> Result<SessionFileObjectIdentity> {
    use std::mem::MaybeUninit;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let mut information = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
    unsafe { GetFileInformationByHandle(handle, information.as_mut_ptr()) }.with_context(|| {
        format!(
            "Windows could not read the stable filesystem identity for {}",
            path.display()
        )
    })?;
    let information = unsafe { information.assume_init() };
    let file_id =
        (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow);
    Ok(SessionFileObjectIdentity {
        volume_id: u64::from(information.dwVolumeSerialNumber),
        file_id,
        created_unix_nanos: None,
    })
}

#[cfg(target_os = "macos")]
fn metadata_created_unix_nanos(_metadata: &std::fs::Metadata) -> Option<i64> {
    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn metadata_created_unix_nanos(metadata: &std::fs::Metadata) -> Option<i64> {
    metadata
        .created()
        .ok()
        .and_then(|created| created.duration_since(UNIX_EPOCH).ok())
        .map(|duration| i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX))
}

pub(crate) fn capture_session_file_object_identity(
    path: &Path,
) -> Result<Option<SessionFileObjectIdentity>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("Could not inspect session file {}", path.display()));
        }
    };
    capture_session_file_object_identity_from_file(&file, path).map(Some)
}

pub(crate) fn capture_session_file_bound_identity(
    path: &Path,
) -> Result<Option<SessionFileBoundIdentity>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("Could not inspect session file {}", path.display()));
        }
    };
    let object_identity = capture_session_file_object_identity_from_file(&file, path)?;
    let content_identity = capture_session_file_content_identity_from_file(&mut file, path)?;
    Ok(Some(SessionFileBoundIdentity {
        content_identity,
        object_identity,
    }))
}

pub(crate) fn session_file_bound_identity_matches(
    actual: &SessionFileBoundIdentity,
    expected_content_identity: &SessionFileIdentity,
    expected_object_identity: Option<&SessionFileObjectIdentity>,
) -> bool {
    match expected_object_identity {
        Some(expected_object_identity) => {
            &actual.object_identity == expected_object_identity
                && actual
                    .content_identity
                    .same_sampled_bytes(expected_content_identity)
        }
        None => &actual.content_identity == expected_content_identity,
    }
}

/// Cheap list/bootstrap staleness check: exact filesystem object plus length
/// and modification time, without sampling media bytes. Full/sample hashing is
/// reserved for the capture-aware background worker.
pub(crate) fn session_file_quick_identity_matches(
    path: &Path,
    expected: &SessionFileBoundIdentity,
) -> Result<bool> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let metadata = file.metadata()?;
    let modified_unix_nanos = metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map(|duration| i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX));
    let object_identity = capture_session_file_object_identity_from_file(&file, path)?;
    Ok(object_identity == expected.object_identity
        && metadata.len() == expected.content_identity.len
        && modified_unix_nanos == expected.content_identity.modified_unix_nanos)
}

/// Classify a managed media path without treating every I/O error as deletion.
/// In particular, permission failures and unavailable volumes must not cause
/// Library metadata to be retired.
pub(crate) fn session_media_path_state(path: &Path) -> SessionMediaPathState {
    match File::open(path) {
        Ok(file) => match file.metadata() {
            Ok(metadata) if metadata.is_file() => SessionMediaPathState::Present,
            Ok(_) => SessionMediaPathState::Missing,
            Err(_) => SessionMediaPathState::Unavailable,
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            SessionMediaPathState::Missing
        }
        Err(_) => SessionMediaPathState::Unavailable,
    }
}

pub(crate) fn capture_session_directory_object_identity(
    path: &Path,
) -> Result<Option<SessionFileObjectIdentity>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let directory = match File::open(path) {
            Ok(directory) => directory,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("Could not open session directory {}", path.display())
                });
            }
        };
        let metadata = directory
            .metadata()
            .with_context(|| format!("Could not inspect session directory {}", path.display()))?;
        if !metadata.is_dir() {
            bail!(
                "Session staging directory {} is not a directory.",
                path.display()
            );
        }
        Ok(Some(SessionFileObjectIdentity {
            volume_id: metadata.dev(),
            file_id: metadata.ino(),
            created_unix_nanos: metadata_created_unix_nanos(&metadata),
        }))
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        use windows::core::PCWSTR;

        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("Could not inspect session directory {}", path.display())
                });
            }
        };
        if !metadata.is_dir() {
            bail!(
                "Session staging directory {} is not a directory.",
                path.display()
            );
        }
        let path_wide = crate::atomic_file::windows_verbatim_path(path)?;
        let raw_handle = unsafe {
            CreateFileW(
                PCWSTR(path_wide.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
        }
        .with_context(|| format!("Could not open session directory {}", path.display()))?;
        let owned_handle = unsafe {
            OwnedHandle::from_raw_handle(raw_handle.0 as std::os::windows::io::RawHandle)
        };
        windows_session_object_identity_from_handle(HANDLE(owned_handle.as_raw_handle()), path)
            .map(Some)
    }

    #[cfg(not(any(unix, target_os = "windows")))]
    {
        bail!(
            "Stable session directory identities are unsupported on this platform for {}",
            path.display()
        )
    }
}

fn move_session_file_to_cleanup(source: &Path, cleanup: &Path) -> Result<bool> {
    if source == cleanup {
        bail!(
            "Session staging and cleanup paths must differ: {}",
            source.display()
        );
    }
    let source_exists = source
        .try_exists()
        .with_context(|| format!("Could not inspect session staging {}", source.display()))?;
    let cleanup_exists = cleanup
        .try_exists()
        .with_context(|| format!("Could not inspect session cleanup {}", cleanup.display()))?;
    if source_exists && cleanup_exists {
        bail!(
            "Both session staging {} and private cleanup {} exist; refusing ambiguous cleanup.",
            source.display(),
            cleanup.display()
        );
    }
    if cleanup_exists {
        return Ok(true);
    }
    if !source_exists {
        return Ok(false);
    }
    crate::session_ops::rename_session_file_no_replace(source, cleanup).with_context(|| {
        format!(
            "Could not quarantine session staging {} at {}",
            source.display(),
            cleanup.display()
        )
    })?;
    crate::session_ops::sync_session_file_parent(cleanup)?;
    Ok(true)
}

fn restore_session_file_from_cleanup(source: &Path, cleanup: &Path) -> Result<()> {
    crate::session_ops::rename_session_file_no_replace(cleanup, source).with_context(|| {
        format!(
            "Session cleanup found a replacement at {}; it was retained at {} because the original path could not be restored without replacement",
            cleanup.display(),
            source.display()
        )
    })?;
    crate::session_ops::sync_session_file_parent(source)?;
    Ok(())
}

/// Move first, then verify the stable object and/or completed bytes before
/// deleting. The private cleanup name is persisted before the source can be
/// created, making a crash between rename and unlink retryable.
fn cleanup_identity_bound_session_file(
    source: &Path,
    cleanup: &Path,
    expected_object_identity: Option<&SessionFileObjectIdentity>,
    expected_content_identity: Option<&SessionFileIdentity>,
) -> Result<bool> {
    if expected_object_identity.is_none() && expected_content_identity.is_none() {
        bail!(
            "Session file {} has no durable identity; refusing path-only cleanup.",
            source.display()
        );
    }
    if !move_session_file_to_cleanup(source, cleanup)? {
        return Ok(false);
    }

    let identity_matches = match (expected_object_identity, expected_content_identity) {
        (Some(expected_object), Some(expected_content)) => {
            capture_session_file_bound_identity(cleanup)?.is_some_and(|actual| {
                session_file_bound_identity_matches(
                    &actual,
                    expected_content,
                    Some(expected_object),
                )
            })
        }
        (Some(expected), None) => {
            capture_session_file_object_identity(cleanup)?.as_ref() == Some(expected)
        }
        (None, Some(expected)) => {
            capture_session_file_identity(cleanup)?.as_ref() == Some(expected)
        }
        (None, None) => unreachable!("identity authority was checked before cleanup"),
    };
    if !identity_matches {
        restore_session_file_from_cleanup(source, cleanup)?;
        bail!(
            "Session staging {} changed before cleanup; the replacement was retained.",
            source.display()
        );
    }

    std::fs::remove_file(cleanup).with_context(|| {
        format!(
            "Could not remove verified session file {}",
            cleanup.display()
        )
    })?;
    crate::session_ops::sync_session_file_parent(cleanup)?;
    Ok(true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdentityBoundDirectoryCleanup {
    Missing,
    Removed,
    RetainedReplacement,
}

/// Move the private directory out of its active name, verify the stable object
/// identity, then remove the entire workspace. An identity mismatch is not an
/// error: the unrelated replacement is restored and deliberately retained.
fn cleanup_identity_bound_session_directory(
    source: &Path,
    cleanup: &Path,
    expected_object_identity: &SessionFileObjectIdentity,
) -> Result<IdentityBoundDirectoryCleanup> {
    if !move_session_file_to_cleanup(source, cleanup)? {
        return Ok(IdentityBoundDirectoryCleanup::Missing);
    }

    if capture_session_directory_object_identity(cleanup)?.as_ref()
        != Some(expected_object_identity)
    {
        restore_session_file_from_cleanup(source, cleanup)?;
        return Ok(IdentityBoundDirectoryCleanup::RetainedReplacement);
    }

    std::fs::remove_dir_all(cleanup).with_context(|| {
        format!(
            "Could not remove verified session staging directory {}",
            cleanup.display()
        )
    })?;
    crate::session_ops::sync_session_file_parent(cleanup)?;
    Ok(IdentityBoundDirectoryCleanup::Removed)
}

#[cfg(test)]
pub(crate) fn cleanup_session_mp4_staging_directory(
    source: &Path,
    cleanup: &Path,
    expected_object_identity: &SessionFileObjectIdentity,
) -> Result<()> {
    let _ = cleanup_identity_bound_session_directory(source, cleanup, expected_object_identity)?;
    Ok(())
}

struct SessionMp4ValidationWorkspace {
    directory_path: PathBuf,
    staging_path: PathBuf,
    cleanup_path: PathBuf,
    directory_identity: SessionFileObjectIdentity,
}

fn prepare_session_mp4_validation_workspace(
    published_path: &Path,
) -> Result<SessionMp4ValidationWorkspace> {
    let parent = published_path.parent().with_context(|| {
        format!(
            "Published MP4 {} does not have a parent directory",
            published_path.display()
        )
    })?;
    let id = Uuid::new_v4();
    let directory_path = parent.join(format!(".videorc-recovery-validation-{id}.partial"));
    let cleanup_path = parent.join(format!(".videorc-recovery-validation-{id}.cleanup"));
    let staging_path = directory_path.join("export.mp4");
    #[cfg(unix)]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(not(unix))]
    let builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&directory_path).with_context(|| {
        format!(
            "Could not create private MP4 recovery workspace {}",
            directory_path.display()
        )
    })?;
    let prepared = (|| -> Result<SessionMp4ValidationWorkspace> {
        crate::session_ops::sync_session_file_parent(&directory_path)?;
        crate::session_ops::sync_session_file_parent(&staging_path)?;
        let directory_identity = capture_session_directory_object_identity(&directory_path)?
            .with_context(|| {
                format!(
                    "MP4 recovery workspace {} disappeared after creation",
                    directory_path.display()
                )
            })?;
        if staging_path.try_exists()? {
            bail!(
                "Private MP4 recovery staging {} unexpectedly exists",
                staging_path.display()
            );
        }
        Ok(SessionMp4ValidationWorkspace {
            directory_path: directory_path.clone(),
            staging_path,
            cleanup_path,
            directory_identity,
        })
    })();
    if prepared.is_err() {
        // Nothing owned has been written yet. `remove_dir` deliberately leaves
        // any unexpected child rather than deleting unrelated bytes.
        let _ = std::fs::remove_dir(&directory_path);
        let _ = crate::session_ops::sync_session_file_parent(&directory_path);
    }
    prepared
}

/// An identity-less operation can exist only in the tiny interval between
/// create-new and binding the open handle. It may be moved out of the managed
/// staging name, but is never adopted or deleted by path alone.
fn quarantine_unbound_session_file(source: &Path, cleanup: &Path) -> Result<bool> {
    move_session_file_to_cleanup(source, cleanup)
}

fn session_file_operation_from_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<SessionFileOperation> {
    fn identity_from_column<T: for<'de> Deserialize<'de>>(
        row: &rusqlite::Row<'_>,
        index: usize,
    ) -> rusqlite::Result<Option<T>> {
        row.get::<_, Option<String>>(index)?
            .map(|value| serde_json::from_str(&value))
            .transpose()
            .map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    index,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
    }

    Ok(SessionFileOperation {
        id: row.get(0)?,
        kind: row.get(1)?,
        session_id: row.get(2)?,
        staging_path: row.get(3)?,
        final_path: row.get(4)?,
        created_at: row.get(5)?,
        staging_cleanup_path: row.get(6)?,
        staging_object_identity: identity_from_column(row, 7)?,
        published_identity: identity_from_column(row, 8)?,
    })
}

fn deletion_path_state(record: &SessionDeletionPathRecord) -> Result<DeletionPathState> {
    let original_path = Path::new(&record.original_path);
    let Some(quarantine_path) = record.quarantine_path.as_deref().map(Path::new) else {
        // Legacy tombstones cannot close the backend-check/Electron-use gap.
        // Missing is complete; any existing path remains blocked for an
        // explicit migration rather than being sent to Trash unsafely.
        return Ok(match capture_session_file_identity(original_path)? {
            None => DeletionPathState::Missing,
            Some(_) => DeletionPathState::Blocked(record.original_path.clone()),
        });
    };
    let (Some(expected), Some(expected_object_identity)) =
        (record.identity.as_ref(), record.object_identity.as_ref())
    else {
        // Structured tombstones written before stable object identities were
        // introduced have the same authority as legacy string tombstones: an
        // existing path is retained for explicit resolution, never trashed by
        // sampled content alone.
        return Ok(
            match capture_session_file_bound_identity(quarantine_path)? {
                Some(_) => DeletionPathState::Blocked(quarantine_path.display().to_string()),
                None => match capture_session_file_bound_identity(original_path)? {
                    Some(_) => DeletionPathState::Blocked(record.original_path.clone()),
                    None => DeletionPathState::Missing,
                },
            },
        );
    };

    match capture_session_file_bound_identity(quarantine_path)? {
        Some(actual)
            if session_file_bound_identity_matches(
                &actual,
                expected,
                Some(expected_object_identity),
            ) =>
        {
            return Ok(DeletionPathState::Ready(
                quarantine_path.display().to_string(),
            ));
        }
        Some(_) => {
            return match crate::session_ops::rename_session_file_no_replace(
                quarantine_path,
                original_path,
            ) {
                Ok(()) => {
                    crate::session_ops::sync_session_file_parent(original_path)?;
                    Ok(DeletionPathState::Missing)
                }
                Err(_) => Ok(DeletionPathState::Blocked(
                    quarantine_path.display().to_string(),
                )),
            };
        }
        None => {}
    }

    match std::fs::symlink_metadata(original_path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DeletionPathState::Missing);
        }
        _ => {}
    }
    if !ensure_session_deletion_quarantine_directory(original_path, quarantine_path)? {
        return Ok(DeletionPathState::Blocked(record.original_path.clone()));
    }

    // Move first, verify second. Checking the original path and then renaming
    // it lets a replacement race into the checked name and be sent to Trash.
    match crate::session_ops::rename_session_file_no_replace(original_path, quarantine_path) {
        Ok(()) => {
            crate::session_ops::sync_session_file_parent(original_path)?;
            crate::session_ops::sync_session_file_parent(quarantine_path)?;
            match capture_session_file_bound_identity(quarantine_path)? {
                Some(actual)
                    if session_file_bound_identity_matches(
                        &actual,
                        expected,
                        Some(expected_object_identity),
                    ) =>
                {
                    Ok(DeletionPathState::Ready(
                        quarantine_path.display().to_string(),
                    ))
                }
                Some(_) => {
                    match crate::session_ops::rename_session_file_no_replace(
                        quarantine_path,
                        original_path,
                    ) {
                        Ok(()) => {
                            crate::session_ops::sync_session_file_parent(original_path)?;
                            Ok(DeletionPathState::Missing)
                        }
                        Err(_) => Ok(DeletionPathState::Blocked(
                            quarantine_path.display().to_string(),
                        )),
                    }
                }
                None => Ok(DeletionPathState::Missing),
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(DeletionPathState::Missing)
        }
        Err(error)
            if error.kind() == std::io::ErrorKind::AlreadyExists
                || matches!(error.raw_os_error(), Some(17 | 80 | 183)) =>
        {
            match capture_session_file_bound_identity(quarantine_path)? {
                Some(actual)
                    if session_file_bound_identity_matches(
                        &actual,
                        expected,
                        Some(expected_object_identity),
                    ) =>
                {
                    Ok(DeletionPathState::Ready(
                        quarantine_path.display().to_string(),
                    ))
                }
                Some(_) => Ok(DeletionPathState::Blocked(
                    quarantine_path.display().to_string(),
                )),
                None => Err(error).with_context(|| {
                    format!(
                        "Could not quarantine session file {}",
                        original_path.display()
                    )
                }),
            }
        }
        Err(error) => Err(error).with_context(|| {
            format!(
                "Could not quarantine session file {}",
                original_path.display()
            )
        }),
    }
}

const SESSION_DELETION_QUARANTINE_PREFIX: &str = ".videorc-trash-";

/// The quarantine keeps the recording's own file name inside a private hidden
/// folder beside it, so the system Trash (and Restore/Put Back) shows the real
/// `videorc-session-….mp4` instead of a nameless hidden file.
fn session_deletion_quarantine_path(
    original_path: &Path,
    operation_id: &str,
    index: usize,
) -> PathBuf {
    let directory = original_path.with_file_name(format!(
        "{SESSION_DELETION_QUARANTINE_PREFIX}{operation_id}-{index}"
    ));
    match original_path.file_name() {
        Some(name) => directory.join(name),
        None => directory,
    }
}

/// The private quarantine folder of a current-format record, `None` for a
/// legacy tombstone whose quarantine is a hidden file beside the original.
fn session_deletion_quarantine_directory<'a>(
    original_path: &Path,
    quarantine_path: &'a Path,
) -> Option<&'a Path> {
    let directory = quarantine_path.parent()?;
    let is_private = directory
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(SESSION_DELETION_QUARANTINE_PREFIX));
    (is_private && directory.parent() == original_path.parent()).then_some(directory)
}

/// Creates the private quarantine folder before the move. `false` means the
/// name is taken by a link, so the file stays where it is instead of
/// following it out of the recordings folder. A plain file at the name is an
/// error, so the deletion stays retryable: Unix already fails opening the
/// quarantine path under it (`ENOTDIR`), but Windows reports that as not
/// found and reaches this check.
fn ensure_session_deletion_quarantine_directory(
    original_path: &Path,
    quarantine_path: &Path,
) -> Result<bool> {
    let Some(directory) = session_deletion_quarantine_directory(original_path, quarantine_path)
    else {
        return Ok(true);
    };
    match std::fs::create_dir(directory) {
        Ok(()) => crate::session_ops::sync_session_file_parent(directory)?,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            return Err(error).with_context(|| {
                format!(
                    "Could not create deletion quarantine {}",
                    directory.display()
                )
            });
        }
    }
    let file_type = std::fs::symlink_metadata(directory)
        .with_context(|| {
            format!(
                "Could not inspect deletion quarantine {}",
                directory.display()
            )
        })?
        .file_type();
    if file_type.is_file() {
        bail!(
            "Deletion quarantine {} is a file, not a folder",
            directory.display()
        );
    }
    Ok(file_type.is_dir())
}

/// Best effort: once its file is gone (trashed or renamed back), the empty
/// private quarantine folder goes too. A non-empty folder is left alone.
fn remove_empty_session_deletion_quarantine_directory(record: &SessionDeletionPathRecord) {
    let Some(quarantine_path) = record.quarantine_path.as_deref().map(Path::new) else {
        return;
    };
    if let Some(directory) =
        session_deletion_quarantine_directory(Path::new(&record.original_path), quarantine_path)
    {
        let _ = std::fs::remove_dir(directory);
    }
}

fn distinct_nonempty_paths<const N: usize>(paths: [Option<String>; N]) -> Vec<String> {
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .flatten()
        .filter(|path| !path.trim().is_empty())
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

#[cfg_attr(target_os = "windows", allow(unused_variables))]
fn sync_directory(directory: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(directory)
            .with_context(|| format!("Could not open {} for sync", directory.display()))?
            .sync_all()
            .with_context(|| format!("Could not sync {}", directory.display()))?;
    }
    // On Windows, publication uses filesystem APIs whose namespace updates are
    // durable with the file handle flush; std cannot open directories for
    // FlushFileBuffers portably.
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

/// Plan 191: journal in WAL mode. In SQLite's default rollback mode every
/// autocommit write creates, fsyncs and deletes a `-journal` file on top of
/// fsyncing the database, all while holding the one connection mutex every
/// other database user waits on. WAL appends each commit to `-wal` instead.
/// Durability is unchanged: `synchronous` stays at its default FULL, which
/// fsyncs the WAL on every commit. A filesystem that refuses WAL keeps the
/// rollback journal, which still works, so this never fails the open. Call it
/// right after opening, before `migrate()` and outside any transaction.
fn enable_write_ahead_log(conn: &Connection, path: &Path) {
    match conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0)) {
        Ok(mode) if mode.eq_ignore_ascii_case("wal") => {}
        Ok(mode) => tracing::warn!(
            path = %path.display(),
            journal_mode = %mode,
            "SQLite refused WAL journaling; keeping the rollback journal"
        ),
        Err(error) => tracing::warn!(
            path = %path.display(),
            "Could not switch SQLite to WAL journaling; keeping the rollback journal: {error}"
        ),
    }
}

impl Database {
    /// `step_ended` runs once the file is open and in WAL mode, before the
    /// schema, and around a rebuild of the file ([`compact`]): start-up steps
    /// of their own, so that on a slow disk none of them has to fit the
    /// supervisor's stall limit together with another.
    pub fn open_default(mut step_ended: impl FnMut(&'static str)) -> Result<Self> {
        let path = default_database_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("Could not create {}", parent.display()))?;
        }

        let conn = Connection::open(&path)
            .with_context(|| format!("Could not open SQLite database {}", path.display()))?;
        enable_write_ahead_log(&conn, &path);
        step_ended("database file");
        let database = Self {
            conn: Arc::new(Mutex::new(conn)),
            path,
            busy: BusyClock::of_process().clone(),
        };
        database.migrate_in_steps(&mut step_ended)?;
        if let Err(error) = database.recover_cloud_recording_library() {
            tracing::warn!("Cloud Library recovery deferred: {error}");
        }
        Ok(database)
    }

    #[cfg(test)]
    pub fn open_in_memory_for_tests() -> Self {
        let database = Self {
            conn: Arc::new(Mutex::new(Connection::open_in_memory().unwrap())),
            path: PathBuf::from(":memory:"),
            busy: Arc::default(),
        };
        database.migrate().unwrap();
        database
    }

    #[cfg(test)]
    pub fn open_file_for_tests(path: &Path) -> Self {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let conn = Connection::open(path).unwrap();
        enable_write_ahead_log(&conn, path);
        let database = Self {
            conn: Arc::new(Mutex::new(conn)),
            path: path.to_path_buf(),
            busy: Arc::default(),
        };
        database.migrate().unwrap();
        database
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    /// One key per opened database, shared by its clones. Tests run in one
    /// process on parallel threads, so a scratch path for an in-memory
    /// database keyed on the process id alone is shared by every test.
    pub fn instance_key(&self) -> usize {
        Arc::as_ptr(&self.conn) as usize
    }

    pub fn create_session(&self, session: &NewSession) -> Result<()> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        transaction.execute(
            "INSERT INTO sessions (
                id, title, started_at, status, mode, output_path, container, stream_preset,
                sources_json, layout_json, output_json
            ) VALUES (?1, ?2, ?3, 'running', ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                session.id,
                session.title,
                session.started_at,
                session.mode,
                session.output_path,
                session.container,
                session.stream_preset,
                serde_json::to_string(&session.sources)?,
                serde_json::to_string(&session.layout)?,
                session_output_json(&session.output)?,
            ],
        )?;
        transaction.execute(
            "INSERT INTO session_chat_totals (session_id, totals_json) VALUES (?1, ?2)",
            params![
                session.id,
                serde_json::to_string(&SessionChatTotals::empty(&session.id))?
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// A cloud show owns chat and a Library row, but never a local file.
    /// Idempotent across Go Live, status polling and resuming the same show.
    pub(crate) fn sync_cloud_show_session(
        &self,
        status: &crate::cloud_show::CloudStatus,
    ) -> Result<()> {
        let active = status
            .show
            .as_ref()
            .zip(status.room.as_ref())
            .filter(|(_, room)| {
                (room.live || status.recording.as_ref().is_some_and(|r| r.active))
                    && room.phase == crate::cloud_talk::CloudRoomPhase::Open
            });
        let now = Utc::now().to_rfc3339();
        // S16 owns interval identity; record-only history has no interval.
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        if let (Some(show), Some(interval)) = (status.show.as_ref(), status.live_interval.as_ref())
        {
            tx.execute("INSERT INTO cloud_live_intervals(id, show_id, requested_at, live_since, end_requested_at, ended_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(id) DO UPDATE SET
                live_since = COALESCE(cloud_live_intervals.live_since, excluded.live_since),
                end_requested_at = COALESCE(cloud_live_intervals.end_requested_at, excluded.end_requested_at),
                ended_at = COALESCE(cloud_live_intervals.ended_at, excluded.ended_at)",
                params![interval.id, show.id, interval.requested_at, interval.live_since, interval.end_requested_at, interval.ended_at])?;
        }
        tx.execute(
            "UPDATE sessions SET status = 'completed', ended_at = ?1,
             duration_ms = MAX(0, CAST((julianday(?1) - julianday(started_at)) * 86400000 AS INTEGER))
             WHERE mode IN ('cloud-stream', 'cloud-room') AND status = 'running' AND (?2 IS NULL OR id <> ?2)",
            params![now, active.map(|(show, _)| show.id.as_str())],
        )?;
        if let Some((show, room)) = active {
            let sources = SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: None,
                microphone_id: None,
                test_pattern: false,
            };
            let output = OutputSettings {
                record_enabled: status.recording.as_ref().is_some_and(|r| r.active),
                stream_enabled: room.live,
                output_directory: None,
                ffmpeg_path: None,
                keep_original_mkv: false,
                separate_source_recordings: None,
                video: crate::protocol::VideoSettings {
                    preset: crate::protocol::VideoPreset::StreamSafe1080p30,
                    width: 1920,
                    height: 1080,
                    fps: 30,
                    bitrate_kbps: 6000,
                },
                rtmp: crate::protocol::RtmpSettings {
                    preset: crate::protocol::RtmpPreset::Custom,
                    server_url: String::new(),
                    stream_key: String::new(),
                },
            };
            tx.execute(
                "INSERT INTO sessions (id, title, started_at, status, mode, stream_preset, sources_json, layout_json, output_json)
                 VALUES (?1, ?2, ?3, 'running', ?8, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET status = 'running', ended_at = NULL, duration_ms = NULL,
                 title = excluded.title, stream_preset = excluded.stream_preset,
                 mode = CASE WHEN sessions.mode = 'cloud-stream' THEN 'cloud-stream' ELSE excluded.mode END,
                 output_json = excluded.output_json
                 WHERE sessions.mode IN ('cloud-stream', 'cloud-room')",
                params![show.id, room.title.as_deref().filter(|title| !title.trim().is_empty()).unwrap_or("Talk show"),
                    room.live_since.as_deref().or_else(|| status.recording.as_ref().and_then(|r| r.since.as_deref())).unwrap_or(&now), room.platforms.join(", "),
                    serde_json::to_string(&sources)?, serde_json::to_string(&crate::protocol::default_layout_settings())?, session_output_json(&output)?, if room.live { "cloud-stream" } else { "cloud-room" }],
            )?;
            tx.execute("INSERT OR IGNORE INTO cloud_session_associations(session_id, show_id) VALUES (?1, ?1)", params![show.id])?;
            tx.execute("INSERT INTO session_chat_totals (session_id, totals_json) VALUES (?1, ?2) ON CONFLICT(session_id) DO NOTHING",
                params![show.id, serde_json::to_string(&SessionChatTotals::empty(&show.id))?])?;
        }
        tx.commit()?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn cloud_show_status_for_tests() -> crate::cloud_show::CloudStatus {
        let mut status = crate::cloud_show::CloudShowRuntime::default().status();
        status.show = Some(
            serde_json::from_value(serde_json::json!({
                "id": "sh_cloud_chat", "nodeId": "web", "resumable": false, "kind": "talk"
            }))
            .unwrap(),
        );
        status.room = Some(
            serde_json::from_value(serde_json::json!({
                "phase": "open", "doorOpen": false, "title": "Cloud Q&A", "platforms": ["youtube"],
                "declinedCount": 0, "stage": { "layout": "solo", "onStage": [] },
                "hostAway": false, "connected": true, "client": "idle", "returnEnabled": false,
                "stageSet": false, "live": true, "liveSince": "2026-11-16T12:00:00Z"
            }))
            .unwrap(),
        );
        status
    }

    /// Hides a benchmark session from every Library read (`library_hidden`)
    /// and tags it so leftovers from a crash can be swept at the next check.
    pub fn mark_session_performance_check(&self, session_id: &str) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE sessions
                SET library_hidden = 1, processing_kind = ?2, title = 'Performance check'
              WHERE id = ?1",
            params![session_id, PERFORMANCE_CHECK_PROCESSING_KIND],
        )?;
        Ok(())
    }

    /// Output paths of every benchmark row, then deletes the rows (session
    /// logs and health events cascade). The caller unlinks the files: they
    /// live in the app's own PerformanceChecks directory, never user media.
    pub fn take_performance_check_sessions(&self) -> Result<Vec<String>> {
        let conn = self.lock()?;
        let paths = {
            let mut statement = conn.prepare(
                "SELECT output_path FROM sessions
                  WHERE processing_kind = ?1 AND output_path IS NOT NULL",
            )?;
            statement
                .query_map(params![PERFORMANCE_CHECK_PROCESSING_KIND], |row| {
                    row.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        conn.execute(
            "DELETE FROM sessions WHERE processing_kind = ?1",
            params![PERFORMANCE_CHECK_PROCESSING_KIND],
        )?;
        Ok(paths)
    }

    /// Insert an imported session directly in its truthful terminal state.
    /// Imports already have a complete media file; exposing a transient
    /// `running` row would make a crash between create/finalize indistinguishable
    /// from an interrupted capture.
    pub fn create_completed_session(
        &self,
        session: &NewSession,
        ended_at: &str,
        mp4_path: Option<&str>,
        duration_ms: Option<i64>,
        file_size_bytes: Option<i64>,
    ) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO sessions (
                id, title, started_at, ended_at, status, mode, output_path, mp4_path,
                container, stream_preset, duration_ms, sources_json, layout_json,
                output_json, file_size_bytes
             ) VALUES (?1, ?2, ?3, ?4, 'completed', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                session.id,
                session.title,
                session.started_at,
                ended_at,
                session.mode,
                session.output_path,
                mp4_path,
                session.container,
                session.stream_preset,
                duration_ms,
                serde_json::to_string(&session.sources)?,
                serde_json::to_string(&session.layout)?,
                session_output_json(&session.output)?,
                file_size_bytes,
            ],
        )?;
        Ok(())
    }

    /// Fake chat is an explicit test/smoke transport. Give it a real session
    /// row so inbound comments and outbound operations exercise the same
    /// SQLite foreign-key/persistence path as production sessions.
    /// Whether the session row still exists (a deleted session takes its
    /// queued work with it, plan 225 D10).
    pub fn session_exists(&self, session_id: &str) -> Result<bool> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT 1 FROM sessions WHERE id = ?1",
                params![session_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn ensure_fake_live_chat_session(&self, session_id: &str) -> Result<()> {
        if self
            .lock()?
            .query_row(
                "SELECT 1 FROM sessions WHERE id = ?1",
                params![session_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            return Ok(());
        }
        self.create_session(&NewSession {
            id: session_id.to_string(),
            title: "Comments smoke session".to_string(),
            started_at: Utc::now().to_rfc3339(),
            mode: "stream".to_string(),
            output_path: None,
            container: None,
            stream_preset: Some("stream-safe-1080p30".to_string()),
            sources: SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: None,
                microphone_id: None,
                test_pattern: true,
            },
            layout: crate::protocol::default_layout_settings(),
            output: OutputSettings {
                record_enabled: false,
                stream_enabled: true,
                output_directory: None,
                ffmpeg_path: None,
                keep_original_mkv: false,
                separate_source_recordings: None,
                video: crate::protocol::VideoSettings {
                    preset: crate::protocol::VideoPreset::StreamSafe1080p30,
                    width: 1920,
                    height: 1080,
                    fps: 30,
                    bitrate_kbps: 6_000,
                },
                rtmp: crate::protocol::RtmpSettings {
                    preset: crate::protocol::RtmpPreset::Custom,
                    server_url: String::new(),
                    stream_key: String::new(),
                },
            },
        })
    }

    /// W50: a camera, screen, window or test pattern that joined a running
    /// voice take. The row then names what the take shows (the Library's
    /// Scene column and its picture), not only what it started with; its
    /// microphone and any source it already names stay, and once it has both a
    /// camera and a screen the layout it is labelled by is one that shows both.
    /// `joined_at_ms` is the file's own time of the first join, for the row's
    /// picture ([`Database::session_joined_at_ms`]).
    pub fn add_joined_session_sources(
        &self,
        session_id: &str,
        joined: &SourceSelection,
        layout: &LayoutSettings,
        joined_at_ms: u64,
    ) -> Result<()> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let sources_json: String = transaction.query_row(
            "SELECT sources_json FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        let recorded: SourceSelection = serde_json::from_str(&sources_json)?;
        let sources = SourceSelection {
            cameras: Vec::new(),
            screen_id: recorded.screen_id.or_else(|| joined.screen_id.clone()),
            window_id: recorded.window_id.or_else(|| joined.window_id.clone()),
            camera_id: recorded.camera_id.or_else(|| joined.camera_id.clone()),
            microphone_id: recorded.microphone_id,
            test_pattern: recorded.test_pattern || joined.test_pattern,
        };
        let mut layout = layout.clone();
        if sources.camera_id.is_some()
            && (sources.screen_id.is_some() || sources.window_id.is_some() || sources.test_pattern)
        {
            layout.layout_preset = preset_naming_both_sources(layout.layout_preset);
        }
        transaction.execute(
            "UPDATE sessions
             SET sources_json = ?2, layout_json = ?3,
                 sources_joined_at_ms = COALESCE(sources_joined_at_ms, ?4)
             WHERE id = ?1",
            params![
                session_id,
                serde_json::to_string(&sources)?,
                serde_json::to_string(&layout)?,
                i64::try_from(joined_at_ms).unwrap_or(i64::MAX),
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// When a camera or a screen first joined this voice take, in the file's
    /// own time. `None` for every other session, and for one recorded before
    /// the time was kept.
    pub fn session_joined_at_ms(&self, session_id: &str) -> Result<Option<i64>> {
        let conn = self.lock()?;
        let joined = conn
            .query_row(
                "SELECT sources_joined_at_ms FROM sessions WHERE id = ?1",
                params![session_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?;
        Ok(joined.flatten())
    }

    pub fn finish_session(
        &self,
        session_id: &str,
        status: &str,
        ended_at: Option<String>,
        mp4_path: Option<String>,
        duration_ms: Option<i64>,
    ) -> Result<()> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE sessions
             SET status = ?2,
                 ended_at = COALESCE(?3, ended_at),
                 mp4_path = COALESCE(?4, mp4_path),
                 duration_ms = COALESCE(?5, duration_ms)
             WHERE id = ?1",
            params![session_id, status, ended_at, mp4_path, duration_ms],
        )?;
        if updated != 1 {
            bail!(
                "Session {session_id} could not be finalized because its database row is missing."
            );
        }
        Ok(())
    }

    /// Commit terminal session metadata and diagnostics as one truthful unit.
    /// A media artifact is not reported as fully finalized unless exactly one
    /// session row received every terminal field.
    pub fn finalize_session_with_diagnostics(
        &self,
        finalization: &SessionFinalization,
    ) -> Result<()> {
        self.finalize_session_with_diagnostics_recovery(finalization, None)
    }

    fn finalize_session_with_diagnostics_recovery(
        &self,
        finalization: &SessionFinalization,
        clear_mp4_path_if_matches: Option<&str>,
    ) -> Result<()> {
        // Plan 200 C6: the stored size is the published MP4's, not the MKV's.
        // Stat before taking the connection (a slow volume never holds it).
        let published_mp4_size = finalization
            .mp4_path
            .as_deref()
            .filter(|path| clear_mp4_path_if_matches != Some(*path))
            .and_then(|path| std::fs::metadata(path).ok())
            .filter(|metadata| metadata.is_file())
            .map(|metadata| metadata.len() as i64);
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let updated = transaction.execute(
            "UPDATE sessions
             SET status = ?2,
                 ended_at = COALESCE(?3, ended_at),
                 mp4_path = CASE
                     WHEN ?7 IS NOT NULL AND mp4_path = ?7 THEN NULL
                     ELSE COALESCE(?4, mp4_path)
                 END,
                 duration_ms = COALESCE(?5, duration_ms),
                 diagnostics_json = CASE WHEN recording_role IN ('screen', 'camera')
                    THEN json_patch(COALESCE(diagnostics_json, '{}'), ?6) ELSE ?6 END,
                 finalization_state = COALESCE(?8, finalization_state),
                 finalization_error = CASE WHEN ?8 IS NULL THEN finalization_error ELSE ?9 END,
                 file_size_bytes = COALESCE(?10, file_size_bytes)
             WHERE id = ?1",
            params![
                finalization.session_id,
                finalization.status,
                finalization.ended_at,
                finalization.mp4_path,
                finalization.duration_ms,
                finalization.diagnostics_json,
                clear_mp4_path_if_matches,
                finalization.finalization_state,
                finalization.finalization_error,
                published_mp4_size,
            ],
        )?;
        if updated != 1 {
            bail!(
                "Session {} could not be finalized because its database row is missing.",
                finalization.session_id
            );
        }
        transaction.commit()?;
        Ok(())
    }

    /// Persist enough terminal metadata outside SQLite to retry after an I/O,
    /// lock, or corruption failure. The file is removed only after a later
    /// transactional database commit succeeds.
    pub fn persist_session_finalization_recovery(
        &self,
        finalization: &SessionFinalization,
    ) -> Result<PathBuf> {
        let directory = self.session_finalization_recovery_directory();
        std::fs::create_dir_all(&directory)
            .with_context(|| format!("Could not create {}", directory.display()))?;
        let safe_session_id: String = finalization
            .session_id
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                    character
                } else {
                    '_'
                }
            })
            .collect();
        let recovery_id = Uuid::new_v4();
        let path = directory.join(format!("{safe_session_id}-{recovery_id}.json"));
        let temporary_path = directory.join(format!(".{safe_session_id}-{recovery_id}.tmp"));
        let bytes = serde_json::to_vec_pretty(finalization)?;
        let mut temporary = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary_path)
            .with_context(|| format!("Could not create {}", temporary_path.display()))?;
        temporary
            .write_all(&bytes)
            .with_context(|| format!("Could not write {}", temporary_path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temporary_path, std::fs::Permissions::from_mode(0o600))?;
        }
        temporary
            .sync_all()
            .with_context(|| format!("Could not sync {}", temporary_path.display()))?;
        drop(temporary);
        crate::session_ops::rename_session_file_no_replace(&temporary_path, &path).with_context(
            || {
                format!(
                    "Could not atomically publish session recovery {}",
                    path.display()
                )
            },
        )?;
        sync_directory(&directory)?;
        Ok(path)
    }

    /// Atomically advance one write-ahead record (for example from
    /// pre-FFmpeg ownership to exact completed bytes) without a gap where
    /// neither intent is durable.
    pub fn replace_session_finalization_recovery(
        &self,
        path: &Path,
        finalization: &SessionFinalization,
    ) -> Result<()> {
        let directory = self.session_finalization_recovery_directory();
        if path.parent() != Some(directory.as_path()) {
            bail!(
                "Session recovery path {} is outside {}",
                path.display(),
                directory.display()
            );
        }
        let file_name = path
            .file_name()
            .and_then(|value| value.to_str())
            .context("Session recovery path has no UTF-8 file name")?;
        let temporary_path = directory.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));
        let bytes = serde_json::to_vec_pretty(finalization)?;
        let mut temporary = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary_path)
            .with_context(|| format!("Could not create {}", temporary_path.display()))?;
        temporary
            .write_all(&bytes)
            .with_context(|| format!("Could not write {}", temporary_path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temporary_path, std::fs::Permissions::from_mode(0o600))?;
        }
        temporary
            .sync_all()
            .with_context(|| format!("Could not sync {}", temporary_path.display()))?;
        drop(temporary);
        if let Err(error) = crate::atomic_file::replace_file(&temporary_path, path) {
            let _ = std::fs::remove_file(&temporary_path);
            return Err(error).with_context(|| {
                format!("Could not atomically update recovery {}", path.display())
            });
        }
        sync_directory(&directory)?;
        Ok(())
    }

    pub fn clear_session_finalization_recovery(&self, path: &Path) -> Result<()> {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(error).with_context(|| format!("Could not remove {}", path.display()));
            }
        }
        if let Some(directory) = path.parent() {
            sync_directory(directory)?;
        }
        Ok(())
    }

    pub fn cleanup_session_finalization_mp4_staging(
        &self,
        finalization: &SessionFinalization,
    ) -> Result<()> {
        if let Some(directory_path) = finalization
            .mp4_staging_directory_path
            .as_deref()
            .map(Path::new)
        {
            let cleanup_path = finalization
                .mp4_staging_directory_cleanup_path
                .as_deref()
                .map(Path::new)
                .context("MP4 staging directory is missing its durable cleanup path")?;
            if let Some(staging_path) = finalization.mp4_staging_path.as_deref().map(Path::new)
                && staging_path.parent() != Some(directory_path)
            {
                bail!(
                    "MP4 staging file {} is outside its owned directory {}",
                    staging_path.display(),
                    directory_path.display()
                );
            }
            let Some(expected_directory_identity) =
                finalization.mp4_staging_directory_object_identity.as_ref()
            else {
                // Planned records are durable before the directory exists or
                // has an identity. FFmpeg cannot start in this phase, so only
                // an empty directory is safe to remove by path. Any child is
                // unrelated/ambiguous and is deliberately retained.
                match std::fs::remove_dir(directory_path) {
                    Ok(()) => crate::session_ops::sync_session_file_parent(directory_path)?,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error)
                        if error.kind() == std::io::ErrorKind::DirectoryNotEmpty
                            || matches!(error.raw_os_error(), Some(39 | 145)) => {}
                    Err(error) => {
                        return Err(error).with_context(|| {
                            format!(
                                "Could not remove empty planned MP4 workspace {}",
                                directory_path.display()
                            )
                        });
                    }
                }
                return Ok(());
            };
            let _ = cleanup_identity_bound_session_directory(
                directory_path,
                cleanup_path,
                expected_directory_identity,
            )?;
            return Ok(());
        }

        let Some(staging_path) = finalization.mp4_staging_path.as_deref().map(Path::new) else {
            return Ok(());
        };
        let Some(expected_object_identity) = finalization.mp4_staging_object_identity.as_ref()
        else {
            // Legacy recovery intents cannot safely remove staging by path.
            return Ok(());
        };
        let cleanup_path = finalization
            .mp4_staging_cleanup_path
            .as_deref()
            .map(Path::new)
            .context("MP4 staging ownership is missing its durable cleanup path")?;
        cleanup_identity_bound_session_file(
            staging_path,
            cleanup_path,
            Some(expected_object_identity),
            finalization.mp4_identity.as_ref(),
        )?;
        Ok(())
    }

    /// Resolve only identity-bound media from a write-ahead finalization
    /// record. A path match alone is never enough: the user may have replaced
    /// either the private staging file or the published MP4 after a crash.
    fn resolve_session_finalization_media(
        &self,
        recovery_path: &Path,
        finalization: &SessionFinalization,
    ) -> Result<(SessionFinalization, Option<String>)> {
        let managed_intent = finalization.output_path.is_some()
            || finalization.mp4_staging_path.is_some()
            || finalization.mp4_identity.is_some();
        if !managed_intent {
            // Backward compatibility for recovery records written before media
            // identities were introduced. They retain the old DB-only replay
            // behavior and never perform source cleanup.
            return Ok((finalization.clone(), None));
        }

        let mut resolved = finalization.clone();
        let Some(expected_identity) = finalization.mp4_identity.as_ref() else {
            self.cleanup_session_finalization_mp4_staging(finalization)?;
            resolved.mp4_path = None;
            resolved.remove_output_after_commit = false;
            return Ok((resolved, None));
        };
        let Some(mp4_path) = finalization.mp4_path.as_deref() else {
            resolved.remove_output_after_commit = false;
            return Ok((resolved, None));
        };
        let mp4_path = PathBuf::from(mp4_path);
        let Some(initial_staging_path) =
            finalization.mp4_staging_path.as_deref().map(PathBuf::from)
        else {
            resolved.mp4_path = None;
            resolved.remove_output_after_commit = false;
            return Ok((resolved, finalization.mp4_path.clone()));
        };
        let mut staging_path = initial_staging_path;
        if let (Some(directory_path), Some(expected_directory_identity)) = (
            finalization
                .mp4_staging_directory_path
                .as_deref()
                .map(Path::new),
            finalization.mp4_staging_directory_object_identity.as_ref(),
        ) && capture_session_directory_object_identity(directory_path)?.as_ref()
            != Some(expected_directory_identity)
        {
            if !mp4_path
                .try_exists()
                .with_context(|| format!("Could not inspect MP4 {}", mp4_path.display()))?
            {
                // No candidate remains to validate. Preserve any unrelated
                // replacement workspace and fall back to the MKV.
                resolved.mp4_path = None;
                resolved.remove_output_after_commit = false;
                return Ok((resolved, finalization.mp4_path.clone()));
            }
            if let Some(cleanup_path) = finalization
                .mp4_staging_directory_cleanup_path
                .as_deref()
                .map(Path::new)
            {
                // A prior crash may have moved the owned empty workspace to
                // its cleanup name. Retire it before rebinding the journal;
                // mismatched replacements are restored and retained.
                let _ = cleanup_identity_bound_session_directory(
                    directory_path,
                    cleanup_path,
                    expected_directory_identity,
                )?;
            }
            let workspace = prepare_session_mp4_validation_workspace(&mp4_path)?;
            resolved.mp4_staging_path = Some(workspace.staging_path.display().to_string());
            resolved.mp4_staging_directory_path =
                Some(workspace.directory_path.display().to_string());
            resolved.mp4_staging_directory_object_identity =
                Some(workspace.directory_identity.clone());
            resolved.mp4_staging_directory_cleanup_path =
                Some(workspace.cleanup_path.display().to_string());
            if let Err(error) = self.replace_session_finalization_recovery(recovery_path, &resolved)
            {
                let _ = cleanup_identity_bound_session_directory(
                    &workspace.directory_path,
                    &workspace.cleanup_path,
                    &workspace.directory_identity,
                );
                return Err(error).context(
                    "Could not persist replacement MP4 validation workspace before publication",
                );
            }
            staging_path = workspace.staging_path;
        }
        let mut staged_from_published_path = false;
        if mp4_path
            .try_exists()
            .with_context(|| format!("Could not inspect MP4 {}", mp4_path.display()))?
        {
            if staging_path.try_exists().with_context(|| {
                format!("Could not inspect MP4 staging {}", staging_path.display())
            })? {
                // The publication intent is written before the no-replace
                // rename. If its candidate already existed, a crash in that
                // window leaves both paths. The candidate is unrelated by
                // construction; discard only the identity-owned workspace,
                // retain the MKV, and allow the recovery record to retire.
                self.cleanup_session_finalization_mp4_staging(finalization)?;
                resolved.mp4_path = None;
                resolved.remove_output_after_commit = false;
                resolved.mp4_staging_path = None;
                resolved.mp4_staging_object_identity = None;
                resolved.mp4_staging_cleanup_path = None;
                resolved.mp4_staging_directory_path = None;
                resolved.mp4_staging_directory_object_identity = None;
                resolved.mp4_staging_directory_cleanup_path = None;
                return Ok((resolved, None));
            }
            // Re-enter the private staging name before validation. This closes
            // the existing-final check/use gap just like first-time publish.
            crate::session_ops::rename_session_file_no_replace(&mp4_path, &staging_path)
                .with_context(|| {
                    format!(
                        "Could not move published MP4 {} back to private validation staging",
                        mp4_path.display()
                    )
                })?;
            crate::session_ops::sync_session_file_parent(&staging_path)?;
            staged_from_published_path = true;
        }
        // Move first, verify second. A pre-move identity check can race with a
        // staging replacement and publish the replacement as session media.
        match crate::session_ops::rename_session_file_no_replace(&staging_path, &mp4_path) {
            Ok(()) => {
                crate::session_ops::sync_session_file_parent(&mp4_path)?;
                let object_identity_matches = match finalization
                    .mp4_staging_object_identity
                    .as_ref()
                {
                    Some(expected) => {
                        capture_session_file_object_identity(&mp4_path)?.as_ref() == Some(expected)
                    }
                    None => true,
                };
                match capture_session_file_identity(&mp4_path)? {
                    Some(actual) if &actual == expected_identity && object_identity_matches => {
                        Ok((resolved, None))
                    }
                    Some(_) => {
                        if !staged_from_published_path
                            && crate::session_ops::rename_session_file_no_replace(
                                &mp4_path,
                                &staging_path,
                            )
                            .is_ok()
                        {
                            let _ = crate::session_ops::sync_session_file_parent(&staging_path);
                        }
                        resolved.mp4_path = None;
                        resolved.remove_output_after_commit = false;
                        Ok((resolved, finalization.mp4_path.clone()))
                    }
                    None => {
                        resolved.mp4_path = None;
                        resolved.remove_output_after_commit = false;
                        Ok((resolved, finalization.mp4_path.clone()))
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                resolved.mp4_path = None;
                resolved.remove_output_after_commit = false;
                Ok((resolved, finalization.mp4_path.clone()))
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::AlreadyExists
                    || matches!(error.raw_os_error(), Some(17 | 80 | 183)) =>
            {
                Err(error).with_context(|| {
                    format!(
                        "MP4 {} was replaced while private staging was being published; retained staging for recovery",
                        mp4_path.display()
                    )
                })
            }
            Err(error) => Err(error)
                .with_context(|| format!("Could not publish recovered MP4 {}", mp4_path.display())),
        }
    }

    /// Remove the original MKV only after SQLite owns the identity-matched MP4.
    /// Cleanup moves to a private persisted name first; a mismatched move is
    /// restored no-replace or retained for recovery, never deleted.
    pub fn cleanup_session_finalization_source(
        &self,
        finalization: &SessionFinalization,
    ) -> Result<()> {
        if !finalization.remove_output_after_commit || finalization.mp4_path.is_none() {
            return Ok(());
        }
        let Some(output_path) = finalization.output_path.as_deref().map(Path::new) else {
            return Ok(());
        };
        let cleanup_path = finalization
            .output_cleanup_path
            .as_deref()
            .map(Path::new)
            .context("Finalized MKV cleanup path was not persisted before cleanup")?;
        let (Some(expected_identity), Some(expected_object_identity)) = (
            finalization.output_identity.as_ref(),
            finalization.output_object_identity.as_ref(),
        ) else {
            // Legacy records never bound the MKV to a stable filesystem
            // object. Never delete from sampled bytes alone. If a prior
            // version already moved the MKV to its persisted cleanup name,
            // restore it no-replace so the retained recovery stays visible.
            let output_exists = output_path.try_exists().with_context(|| {
                format!("Could not inspect finalized MKV {}", output_path.display())
            })?;
            let cleanup_exists = cleanup_path.try_exists().with_context(|| {
                format!("Could not inspect cleanup path {}", cleanup_path.display())
            })?;
            if output_exists && cleanup_exists {
                bail!(
                    "Legacy finalized MKV exists at both {} and {}; refusing ambiguous recovery.",
                    output_path.display(),
                    cleanup_path.display()
                );
            }
            if cleanup_exists {
                restore_session_file_from_cleanup(output_path, cleanup_path)?;
            }
            return Ok(());
        };

        // Move first, verify second. Checking and then removing `output_path`
        // can delete a replacement raced into that name. The cleanup path is
        // private, same-directory, unguessable, and persisted in new intents.
        if !cleanup_path
            .try_exists()
            .with_context(|| format!("Could not inspect cleanup path {}", cleanup_path.display()))?
        {
            match crate::session_ops::rename_session_file_no_replace(output_path, cleanup_path) {
                Ok(()) => crate::session_ops::sync_session_file_parent(cleanup_path)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error)
                    if error.kind() == std::io::ErrorKind::AlreadyExists
                        || matches!(error.raw_os_error(), Some(17 | 80 | 183)) => {}
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!(
                            "Could not quarantine finalized MKV {}",
                            output_path.display()
                        )
                    });
                }
            }
        }

        match capture_session_file_bound_identity(cleanup_path)? {
            Some(actual)
                if session_file_bound_identity_matches(
                    &actual,
                    expected_identity,
                    Some(expected_object_identity),
                ) =>
            {
                std::fs::remove_file(cleanup_path).with_context(|| {
                    format!(
                        "Could not remove verified finalized MKV {}",
                        cleanup_path.display()
                    )
                })?;
                if let Some(parent) = cleanup_path.parent() {
                    sync_directory(parent)?;
                }
            }
            Some(_) => {
                crate::session_ops::rename_session_file_no_replace(cleanup_path, output_path)
                    .with_context(|| {
                        format!(
                            "Finalized MKV cleanup found a replacement at {}; it was retained at {} because the original path could not be restored without replacement",
                            cleanup_path.display(),
                            output_path.display()
                        )
                    })?;
                crate::session_ops::sync_session_file_parent(output_path)?;
            }
            None => {}
        }
        Ok(())
    }

    fn persist_missing_session_finalization_cleanup_path(
        &self,
        recovery_path: &Path,
        finalization: &SessionFinalization,
    ) -> Result<SessionFinalization> {
        if !finalization.remove_output_after_commit
            || finalization.mp4_path.is_none()
            || finalization.output_identity.is_none()
            || finalization.output_cleanup_path.is_some()
        {
            return Ok(finalization.clone());
        }
        let Some(output_path) = finalization.output_path.as_deref().map(Path::new) else {
            return Ok(finalization.clone());
        };
        let mut updated = finalization.clone();
        updated.output_cleanup_path = Some(
            output_path
                .with_file_name(format!(".videorc-finalize-cleanup-{}", Uuid::new_v4()))
                .display()
                .to_string(),
        );
        // This replacement is the write-ahead edge for legacy records. A
        // crash after the later rename can always rediscover the same private
        // MKV path instead of generating a new, orphaning name.
        self.replace_session_finalization_recovery(recovery_path, &updated)?;
        Ok(updated)
    }

    pub fn reconcile_session_finalization_recoveries(
        &self,
    ) -> Result<SessionFinalizationRecoverySummary> {
        let directory = self.session_finalization_recovery_directory();
        if !directory
            .try_exists()
            .with_context(|| format!("Could not inspect {}", directory.display()))?
        {
            return Ok(SessionFinalizationRecoverySummary::default());
        }

        let mut summary = SessionFinalizationRecoverySummary::default();
        for entry in std::fs::read_dir(&directory)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("json") {
                continue;
            }
            let result = (|| -> Result<()> {
                let bytes = std::fs::read(&path)
                    .with_context(|| format!("Could not read {}", path.display()))?;
                let finalization: SessionFinalization = serde_json::from_slice(&bytes)
                    .with_context(|| format!("Could not parse {}", path.display()))?;
                let (resolved, clear_mp4_path_if_matches) =
                    self.resolve_session_finalization_media(&path, &finalization)?;
                let resolved =
                    self.persist_missing_session_finalization_cleanup_path(&path, &resolved)?;
                self.finalize_session_with_diagnostics_recovery(
                    &resolved,
                    clear_mp4_path_if_matches.as_deref(),
                )?;
                self.cleanup_session_finalization_source(&resolved)?;
                self.cleanup_session_finalization_mp4_staging(&resolved)?;
                self.clear_session_finalization_recovery(&path)?;
                Ok(())
            })();
            match result {
                Ok(()) => summary.recovered = summary.recovered.saturating_add(1),
                Err(error) => {
                    summary.pending = summary.pending.saturating_add(1);
                    summary
                        .errors
                        .push(format!("{}: {error:#}", path.display()));
                }
            }
        }
        Ok(summary)
    }

    fn session_finalization_recovery_directory(&self) -> PathBuf {
        if self.path == Path::new(":memory:") {
            return std::env::temp_dir().join(format!(
                "videorc-session-finalization-recovery-{}",
                std::process::id()
            ));
        }
        self.path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("session-finalization-recovery")
    }

    /// A freshly-started backend cannot have running sessions: any 'running'
    /// rows are orphans from a crash or a start that never reached a live
    /// pipeline (F-014/F-017). Flip them to failed so the Library stops
    /// claiming a recording is in flight.
    pub fn reconcile_orphaned_sessions(&self) -> Result<usize> {
        // A crashed capture is failed, but its partial media remains usable.
        // Only a persisted private directory identity authorizes binding a
        // growing capture file; never infer ownership from a filename suffix.
        let captures = {
            let conn = self.lock()?;
            let mut statement = conn.prepare("SELECT id, output_path, output_json FROM sessions WHERE (status IN ('running', 'failed') OR finalization_state IN ('finalizing', 'failed')) AND recording_role IN ('screen', 'camera')")?;
            statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (id, path, json) in captures {
            let recovery = (|| -> Result<()> {
                let json: serde_json::Value = serde_json::from_str(&json)?;
                let mut path = path.map(PathBuf::from);
                if path.as_ref().is_some_and(|path| !path.exists())
                    && let Some(destination) = json
                        .get("sourceIsoPublicationPath")
                        .and_then(serde_json::Value::as_str)
                    && let Some(identity) = json.get("sourceIsoOwnership").cloned()
                {
                    let expected: SessionFileBoundIdentity = serde_json::from_value(identity)?;
                    let destination = Path::new(destination);
                    if capture_session_file_bound_identity(destination)?.as_ref() == Some(&expected)
                    {
                        self.set_source_iso_capture_path(&id, destination)?;
                        path = Some(destination.to_path_buf());
                    }
                }
                let directory = json
                    .get("sourceIsoCaptureDirectory")
                    .and_then(serde_json::Value::as_str)
                    .map(PathBuf::from);
                let expected: Option<SessionFileObjectIdentity> = json
                    .get("sourceIsoCaptureDirectoryIdentity")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()?;
                if let (Some(path), Some(directory), Some(expected)) = (path, directory, expected)
                    && path.parent() == Some(directory.as_path())
                    && capture_session_directory_object_identity(&directory)?.as_ref()
                        == Some(&expected)
                    && path.is_file()
                    && json.get("sourceIsoOwnership").is_none()
                {
                    self.bind_source_iso_capture(&id, &path)?;
                }
                Ok(())
            })();
            if let Err(error) = recovery {
                tracing::warn!(session_id = %id, %error, "Could not verify interrupted ISO capture; retaining failed reservation");
            }
        }
        let conn = self.lock()?;
        let updated = conn.execute(
            // Plan 200 C6: an interrupted Screen/Camera row whose capture is
            // bound to its owned file stays `completed` (its partial media is
            // the recording, offered for Export MP4); unverified ones fail.
            "UPDATE sessions
             SET status = CASE WHEN recording_role IN ('screen', 'camera')
                        AND output_path IS NOT NULL
                        AND json_extract(output_json, '$.sourceIsoOwnership') IS NOT NULL
                    THEN 'completed' ELSE 'failed' END,
                 ended_at = COALESCE(ended_at, ?1),
                 finalization_state = CASE WHEN recording_role IN ('screen', 'camera') THEN 'failed' ELSE finalization_state END,
                 finalization_error = CASE WHEN recording_role IN ('screen', 'camera')
                    THEN COALESCE(finalization_error, 'Recording was interrupted; partial media is available for recovery.')
                    ELSE finalization_error END
             WHERE status = 'running'",
            params![Utc::now().to_rfc3339()],
        )?;
        Ok(updated)
    }

    /// Plan 200 C6: the distinct folders holding media of sessions started at
    /// or after `since` (RFC 3339), for the startup repair-temp sweep.
    pub fn session_media_directories_since(&self, since: &str) -> Result<Vec<PathBuf>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT output_path, mp4_path FROM sessions
             WHERE started_at >= ?1 AND (output_path IS NOT NULL OR mp4_path IS NOT NULL)",
        )?;
        let rows = statement
            .query_map(params![since], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut seen = HashSet::new();
        let mut directories = Vec::new();
        for path in rows
            .into_iter()
            .flat_map(|(output, mp4)| [output, mp4])
            .flatten()
        {
            if let Some(parent) = Path::new(&path).parent()
                && !parent.as_os_str().is_empty()
                && seen.insert(parent.to_path_buf())
            {
                directories.push(parent.to_path_buf());
            }
        }
        Ok(directories)
    }

    pub fn session_recording_path(&self, session_id: &str) -> Result<Option<String>> {
        let conn = self.lock()?;
        let path = conn
            .query_row(
                "SELECT output_path FROM sessions WHERE id = ?1",
                params![session_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(path)
    }

    /// Snapshot the terminal fields that a manual remux must preserve while it
    /// advances only the session's MP4 path. Keeping the existing diagnostics
    /// in the recovery record prevents a later crash replay from substituting
    /// the current studio's diagnostics for an older recording.
    /// Marks a session's background finalization state without touching the
    /// media columns (used for `failed` and cancellation).
    pub fn set_session_finalization_state(
        &self,
        session_id: &str,
        state: &str,
        error: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE sessions SET finalization_state = ?2, finalization_error = ?3 WHERE id = ?1",
            params![session_id, state, error],
        )?;
        Ok(())
    }

    /// Plan 157: tags a row as one file of a take.
    pub fn set_session_take_role(
        &self,
        session_id: &str,
        take_id: &str,
        recording_role: &str,
    ) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE sessions SET take_id = ?2, recording_role = ?3 WHERE id = ?1",
            params![session_id, take_id, recording_role],
        )?;
        Ok(())
    }

    /// W424: how much sound a take ended without, because the computer was too
    /// busy. The Library says it on the take's row.
    pub fn set_session_sound_missing(&self, session_id: &str, missing_ms: u64) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE sessions SET sound_missing_ms = ?2 WHERE id = ?1",
            params![session_id, i64::try_from(missing_ms).unwrap_or(i64::MAX)],
        )?;
        Ok(())
    }

    pub(crate) fn set_source_iso_capture_path(&self, session_id: &str, path: &Path) -> Result<()> {
        let parent = path.parent().context("ISO capture directory")?;
        let private_capture = parent
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(".videorc-iso-"));
        let identity = private_capture
            .then(|| capture_session_directory_object_identity(parent))
            .transpose()?
            .flatten();
        let updated = self.lock()?.execute(
            "UPDATE sessions SET output_path = ?2, output_json = CASE WHEN ?3 IS NOT NULL
                THEN json_set(output_json, '$.sourceIsoCaptureDirectory', ?3, '$.sourceIsoCaptureDirectoryIdentity', json(?4))
                ELSE output_json END
             WHERE id = ?1 AND recording_role IN ('screen', 'camera')",
            params![session_id, path.display().to_string(), private_capture.then(|| parent.display().to_string()),
                identity.map(|identity| serde_json::to_string(&identity)).transpose()?],
        )?;
        anyhow::ensure!(updated == 1, "Missing ISO reservation {session_id}");
        Ok(())
    }

    pub(crate) fn bind_source_iso_capture(&self, session_id: &str, path: &Path) -> Result<()> {
        let ownership =
            capture_session_file_bound_identity(path)?.context("ISO capture file is missing")?;
        self.lock()?.execute(
            "UPDATE sessions SET output_json = json_set(output_json, '$.sourceIsoOwnership', json(?2)) WHERE id = ?1",
            params![session_id, serde_json::to_string(&ownership)?],
        )?;
        Ok(())
    }

    /// `Some(None)` is an ISO lacking validated ownership, never permission to
    /// adopt a file currently occupying its path. Non-ISO rows return `None`.
    pub(crate) fn source_iso_recovery_ownership(
        &self,
        session_id: &str,
    ) -> Result<Option<Option<SessionFileBoundIdentity>>> {
        let row: Option<(Option<String>, String)> = self
            .lock()?
            .query_row(
                "SELECT recording_role, output_json FROM sessions WHERE id = ?1",
                params![session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match row {
            Some((Some(role), json)) if matches!(role.as_str(), "screen" | "camera") => {
                let json: serde_json::Value = serde_json::from_str(&json)?;
                Ok(Some(
                    json.get("sourceIsoOwnership")
                        .cloned()
                        .map(serde_json::from_value)
                        .transpose()?,
                ))
            }
            _ => Ok(None),
        }
    }

    /// Plan 200 C1/C3: what an MP4 export needs to know about the take behind
    /// a session. `None` for a missing row. Separate files are rows of their
    /// own (`<take_id>-<role>`) that copied `started_at` from Combined, so all
    /// files of one take report the same start.
    pub(crate) fn mp4_export_take_row(&self, session_id: &str) -> Result<Option<Mp4ExportTakeRow>> {
        let row: Option<(String, String, String, Option<String>, bool)> = self
            .lock()?
            .query_row(
                "SELECT started_at, mode, output_json, take_id,
                        derived_from_session_id IS NOT NULL OR processing_kind IS NOT NULL
                 FROM sessions WHERE id = ?1",
                params![session_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((started_at, mode, output_json, take_id, derived)) = row else {
            return Ok(None);
        };
        let output: serde_json::Value = serde_json::from_str(&output_json)?;
        Ok(Some(Mp4ExportTakeRow {
            started_at,
            captured_by_videorc: mode != "imported" && mode != "cloud-recording" && !derived,
            fps: output
                .get("video")
                .and_then(|video| video.get("fps"))
                .and_then(serde_json::Value::as_u64)
                .and_then(|fps| u32::try_from(fps).ok()),
            marker_session_id: take_id.unwrap_or_else(|| session_id.to_string()),
        }))
    }

    pub(crate) fn source_iso_recording_expectations(
        &self,
        session_id: &str,
    ) -> Result<(Option<f64>, bool)> {
        let (output, diagnostics): (String, String) = self.lock()?.query_row(
            "SELECT output_json, COALESCE(diagnostics_json, '{}') FROM sessions WHERE id = ?1",
            params![session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let output: serde_json::Value = serde_json::from_str(&output)?;
        let diagnostics: serde_json::Value = serde_json::from_str(&diagnostics)?;
        Ok((
            output
                .get("video")
                .and_then(|video| video.get("fps"))
                .and_then(serde_json::Value::as_f64),
            diagnostics
                .get("sourceIsoExpectedAudio")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true),
        ))
    }

    #[cfg(test)]
    pub(crate) fn verify_source_iso_capture_ownership(
        &self,
        session_id: &str,
        path: &Path,
    ) -> Result<()> {
        if let Some(expected) = self.source_iso_recovery_ownership(session_id)? {
            anyhow::ensure!(
                expected.is_some(),
                "ISO capture has no verified ownership; recovery cannot adopt its current path"
            );
            anyhow::ensure!(
                capture_session_file_bound_identity(path)? == expected,
                "ISO capture was replaced; recovery cannot adopt its current path"
            );
        }
        Ok(())
    }

    /// Reserve every take member atomically before any ISO muxer can write.
    pub fn reserve_source_iso_sessions(
        &self,
        take_id: &str,
        files: &[crate::source_iso::SourceIsoReservation],
    ) -> Result<()> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let tagged = transaction.execute(
            "UPDATE sessions SET take_id = ?1, recording_role = 'combined' WHERE id = ?1 AND status = 'running'",
            params![take_id],
        )?;
        if tagged != 1 {
            bail!("No running Combined session for take {take_id}");
        }
        for crate::source_iso::SourceIsoReservation { file, label, path } in files {
            let id = file.session_id(take_id);
            let title = label.as_deref().unwrap_or(file.role.title_suffix());
            transaction.execute(
                "INSERT INTO sessions (id, title, started_at, status, mode, output_path, container,
                 sources_json, layout_json, output_json, take_id, recording_role, source_label)
                 SELECT ?2, title || ': ' || ?3, started_at, 'running', mode, NULL, 'mkv',
                 sources_json, layout_json, json_set(output_json, '$.sourceIsoPublicationPath', ?4), ?1, ?5, ?6
                 FROM sessions WHERE id = ?1",
                params![take_id, id, title, path.display().to_string(), file.role.as_str(), label],
            )?;
            transaction.execute(
                "INSERT INTO session_chat_totals (session_id, totals_json) VALUES (?1, ?2)",
                params![id, serde_json::to_string(&SessionChatTotals::empty(&id))?],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// The row of a separate file that never started (plan 279 M7, M12).
    pub fn drop_refused_source_iso_session(&self, session_id: &str) -> Result<()> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let dropped = transaction.execute(
            "DELETE FROM sessions WHERE id = ?1 AND recording_role IN ('screen', 'camera') AND status = 'running'",
            params![session_id],
        )?;
        if dropped == 1 {
            transaction.execute(
                "DELETE FROM session_chat_totals WHERE session_id = ?1",
                params![session_id],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn fail_uncommitted_source_iso_sessions(&self, take_id: &str) -> Result<()> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        // Release test 146, plan 0003: a reservation that never bound a
        // capture has no media to recover, so it must not list as a failed
        // "MP4 failed" recording. Only those rows go; anything that opened a
        // capture keeps today's recovery path.
        let unbound =
            "take_id = ?1 AND recording_role IN ('screen', 'camera') AND status = 'running'
             AND output_path IS NULL
             AND json_extract(output_json, '$.sourceIsoOwnership') IS NULL
             AND json_extract(output_json, '$.sourceIsoCaptureDirectory') IS NULL";
        transaction.execute(
            &format!(
                "DELETE FROM session_chat_totals WHERE session_id IN (SELECT id FROM sessions WHERE {unbound})"
            ),
            params![take_id],
        )?;
        transaction.execute(
            &format!("DELETE FROM sessions WHERE {unbound}"),
            params![take_id],
        )?;
        transaction.execute(
            "UPDATE sessions SET status = 'failed', ended_at = ?2, finalization_state = 'failed',
             finalization_error = 'Session startup did not commit; any partial media was retained for recovery.'
             WHERE take_id = ?1 AND recording_role IN ('screen', 'camera') AND status = 'running'",
            params![take_id, Utc::now().to_rfc3339()],
        )?;
        // With no role sibling left, the Combined row is an ordinary refused
        // start, not a "combined take".
        transaction.execute(
            "UPDATE sessions SET take_id = NULL, recording_role = NULL
             WHERE id = ?1 AND recording_role = 'combined'
             AND NOT EXISTS (SELECT 1 FROM sessions WHERE take_id = ?1 AND recording_role IN ('screen', 'camera'))",
            params![take_id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Plan 157: inserts one ISO sibling row beside the Combined row, copying
    /// the take's mode, sources, layout and output settings from it. The row
    /// is born terminal (`completed`/`failed`) because its muxer has already
    /// exited; the MP4 export then runs as an ordinary finalization job.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn create_source_iso_session(
        &self,
        combined_session_id: &str,
        iso_session_id: &str,
        recording_role: &str,
        title_suffix: &str,
        output_path: &str,
        ended_at: &str,
        duration_ms: Option<i64>,
        status: &str,
        finalization_state: &str,
        finalization_error: Option<&str>,
    ) -> Result<()> {
        let file_size_bytes = std::fs::metadata(output_path)
            .ok()
            .map(|metadata| metadata.len() as i64);
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let inserted = transaction.execute(
            "INSERT INTO sessions
                (id, title, started_at, ended_at, status, mode, output_path, mp4_path,
                 stream_preset, container, duration_ms, sources_json, layout_json, output_json,
                 diagnostics_json, file_size_bytes, finalization_state, finalization_error,
                 take_id, recording_role)
             SELECT ?2, title || ': ' || ?4, started_at, ?6, ?8, mode, ?5, NULL,
                    NULL, 'mkv', COALESCE(?7, duration_ms), sources_json, layout_json, output_json,
                    NULL, ?11, ?9, ?10, ?1, ?3
             FROM sessions WHERE id = ?1",
            params![
                combined_session_id,
                iso_session_id,
                recording_role,
                title_suffix,
                output_path,
                ended_at,
                duration_ms,
                status,
                finalization_state,
                finalization_error,
                file_size_bytes,
            ],
        )?;
        if inserted != 1 {
            bail!(
                "Combined session {combined_session_id} was not found for its {recording_role} row"
            );
        }
        transaction.execute(
            "INSERT OR IGNORE INTO session_chat_totals (session_id, totals_json) VALUES (?1, ?2)",
            params![
                iso_session_id,
                serde_json::to_string(&SessionChatTotals::empty(iso_session_id))?
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Sessions whose MP4 export was interrupted (backend exit mid-job).
    pub fn sessions_pending_finalization(&self) -> Result<Vec<PendingRecordingFinalization>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT id, output_path, ended_at, duration_ms, COALESCE(diagnostics_json, '{}'),
                    output_json, interruption_recovery IS 'pending'
             FROM sessions
             WHERE finalization_state = 'finalizing'
             ORDER BY started_at ASC",
        )?;
        let rows = statement.query_map([], |row| {
            let output_json: String = row.get(5)?;
            let keep_original_mkv = serde_json::from_str::<serde_json::Value>(&output_json)
                .ok()
                .and_then(|value| value.get("keepOriginalMkv")?.as_bool())
                .unwrap_or(false);
            Ok(PendingRecordingFinalization {
                session_id: row.get(0)?,
                output_path: row.get(1)?,
                ended_at: row.get(2)?,
                duration_ms: row.get(3)?,
                diagnostics_json: row.get(4)?,
                keep_original_mkv,
                interrupted_take: row.get(6)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(anyhow::Error::from)
    }

    /// Interrupted takes: recording rows that ended `failed` (a crash, a
    /// killed backend, a power loss, a capture that died mid-take) with their
    /// capture MKV still on disk and no MP4. Each one with media is claimed
    /// for recovery (`finalization_state = 'finalizing'`, so
    /// [`Self::sessions_pending_finalization`] picks it up, and
    /// `interruption_recovery = 'pending'`); one without media is marked
    /// `none` and never looked at again. Returns the claimed ids.
    ///
    /// Only rows started at or after `since` qualify, and `only_session`
    /// narrows the scan to one row (the take that just failed).
    pub fn claim_interrupted_takes(
        &self,
        since: &str,
        only_session: Option<&str>,
    ) -> Result<Vec<String>> {
        let candidates = {
            let conn = self.lock()?;
            let mut statement = conn.prepare(
                "SELECT id, output_path FROM sessions
                 WHERE status = 'failed'
                   AND finalization_state IS NULL
                   AND interruption_recovery IS NULL
                   AND mp4_path IS NULL
                   AND output_path IS NOT NULL
                   AND lower(output_path) LIKE '%.mkv'
                   AND library_hidden = 0
                   AND derived_from_session_id IS NULL
                   AND processing_kind IS NULL
                   AND (recording_role IS NULL OR recording_role = 'combined')
                   AND started_at >= ?1
                   AND (?2 IS NULL OR id = ?2)
                 ORDER BY started_at DESC",
            )?;
            statement
                .query_map(params![since, only_session], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        // Filesystem metadata never runs under the SQLite mutex.
        let candidates = candidates
            .into_iter()
            .map(|(id, path)| {
                let has_media = std::fs::metadata(&path).is_ok_and(|metadata| {
                    metadata.is_file() && metadata.len() >= INTERRUPTED_TAKE_MIN_BYTES
                });
                (id, has_media)
            })
            .collect::<Vec<_>>();
        let conn = self.lock()?;
        let mut claimed = Vec::new();
        for (id, has_media) in candidates {
            let updated = if has_media {
                conn.execute(
                    "UPDATE sessions
                     SET finalization_state = 'finalizing', finalization_error = NULL,
                         interruption_recovery = 'pending'
                     WHERE id = ?1 AND status = 'failed' AND finalization_state IS NULL
                       AND interruption_recovery IS NULL",
                    params![id],
                )?
            } else {
                conn.execute(
                    "UPDATE sessions SET interruption_recovery = 'none'
                     WHERE id = ?1 AND interruption_recovery IS NULL",
                    params![id],
                )?;
                0
            };
            if updated == 1 {
                claimed.push(id);
            }
        }
        Ok(claimed)
    }

    /// Settles a pending interrupted-take recovery. Returns the new value
    /// (`recovered` | `failed`), or `None` when the row was not being
    /// recovered (an ordinary finalization).
    pub fn settle_interruption_recovery(
        &self,
        session_id: &str,
        recovered: bool,
    ) -> Result<Option<&'static str>> {
        let value = if recovered {
            crate::recording_finalization::INTERRUPTION_RECOVERY_RECOVERED
        } else {
            crate::recording_finalization::INTERRUPTION_RECOVERY_FAILED
        };
        // The finalization commit writes `completed`; a recovery that made no
        // MP4 leaves the take as failed as it was before.
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE sessions
             SET interruption_recovery = ?2,
                 status = CASE WHEN ?3 THEN status ELSE 'failed' END
             WHERE id = ?1 AND interruption_recovery = 'pending'",
            params![session_id, value, recovered],
        )?;
        Ok((updated == 1).then_some(value))
    }

    pub fn session_finalization_snapshot(&self, session_id: &str) -> Result<SessionFinalization> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT status, ended_at, mp4_path, duration_ms, COALESCE(diagnostics_json, '{}')
             FROM sessions
             WHERE id = ?1",
            params![session_id],
            |row| {
                Ok(SessionFinalization {
                    session_id: session_id.to_string(),
                    status: row.get(0)?,
                    ended_at: row.get(1)?,
                    mp4_path: row.get(2)?,
                    duration_ms: row.get(3)?,
                    diagnostics_json: row.get(4)?,
                    output_path: None,
                    output_identity: None,
                    output_object_identity: None,
                    mp4_staging_path: None,
                    mp4_identity: None,
                    mp4_staging_object_identity: None,
                    mp4_staging_cleanup_path: None,
                    mp4_staging_directory_path: None,
                    mp4_staging_directory_object_identity: None,
                    mp4_staging_directory_cleanup_path: None,
                    remove_output_after_commit: false,
                    output_cleanup_path: None,
                    finalization_state: None,
                    finalization_error: None,
                })
            },
        )
        .optional()?
        .with_context(|| format!("Session {session_id} does not exist"))
    }

    #[cfg(test)]
    pub fn save_session_diagnostics(
        &self,
        session_id: &str,
        diagnostics: &DiagnosticStats,
    ) -> Result<()> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE sessions
             SET diagnostics_json = ?2
             WHERE id = ?1",
            params![session_id, serde_json::to_string(diagnostics)?],
        )?;
        if updated != 1 {
            bail!(
                "Session {session_id} diagnostics could not be saved because its row is missing."
            );
        }
        Ok(())
    }

    /// When one session ran; `None` when its row is gone.
    pub fn session_timing(&self, session_id: &str) -> Result<Option<SessionTiming>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT started_at, duration_ms FROM sessions WHERE id = ?1",
            params![session_id],
            |row| {
                Ok(SessionTiming {
                    started_at: row.get(0)?,
                    duration_ms: row.get(1)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    /// Every recorded media path for a session, in preference order (mp4 export
    /// first, then the original container). Callers that hand a path to FFmpeg
    /// must pick the first one that still EXISTS on disk — the DB records where
    /// files were written, not whether the user has since moved or deleted them.
    pub fn session_media_candidates(&self, session_id: &str) -> Result<Vec<String>> {
        let conn = self.lock()?;
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT mp4_path, output_path FROM sessions WHERE id = ?1",
                params![session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((mp4_path, output_path)) = row else {
            return Ok(Vec::new());
        };
        let mut candidates = Vec::new();
        for path in [mp4_path, output_path].into_iter().flatten() {
            if !path.trim().is_empty() && !candidates.contains(&path) {
                candidates.push(path);
            }
        }
        Ok(candidates)
    }

    pub(crate) fn noise_cleanup_source(
        &self,
        session_id: &str,
    ) -> Result<Option<NoiseCleanupSource>> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT id, title, status, mode, mp4_path, output_path, container,
                    sources_json, derived_from_session_id, processing_kind
             FROM sessions WHERE id = ?1 AND library_hidden = 0",
                params![session_id],
                |row| {
                    let sources_json: String = row.get(7)?;
                    let sources = serde_json::from_str(&sources_json).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            7,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?;
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        sources,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, Option<String>>(9)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.map(
            |(
                id,
                title,
                status,
                mode,
                mp4_path,
                output_path,
                container,
                sources,
                derived_from_session_id,
                processing_kind,
            )| {
                let media_path = [mp4_path, output_path]
                    .into_iter()
                    .flatten()
                    .find(|path| Path::new(path).is_file());
                NoiseCleanupSource {
                    id,
                    title,
                    status,
                    mode,
                    media_path,
                    container,
                    sources,
                    derived_from_session_id,
                    processing_kind,
                }
            },
        ))
    }

    /// Return active work or create a queued job immediately using only the fast
    /// bound identity. The worker computes the full-file fingerprint off Tokio,
    /// then resolves completed-result idempotency before FFmpeg starts.
    pub(crate) fn create_or_get_noise_cleanup_job(
        &self,
        source_session_id: &str,
        source_identity: &SessionFileBoundIdentity,
        preset: &str,
    ) -> Result<PersistedNoiseCleanupJob> {
        let source_identity_json = serde_json::to_string(&source_identity.content_identity)?;
        let source_object_identity_json = serde_json::to_string(&source_identity.object_identity)?;
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        if let Some(existing) = query_one_noise_cleanup_job(
            &transaction,
            "WHERE source_session_id = ?1 AND status IN ('queued', 'processing', 'validating') ORDER BY created_at ASC LIMIT 1",
            params![source_session_id],
        )? {
            transaction.commit()?;
            return Ok(existing);
        }
        if let Some(completed) = query_one_noise_cleanup_job(
            &transaction,
            "WHERE source_session_id = ?1 AND source_identity_json = ?2
                    AND source_object_identity_json = ?3 AND preset = ?4
                    AND status = 'completed'
             ORDER BY updated_at DESC, id DESC LIMIT 1",
            params![
                source_session_id,
                source_identity_json,
                source_object_identity_json,
                preset
            ],
        )? {
            let output_state = completed
                .job
                .output_path
                .as_deref()
                .map(|path| session_media_path_state(Path::new(path)))
                .unwrap_or(SessionMediaPathState::Missing);
            let session_exists =
                completed
                    .job
                    .output_session_id
                    .as_deref()
                    .is_some_and(|session_id| {
                        transaction
                            .query_row(
                                "SELECT 1 FROM sessions WHERE id = ?1",
                                params![session_id],
                                |_| Ok(()),
                            )
                            .optional()
                            .ok()
                            .flatten()
                            .is_some()
                    });
            if session_exists
                && matches!(
                    output_state,
                    SessionMediaPathState::Present | SessionMediaPathState::Unavailable
                )
            {
                transaction.commit()?;
                return Ok(completed);
            }
            transaction.execute(
                "UPDATE noise_cleanup_jobs
                 SET status = 'failed', progress_percent = 0, error_code = 'file-missing',
                     error_message = 'The cleaned recording is missing or unregistered.',
                     updated_at = ?2
                 WHERE id = ?1",
                params![completed.job.id, now],
            )?;
        }
        let id = Uuid::new_v4().to_string();
        transaction.execute(
            "INSERT INTO noise_cleanup_jobs
                (id, source_session_id, source_identity_json, source_object_identity_json,
                 source_full_sha256, status, progress_percent, preset,
                 created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'pending', 'queued', 0, ?5, ?6, ?6)",
            params![
                id,
                source_session_id,
                source_identity_json,
                source_object_identity_json,
                preset,
                now
            ],
        )?;
        let job = query_one_noise_cleanup_job(&transaction, "WHERE id = ?1", params![id])?
            .context("New Noise Cleanup job disappeared")?;
        transaction.commit()?;
        Ok(job)
    }

    /// Bind the slow full-file fingerprint, returning an existing validated
    /// result for the exact content + filesystem object + preset when present.
    pub(crate) fn bind_noise_cleanup_source_fingerprint(
        &self,
        job_id: &str,
        source_full_sha256: &str,
    ) -> Result<Option<NoiseCleanupJob>> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let updated = transaction.execute(
            "UPDATE noise_cleanup_jobs SET source_full_sha256 = ?2, updated_at = ?3
             WHERE id = ?1 AND status = 'queued'",
            params![job_id, source_full_sha256, Utc::now().to_rfc3339()],
        )?;
        if updated != 1 {
            bail!("Noise Cleanup job {job_id} was no longer queued for fingerprinting.");
        }
        let current = query_one_noise_cleanup_job(&transaction, "WHERE id = ?1", params![job_id])?
            .context("Fingerprint-bound Noise Cleanup job disappeared")?;
        let completed = query_one_noise_cleanup_job(
            &transaction,
            "WHERE id <> ?1 AND source_session_id = ?2 AND source_identity_json = ?3
                    AND source_object_identity_json = ?4 AND source_full_sha256 = ?5
                    AND preset = ?6 AND status = 'completed'
             ORDER BY updated_at DESC LIMIT 1",
            params![
                job_id,
                current.job.source_session_id,
                serde_json::to_string(&current.source_identity.content_identity)?,
                serde_json::to_string(&current.source_identity.object_identity)?,
                source_full_sha256,
                current.job.preset,
            ],
        )?
        .map(|job| job.job);
        transaction.commit()?;
        Ok(completed)
    }

    pub(crate) fn noise_cleanup_job(
        &self,
        job_id: &str,
    ) -> Result<Option<PersistedNoiseCleanupJob>> {
        let conn = self.lock()?;
        query_one_noise_cleanup_job(&conn, "WHERE id = ?1", params![job_id])
    }

    pub(crate) fn list_noise_cleanup_jobs(&self) -> Result<Vec<NoiseCleanupJob>> {
        let conn = self.lock()?;
        let mut jobs = query_noise_cleanup_jobs(
            &conn,
            "WHERE status IN ('queued', 'processing', 'validating')
             ORDER BY updated_at DESC, id DESC LIMIT ?1",
            params![MAX_NOISE_CLEANUP_JOB_LIST as i64],
        )?;
        let remaining = MAX_NOISE_CLEANUP_JOB_LIST.saturating_sub(jobs.len());
        if remaining > 0 {
            jobs.extend(query_noise_cleanup_jobs(
                &conn,
                "WHERE id IN (
                    SELECT id FROM (
                        SELECT id, ROW_NUMBER() OVER (
                            PARTITION BY source_session_id
                            ORDER BY updated_at DESC, id DESC
                        ) AS source_rank
                        FROM noise_cleanup_jobs
                        WHERE status NOT IN ('queued', 'processing', 'validating')
                    ) WHERE source_rank = 1
                 ) ORDER BY updated_at DESC, id DESC LIMIT ?1",
                params![remaining as i64],
            )?);
        }
        let mut source_paths_cache: HashMap<String, Vec<String>> = HashMap::new();
        for persisted in &jobs {
            if persisted.job.status != NoiseCleanupJobStatus::Completed
                || source_paths_cache.contains_key(&persisted.job.source_session_id)
            {
                continue;
            }
            let source_paths: Option<(Option<String>, Option<String>)> = conn
                .query_row(
                    "SELECT mp4_path, output_path FROM sessions WHERE id = ?1",
                    params![persisted.job.source_session_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            source_paths_cache.insert(
                persisted.job.source_session_id.clone(),
                source_paths
                    .into_iter()
                    .flat_map(|(mp4, output)| [mp4, output])
                    .flatten()
                    .collect(),
            );
        }
        drop(conn);

        let now = Utc::now().to_rfc3339();
        for persisted in &mut jobs {
            if persisted.job.status != NoiseCleanupJobStatus::Completed {
                continue;
            }
            let output_state = persisted
                .job
                .output_path
                .as_deref()
                .map(|path| session_media_path_state(Path::new(path)))
                .unwrap_or(SessionMediaPathState::Missing);
            if output_state == SessionMediaPathState::Unavailable {
                continue;
            }
            let output_missing = output_state == SessionMediaPathState::Missing;
            // Metadata/object checks deliberately happen outside the DB mutex
            // and never sample large media bodies during bootstrap.
            let mut source_matches = false;
            let mut source_unavailable = false;
            if let Some(paths) = source_paths_cache.get(&persisted.job.source_session_id) {
                for path in paths {
                    match session_file_quick_identity_matches(
                        Path::new(path),
                        &persisted.source_identity,
                    ) {
                        Ok(true) => source_matches = true,
                        Ok(false) => {}
                        Err(_) => source_unavailable = true,
                    }
                }
            }
            if !output_missing && !source_matches && source_unavailable {
                continue;
            }
            let source_changed = !source_matches;
            if output_missing || source_changed {
                let code = if output_missing {
                    "file-missing"
                } else {
                    "source-changed"
                };
                let message = if output_missing {
                    "The cleaned recording is missing on disk."
                } else {
                    "The source recording changed after this cleanup completed."
                };
                let mut conn = self.lock()?;
                let transaction = conn.transaction()?;
                transaction.execute(
                    "UPDATE noise_cleanup_jobs
                     SET status = 'failed', progress_percent = 0,
                         error_code = ?2, error_message = ?3,
                         updated_at = ?4
                     WHERE id = ?1 AND status = 'completed'",
                    params![persisted.job.id, code, message, now],
                )?;
                transaction.commit()?;
                persisted.job.status = NoiseCleanupJobStatus::Failed;
                persisted.job.progress_percent = 0;
                persisted.job.error_code = Some(code.to_string());
                persisted.job.error_message = Some(message.to_string());
                persisted.job.updated_at = now.clone();
            }
        }
        Ok(jobs.into_iter().map(|job| job.job).collect())
    }

    pub(crate) fn active_noise_cleanup_job_for_source(
        &self,
        source_session_id: &str,
    ) -> Result<Option<NoiseCleanupJob>> {
        let conn = self.lock()?;
        Ok(query_one_noise_cleanup_job(
            &conn,
            "WHERE source_session_id = ?1 AND status IN ('queued', 'processing', 'validating') ORDER BY created_at ASC LIMIT 1",
            params![source_session_id],
        )?
        .map(|job| job.job))
    }

    pub(crate) fn session_id_for_media_path(&self, path: &str) -> Result<Option<String>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id FROM sessions WHERE output_path = ?1 OR mp4_path = ?1 LIMIT 1",
            params![path],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    pub(crate) fn session_media_path_registered(&self, path: &str) -> Result<bool> {
        let conn = self.lock()?;
        Ok(conn
            .query_row(
                "SELECT 1 FROM sessions
                 WHERE output_path = ?1 OR mp4_path = ?1
                 LIMIT 1",
                params![path],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub(crate) fn save_noise_cleanup_job(&self, job: &NoiseCleanupJob) -> Result<()> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE noise_cleanup_jobs
             SET status = ?2, progress_percent = ?3, output_session_id = ?4,
                 output_path = ?5, error_code = ?6, error_message = ?7, updated_at = ?8
             WHERE id = ?1",
            params![
                job.id,
                job.status.as_str(),
                i64::from(job.progress_percent.min(100)),
                job.output_session_id,
                job.output_path,
                job.error_code,
                job.error_message,
                job.updated_at,
            ],
        )?;
        if updated != 1 {
            bail!("Noise Cleanup job {} was not found.", job.id);
        }
        Ok(())
    }

    pub(crate) fn reconcile_interrupted_noise_cleanup_jobs(&self) -> Result<Vec<NoiseCleanupJob>> {
        let now = Utc::now().to_rfc3339();
        self.lock()?.execute(
            "UPDATE noise_cleanup_jobs
             SET status = 'queued', progress_percent = 0, output_session_id = NULL,
                 output_path = NULL, error_code = NULL, error_message = NULL, updated_at = ?1
             WHERE status IN ('processing', 'validating')",
            params![now],
        )?;
        let conn = self.lock()?;
        query_noise_cleanup_jobs(
            &conn,
            "WHERE status = 'queued' ORDER BY created_at ASC, id ASC",
            [],
        )
        .map(|jobs| jobs.into_iter().map(|job| job.job).collect())
    }

    // --- Clean cut jobs (plan 119 S12a) ---------------------------------------

    pub(crate) fn clean_cut_source(&self, session_id: &str) -> Result<Option<CleanCutSource>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT status, mode, mp4_path, duration_ms, derived_from_session_id, processing_kind,
                    title
             FROM sessions WHERE id = ?1 AND library_hidden = 0",
            params![session_id],
            |row| {
                Ok(CleanCutSource {
                    status: row.get(0)?,
                    mode: row.get(1)?,
                    mp4_path: row.get(2)?,
                    duration_ms: row.get(3)?,
                    derived_from_session_id: row.get(4)?,
                    processing_kind: row.get(5)?,
                    title: row.get(6)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    /// Create a queued job for one source and mode, unless a worker already
    /// owns one (`AlreadyActive`) or a cut list is waiting for review
    /// (`Ready`). Failed, cancelled and completed jobs stay as history and a
    /// new row is created next to them.
    pub(crate) fn create_clean_cut_job(
        &self,
        source_session_id: &str,
        mode: CleanCutMode,
    ) -> Result<CleanCutJobCreation> {
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let active_filter = format!(
            "WHERE source_session_id = ?1 AND mode = ?2 AND state IN {CLEAN_CUT_ACTIVE_STATES_SQL}
             ORDER BY created_at ASC, id ASC LIMIT 1"
        );
        if query_one_clean_cut_job(
            &transaction,
            &active_filter,
            params![source_session_id, mode.as_str()],
        )?
        .is_some()
        {
            transaction.commit()?;
            return Ok(CleanCutJobCreation::AlreadyActive);
        }
        if let Some(ready) = query_one_clean_cut_job(
            &transaction,
            "WHERE source_session_id = ?1 AND mode = ?2 AND state = 'ready'
             ORDER BY created_at DESC, id DESC LIMIT 1",
            params![source_session_id, mode.as_str()],
        )? {
            transaction.commit()?;
            return Ok(CleanCutJobCreation::Ready(ready));
        }
        let id = Uuid::new_v4().to_string();
        transaction.execute(
            "INSERT INTO clean_cut_jobs
                (id, source_session_id, mode, state, progress, edl_revision, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'queued', 0.0, 0, ?4, ?4)",
            params![id, source_session_id, mode.as_str(), now],
        )?;
        let job = query_one_clean_cut_job(&transaction, "WHERE id = ?1", params![id])?
            .context("New Clean cut job disappeared")?;
        transaction.commit()?;
        Ok(CleanCutJobCreation::Created(job))
    }

    pub(crate) fn clean_cut_job(&self, job_id: &str) -> Result<Option<PersistedCleanCutJob>> {
        let conn = self.lock()?;
        query_one_clean_cut_job(&conn, "WHERE id = ?1", params![job_id])
    }

    /// The newest job of each mode for one source, newest first.
    pub(crate) fn latest_clean_cut_jobs_for_source(
        &self,
        source_session_id: &str,
    ) -> Result<Vec<PersistedCleanCutJob>> {
        let conn = self.lock()?;
        query_clean_cut_jobs(
            &conn,
            "WHERE id IN (
                SELECT id FROM (
                    SELECT id, ROW_NUMBER() OVER (
                        PARTITION BY mode ORDER BY created_at DESC, id DESC
                    ) AS mode_rank
                    FROM clean_cut_jobs
                    WHERE source_session_id = ?1
                ) WHERE mode_rank = 1
             ) ORDER BY created_at DESC, id DESC",
            params![source_session_id],
        )
    }

    pub(crate) fn active_clean_cut_job_for_source(
        &self,
        source_session_id: &str,
    ) -> Result<Option<CleanCutJob>> {
        let conn = self.lock()?;
        let filter = format!(
            "WHERE source_session_id = ?1 AND state IN {CLEAN_CUT_ACTIVE_STATES_SQL}
             ORDER BY created_at ASC, id ASC LIMIT 1"
        );
        Ok(query_one_clean_cut_job(&conn, &filter, params![source_session_id])?.map(|job| job.job))
    }

    /// Active jobs first, then the newest finished job per source and mode.
    pub(crate) fn list_clean_cut_jobs(&self) -> Result<Vec<CleanCutJob>> {
        let conn = self.lock()?;
        let active_filter = format!(
            "WHERE state IN {CLEAN_CUT_ACTIVE_STATES_SQL}
             ORDER BY updated_at DESC, id DESC LIMIT ?1"
        );
        let mut jobs = query_clean_cut_jobs(
            &conn,
            &active_filter,
            params![MAX_CLEAN_CUT_JOB_LIST as i64],
        )?;
        let remaining = MAX_CLEAN_CUT_JOB_LIST.saturating_sub(jobs.len());
        if remaining > 0 {
            let finished_filter = format!(
                "WHERE id IN (
                    SELECT id FROM (
                        SELECT id, ROW_NUMBER() OVER (
                            PARTITION BY source_session_id, mode
                            ORDER BY updated_at DESC, id DESC
                        ) AS source_rank
                        FROM clean_cut_jobs
                        WHERE state NOT IN {CLEAN_CUT_ACTIVE_STATES_SQL}
                    ) WHERE source_rank = 1
                 ) ORDER BY updated_at DESC, id DESC LIMIT ?1"
            );
            jobs.extend(query_clean_cut_jobs(
                &conn,
                &finished_filter,
                params![remaining as i64],
            )?);
        }
        Ok(jobs.into_iter().map(|job| job.job).collect())
    }

    /// Persist everything the worker owns. `edl_revision` is only ever moved
    /// by `update_clean_cut_edl`.
    pub(crate) fn save_clean_cut_job(&self, persisted: &PersistedCleanCutJob) -> Result<()> {
        let job = &persisted.job;
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE clean_cut_jobs
             SET state = ?2, step = ?3, progress = ?4, source_identity_json = ?5,
                 transcript_path = ?6, analysis_json = ?7, edl_json = ?8,
                 output_session_id = ?9, error_code = ?10, error_message = ?11,
                 updated_at = ?12, render_json = ?13
             WHERE id = ?1",
            params![
                job.id,
                job.state.as_str(),
                job.step,
                job.progress.clamp(0.0, 1.0),
                persisted.source_identity_json,
                job.transcript_path,
                persisted.analysis_json,
                persisted.edl_json,
                job.output_session_id,
                job.error_code,
                job.error_message,
                job.updated_at,
                persisted.render_json,
            ],
        )?;
        if updated != 1 {
            bail!("Clean cut job {} was not found.", job.id);
        }
        Ok(())
    }

    /// Replace the cut list when `expected_revision` is still current;
    /// `None` means someone else saved first and the caller must reload.
    pub(crate) fn update_clean_cut_edl(
        &self,
        job_id: &str,
        expected_revision: u32,
        edl_json: &str,
    ) -> Result<Option<PersistedCleanCutJob>> {
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let updated = transaction.execute(
            "UPDATE clean_cut_jobs
             SET edl_json = ?3, edl_revision = edl_revision + 1, updated_at = ?4
             WHERE id = ?1 AND edl_revision = ?2",
            params![job_id, i64::from(expected_revision), edl_json, now],
        )?;
        if updated != 1 {
            transaction.commit()?;
            return Ok(None);
        }
        let job = query_one_clean_cut_job(&transaction, "WHERE id = ?1", params![job_id])?;
        transaction.commit()?;
        Ok(job)
    }

    /// Startup: every job a dead process owned goes back to `queued` with its
    /// chunk files, transcript, analysis and cut list intact, so the worker
    /// resumes at the first missing step. `ready` jobs come back too: since
    /// S13 a built cut list renders by itself, so a `ready` row at startup is
    /// a render that was waiting for the maintenance slot.
    pub(crate) fn reconcile_interrupted_clean_cut_jobs(&self) -> Result<Vec<CleanCutJob>> {
        let now = Utc::now().to_rfc3339();
        self.lock()?.execute(
            "UPDATE clean_cut_jobs
             SET state = 'queued', error_code = NULL, error_message = NULL, updated_at = ?1
             WHERE state IN ('transcribing', 'analyzing', 'rendering', 'validating')",
            params![now],
        )?;
        let conn = self.lock()?;
        query_clean_cut_jobs(
            &conn,
            "WHERE state IN ('queued', 'ready') ORDER BY created_at ASC, id ASC",
            [],
        )
        .map(|jobs| jobs.into_iter().map(|job| job.job).collect())
    }

    /// Every job that recorded a render in progress (plan 119 S13): startup
    /// sweeps their staging files, the requeued worker renders again.
    pub(crate) fn clean_cut_jobs_with_render_record(&self) -> Result<Vec<PersistedCleanCutJob>> {
        let conn = self.lock()?;
        query_clean_cut_jobs(
            &conn,
            "WHERE render_json IS NOT NULL ORDER BY created_at ASC, id ASC",
            [],
        )
    }

    /// The source changed under a built cut list (S15 rebind): drop the list
    /// and bump the revision, so a `cleanCut.updateEdl` against the old list
    /// is refused, then let the worker rebuild from transcription.
    pub(crate) fn reset_clean_cut_edl(&self, job_id: &str) -> Result<Option<PersistedCleanCutJob>> {
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        transaction.execute(
            "UPDATE clean_cut_jobs
             SET edl_json = NULL, edl_revision = edl_revision + 1, updated_at = ?2
             WHERE id = ?1",
            params![job_id, now],
        )?;
        let job = query_one_clean_cut_job(&transaction, "WHERE id = ?1", params![job_id])?;
        transaction.commit()?;
        Ok(job)
    }

    /// The derived session an earlier render of the same source and mode
    /// published, when its row still exists: a later job renders into it
    /// instead of creating "(Clean cut) 2" (decision 11: re-rendering
    /// replaces the same derived file and row). `(output_session_id, mp4_path)`.
    pub(crate) fn clean_cut_adoptable_output(
        &self,
        source_session_id: &str,
        mode: CleanCutMode,
    ) -> Result<Option<(String, Option<String>)>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT sessions.id, sessions.mp4_path
             FROM clean_cut_jobs
             JOIN sessions ON sessions.id = clean_cut_jobs.output_session_id
             WHERE clean_cut_jobs.source_session_id = ?1 AND clean_cut_jobs.mode = ?2
             ORDER BY clean_cut_jobs.updated_at DESC, clean_cut_jobs.id DESC
             LIMIT 1",
            params![source_session_id, mode.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Plan 119 S15: whether the post-recording quality gate for this file is
    /// still ahead of a clean cut. A fresh `pending` row (no reason) is the
    /// gate's idle delay or its wait for the maintenance slot; `running` is
    /// the gate at work, possibly repairing the file in place. A deferred
    /// gate (`pending` with a reason) resumes only at the next launch, so it
    /// never holds a clean cut back; the identity check catches its repair.
    pub(crate) fn quality_gate_blocking_for_path(&self, path: &str) -> Result<bool> {
        let conn = self.lock()?;
        Ok(conn
            .query_row(
                "SELECT 1 FROM repair_jobs
                 WHERE file_path = ?1
                   AND (status = 'running' OR (status = 'pending' AND reason IS NULL))
                 LIMIT 1",
                params![path],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Plan 119 S13: publish a Clean cut render as a derived session row, in
    /// one transaction with the job's completion. The first render inserts
    /// the row, copying the source's sources, layout and output settings as
    /// Noise Cleanup does, with `processing_kind` NULL (decision 12). A
    /// re-render, or a later job for the same source and mode, updates the
    /// row named by `output_session_id` in place. The file is already at
    /// `output_path` when this runs: a crash before the commit leaves a file
    /// the requeued render overwrites, never a torn row. Clean cut stays out
    /// of the shared `session_file_operations` journal on purpose: that
    /// journal's startup reconcile ignores `kind`, deletes the `sessions` row
    /// of any entry without a bound identity, and assumes a no-replace
    /// publish, so an older backend meeting a re-render entry would delete
    /// the existing derived session. Returns `false` when the source is gone.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn complete_clean_cut_derivative(
        &self,
        job_id: &str,
        source_session_id: &str,
        output_session_id: &str,
        title: &str,
        source_title: &str,
        output_path: &str,
        duration_ms: Option<i64>,
        file_size_bytes: i64,
    ) -> Result<bool> {
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let exists = transaction
            .query_row(
                "SELECT 1 FROM sessions WHERE id = ?1",
                params![output_session_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        let changed = if exists {
            transaction.execute(
                "UPDATE sessions
                 SET title = ?2, ended_at = ?3, status = 'completed', output_path = NULL,
                     mp4_path = ?4, container = NULL, duration_ms = ?5, file_size_bytes = ?6,
                     derived_from_session_id = ?7, source_title = ?8, processing_kind = NULL
                 WHERE id = ?1",
                params![
                    output_session_id,
                    title,
                    now,
                    output_path,
                    duration_ms,
                    file_size_bytes,
                    source_session_id,
                    source_title,
                ],
            )?
        } else {
            transaction.execute(
                "INSERT INTO sessions
                    (id, title, started_at, ended_at, status, mode, output_path, mp4_path,
                     stream_preset, container, duration_ms, sources_json, layout_json, output_json,
                     diagnostics_json, file_size_bytes, derived_from_session_id, source_title,
                     processing_kind)
                 SELECT ?2, ?3, ?5, ?5, 'completed', mode, NULL, ?6, stream_preset, NULL,
                        COALESCE(?7, duration_ms), sources_json, layout_json, output_json,
                        NULL, ?8, ?1, ?4, NULL
                 FROM sessions WHERE id = ?1",
                params![
                    source_session_id,
                    output_session_id,
                    title,
                    source_title,
                    now,
                    output_path,
                    duration_ms,
                    file_size_bytes,
                ],
            )?
        };
        if changed != 1 {
            return Ok(false);
        }
        let completed = transaction.execute(
            "UPDATE clean_cut_jobs
             SET state = 'completed', step = NULL, progress = 1.0, output_session_id = ?2,
                 render_json = NULL, error_code = NULL, error_message = NULL, updated_at = ?3
             WHERE id = ?1 AND source_session_id = ?4 AND state IN ('rendering', 'validating')",
            params![job_id, output_session_id, now, source_session_id],
        )?;
        if completed != 1 {
            bail!("Clean cut job {job_id} was no longer rendering at derivative commit.");
        }
        transaction.commit()?;
        Ok(true)
    }

    /// Commit the managed derivative row and its completed job state in one
    /// SQLite transaction. The file-operation journal is intentionally removed
    /// after this commit: a crash before commit rolls the exact owned file back;
    /// a crash after commit retains the row/file pair and startup only retires
    /// the still-present journal.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn complete_noise_cleanup_derivative(
        &self,
        job_id: &str,
        source_session_id: &str,
        output_session_id: &str,
        title: &str,
        source_title: &str,
        output_path: &str,
        container: &str,
        duration_ms: Option<i64>,
        file_size_bytes: i64,
    ) -> Result<bool> {
        let now = Utc::now().to_rfc3339();
        let is_mp4 = container == "mp4";
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let inserted = transaction.execute(
            "INSERT INTO sessions
                (id, title, started_at, ended_at, status, mode, output_path, mp4_path,
                 stream_preset, container, duration_ms, sources_json, layout_json, output_json,
                 diagnostics_json, file_size_bytes, derived_from_session_id, source_title,
                 processing_kind)
             SELECT ?3, ?4, ?6, ?6, 'completed', mode,
                    CASE WHEN ?9 = 0 THEN ?7 ELSE NULL END,
                    CASE WHEN ?9 = 1 THEN ?7 ELSE NULL END,
                    stream_preset,
                    CASE WHEN ?9 = 1 THEN NULL ELSE ?8 END,
                    COALESCE(?10, duration_ms), sources_json, layout_json,
                    output_json, NULL, ?11, ?2, ?5, 'noise-cleanup'
             FROM sessions WHERE id = ?2",
            params![
                job_id,
                source_session_id,
                output_session_id,
                title,
                source_title,
                now,
                output_path,
                container,
                is_mp4 as i64,
                duration_ms,
                file_size_bytes,
            ],
        )?;
        if inserted != 1 {
            return Ok(false);
        }
        let completed = transaction.execute(
            "UPDATE noise_cleanup_jobs
             SET status = 'completed', progress_percent = 100, output_session_id = ?2,
                 output_path = ?3, error_code = NULL, error_message = NULL, updated_at = ?4
             WHERE id = ?1 AND source_session_id = ?5
               AND source_full_sha256 <> 'pending'
               AND status IN ('queued', 'processing', 'validating')",
            params![
                job_id,
                output_session_id,
                output_path,
                now,
                source_session_id
            ],
        )?;
        if completed != 1 {
            bail!("Noise Cleanup job {job_id} was no longer active at derivative commit.");
        }
        transaction.commit()?;
        Ok(true)
    }

    #[cfg(test)]
    pub fn save_live_chat_message(&self, message: &LiveChatMessage) -> Result<()> {
        self.save_live_chat_messages(std::slice::from_ref(message))
            .map(|_| ())
    }

    /// Persist one provider burst in a single SQLite transaction. The caller's
    /// bounded worker supplies backpressure and never holds the async runtime
    /// while this synchronous transaction is executing.
    pub fn save_live_chat_messages(
        &self,
        messages: &[LiveChatMessage],
    ) -> Result<Vec<LiveChatMessage>> {
        if messages.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let mut existing_sessions = HashSet::new();
        let mut authoritative = Vec::with_capacity(messages.len());
        for message in messages {
            if !existing_sessions.contains(&message.session_id) {
                let exists = transaction
                    .query_row(
                        "SELECT 1 FROM sessions WHERE id = ?1",
                        params![message.session_id],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
                if !exists {
                    return Err(MissingLiveChatSession {
                        message_id: message.id.clone(),
                        session_id: message.session_id.clone(),
                    }
                    .into());
                }
                existing_sessions.insert(message.session_id.clone());
            }
            let owner = transaction
                .query_row(
                    "SELECT session_id, platform, target_id, provider_message_id, is_deleted
                 FROM live_chat_messages WHERE id = ?1",
                    params![message.id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, Option<String>>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, bool>(4)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((session_id, platform, target_id, provider_message_id, deleted)) = &owner {
                if session_id != &message.session_id
                    || platform != stream_platform_id(message.platform)
                    || target_id != &message.target_id
                    || provider_message_id != &message.provider_message_id
                {
                    return Err(ConflictingLiveChatIdentity.into());
                }
                // A replay after local clear/buffer eviction cannot resurrect a
                // persisted tombstone or its accounting contribution.
                if *deleted && !message.is_deleted {
                    authoritative.push(transaction.query_row(
                        "SELECT id, session_id, provider_message_id, platform, target_id, author_id,
                         author_name, author_avatar_url, author_badges_json, author_roles_json,
                         published_at, received_at, message_text, fragments_json, event_type,
                         amount_text, is_deleted, raw_provider_type, details_json, reply_json, first_message,
                         author_affiliation_json, author_verified, arrival_json FROM live_chat_messages WHERE id = ?1",
                        params![message.id], live_chat_message_from_row,
                    )?);
                    continue;
                }
            }
            transaction.execute(
                "INSERT INTO live_chat_messages (
                    id, session_id, provider_message_id, platform, target_id, author_id,
                    author_name, author_avatar_url, author_badges_json, author_roles_json,
                    published_at, received_at, message_text, fragments_json, event_type,
                    amount_text, is_deleted, raw_provider_type, details_json, reply_json, first_message,
                    author_affiliation_json, author_verified, arrival_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)
                 ON CONFLICT(id) DO UPDATE SET
                    target_id = excluded.target_id,
                    author_id = excluded.author_id,
                    author_name = excluded.author_name,
                    author_avatar_url = excluded.author_avatar_url,
                    author_badges_json = excluded.author_badges_json,
                    author_roles_json = excluded.author_roles_json,
                    published_at = excluded.published_at,
                    received_at = excluded.received_at,
                    message_text = excluded.message_text,
                    fragments_json = excluded.fragments_json,
                    event_type = excluded.event_type,
                    amount_text = excluded.amount_text,
                    is_deleted = excluded.is_deleted,
                    raw_provider_type = excluded.raw_provider_type,
                    details_json = excluded.details_json,
                    reply_json = excluded.reply_json,
                    first_message = excluded.first_message,
                    author_affiliation_json = excluded.author_affiliation_json,
                    author_verified = excluded.author_verified,
                    arrival_json = excluded.arrival_json",
                params![
                    message.id,
                    message.session_id,
                    message.provider_message_id,
                    stream_platform_id(message.platform),
                    message.target_id,
                    message.author_id,
                    message.author_name,
                    message.author_avatar_url,
                    serde_json::to_string(&message.author_badges)?,
                    serde_json::to_string(&message.author_roles)?,
                    message.published_at,
                    message.received_at,
                    message.message_text,
                    serde_json::to_string(&message.fragments)?,
                    serde_json::to_string(&message.event_type)?,
                    message.amount_text,
                    message.is_deleted,
                    message.raw_provider_type,
                    message
                        .details
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?,
                    message.reply.as_ref().map(serde_json::to_string).transpose()?,
                    message.first_message,
                    message
                        .author_affiliation
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?,
                    message.author_verified.map(LiveChatAuthorVerified::as_str),
                    message
                        .arrival
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?,
                ],
            )?;
            update_chat_totals(&transaction, message, owner.is_none())?;
            authoritative.push(message.clone());
        }
        transaction.commit()?;
        Ok(authoritative)
    }

    pub fn session_chat_totals(&self, session_id: &str) -> Result<Option<SessionChatTotals>> {
        let conn = self.lock()?;
        let payload = conn
            .query_row(
                "SELECT totals_json FROM session_chat_totals WHERE session_id = ?1",
                params![session_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        if let Some(payload) = payload {
            return Ok(Some(serde_json::from_str(&payload)?));
        }
        let exists = conn
            .query_row(
                "SELECT 1 FROM sessions WHERE id = ?1",
                params![session_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        Ok(exists.then(|| SessionChatTotals::LegacyUnavailable {
            session_id: session_id.to_string(),
        }))
    }

    /// Takes YouTube's part out of a session's support totals: the members,
    /// tips and anything else its own messages added. YouTube's gifts carry
    /// no gift group, so each message's part is the whole of what it added.
    pub fn remove_youtube_support(
        &self,
        session_id: &str,
        totals: &mut SessionChatTotals,
    ) -> Result<()> {
        let SessionChatTotals::Available {
            platforms,
            supporters,
            bits,
            tips,
            raids,
            ..
        } = totals
        else {
            return Ok(());
        };
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT contributions.contribution_json
             FROM live_chat_messages AS messages
             JOIN live_chat_contributions AS contributions
               ON contributions.message_id = messages.id
             WHERE messages.session_id = ?1 AND messages.platform = ?2",
        )?;
        let rows = statement.query_map(
            params![session_id, stream_platform_id(StreamPlatform::Youtube)],
            |row| row.get::<_, String>(0),
        )?;
        for row in rows {
            let part: ChatContribution = serde_json::from_str(&row?)?;
            *supporters = supporters.saturating_sub(part.supporters.unsigned_abs());
            *bits = bits.saturating_sub(part.bits.unsigned_abs());
            *raids = raids.saturating_sub(part.raids.unsigned_abs());
            if let Some(tip) = tips
                .iter_mut()
                .find(|tip| Some(&tip.currency) == part.currency.as_ref())
            {
                tip.amount_micros = tip
                    .amount_micros
                    .saturating_sub(part.amount_micros.unsigned_abs());
            }
        }
        tips.sort_by_key(|tip| std::cmp::Reverse(tip.amount_micros));
        platforms.retain(|platform| *platform != StreamPlatform::Youtube);
        Ok(())
    }

    /// Whether YouTube's numbers of a stream may still be sent anywhere: a
    /// YouTube account is connected, it was by the time the stream ended, and
    /// none was disconnected since the stream began. Disconnecting deletes the
    /// account row, so a reconnect, with the same channel or another, starts a
    /// new `connected_at` and brings no earlier stream's numbers back. That
    /// also covers a disconnect made in a version before
    /// [`YOUTUBE_DISCONNECTED_AT`].
    pub fn youtube_numbers_allowed(
        &self,
        started_at: chrono::DateTime<Utc>,
        ended_at: chrono::DateTime<Utc>,
    ) -> Result<bool> {
        let at = |value: &str| chrono::DateTime::parse_from_rfc3339(value).ok();
        let connected_at = {
            let conn = self.lock()?;
            conn.query_row(
                "SELECT connected_at FROM platform_accounts WHERE platform = ?1",
                params![stream_platform_id(StreamPlatform::Youtube)],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        };
        if !connected_at
            .as_deref()
            .and_then(at)
            .is_some_and(|connected_at| connected_at <= ended_at)
        {
            return Ok(false);
        }
        Ok(self
            .load_setting::<String>(YOUTUBE_DISCONNECTED_AT)?
            .is_none_or(|value| at(&value).is_some_and(|disconnected| disconnected < started_at)))
    }

    /// Every row of a session, oldest first (the memory pass reads a
    /// stream's chat after it ends, plan 225 D10; tests read it back).
    pub fn list_live_chat_messages(&self, session_id: &str) -> Result<Vec<LiveChatMessage>> {
        let conn = self.lock()?;
        self.live_chat_messages_for_session_locked(&conn, session_id)
    }

    /// Plan 249 S18: which of these message ids this session already
    /// persisted. A resumed show's provider redelivery older than the
    /// in-memory transcript is still a duplicate for commands, greetings and
    /// Sidekick. Chunked to stay under SQLite's parameter limit.
    pub fn existing_live_chat_message_ids(
        &self,
        session_id: &str,
        ids: &[String],
    ) -> Result<HashSet<String>> {
        let mut existing = HashSet::new();
        if ids.is_empty() {
            return Ok(existing);
        }
        let conn = self.lock()?;
        for chunk in ids.chunks(400) {
            let placeholders = vec!["?"; chunk.len()].join(", ");
            let sql = format!(
                "SELECT id FROM live_chat_messages WHERE session_id = ? AND id IN ({placeholders})"
            );
            let mut statement = conn.prepare(&sql)?;
            let parameters = std::iter::once(session_id).chain(chunk.iter().map(String::as_str));
            let rows =
                statement.query_map(params_from_iter(parameters), |row| row.get::<_, String>(0))?;
            for row in rows {
                existing.insert(row?);
            }
        }
        Ok(existing)
    }

    /// Which of these authors already chatted in an earlier session, as
    /// `platform:author_id` keys (plan 055, the first-time-chatter marker).
    pub fn live_chat_returning_authors(
        &self,
        current_session_id: &str,
        authors: &[(StreamPlatform, String)],
    ) -> Result<HashSet<String>> {
        let mut returning = HashSet::new();
        if authors.is_empty() {
            return Ok(returning);
        }
        let conn = self.lock()?;
        let mut by_platform: std::collections::BTreeMap<String, Vec<&str>> =
            std::collections::BTreeMap::new();
        for (platform, author_id) in authors {
            by_platform
                .entry(stream_platform_id(*platform).to_string())
                .or_default()
                .push(author_id.as_str());
        }
        for (platform_id, author_ids) in by_platform {
            // Stay far below SQLite's bound-parameter limit.
            for chunk in author_ids.chunks(400) {
                let placeholders = (0..chunk.len())
                    .map(|index| format!("?{}", index + 3))
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut statement = conn.prepare(&format!(
                    "SELECT DISTINCT author_id FROM live_chat_messages
                     WHERE platform = ?1 AND session_id != ?2 AND author_id IN ({placeholders})"
                ))?;
                let mut values: Vec<&dyn rusqlite::ToSql> = vec![&platform_id, &current_session_id];
                for author_id in chunk {
                    values.push(author_id);
                }
                let rows = statement.query_map(values.as_slice(), |row| row.get::<_, String>(0))?;
                for author_id in rows {
                    returning.insert(format!("{platform_id}:{}", author_id?));
                }
            }
        }
        Ok(returning)
    }

    pub fn list_live_chat_messages_page(
        &self,
        session_id: &str,
        cursor: Option<&str>,
        requested_limit: usize,
    ) -> Result<LiveChatMessagesPage> {
        let limit = requested_limit.clamp(1, 200);
        let query_limit = i64::try_from(limit.saturating_add(1)).unwrap_or(201);
        let conn = self.lock()?;
        let mut messages = if let Some(cursor) = cursor {
            let (received_at, id) = parse_live_chat_cursor(cursor)?;
            let mut statement = conn.prepare(
                "SELECT id, session_id, provider_message_id, platform, target_id, author_id,
                        author_name, author_avatar_url, author_badges_json, author_roles_json,
                        published_at, received_at, message_text, fragments_json, event_type,
                        amount_text, is_deleted, raw_provider_type, details_json, reply_json, first_message,
                        author_affiliation_json, author_verified, arrival_json
                 FROM live_chat_messages
                 WHERE session_id = ?1
                   AND (received_at < ?2 OR (received_at = ?2 AND id < ?3))
                 ORDER BY received_at DESC, id DESC
                 LIMIT ?4",
            )?;
            statement
                .query_map(
                    params![session_id, received_at, id, query_limit],
                    live_chat_message_from_row,
                )?
                .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            let mut statement = conn.prepare(
                "SELECT id, session_id, provider_message_id, platform, target_id, author_id,
                        author_name, author_avatar_url, author_badges_json, author_roles_json,
                        published_at, received_at, message_text, fragments_json, event_type,
                        amount_text, is_deleted, raw_provider_type, details_json, reply_json, first_message,
                        author_affiliation_json, author_verified, arrival_json
                 FROM live_chat_messages
                 WHERE session_id = ?1
                 ORDER BY received_at DESC, id DESC
                 LIMIT ?2",
            )?;
            statement
                .query_map(params![session_id, query_limit], live_chat_message_from_row)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        let has_older = messages.len() > limit;
        messages.truncate(limit);
        let next_cursor = has_older
            .then(|| messages.last().map(live_chat_cursor))
            .flatten();
        messages.reverse();
        Ok(LiveChatMessagesPage {
            messages,
            next_cursor,
        })
    }

    /// Internal consumers that need a wider session sample still page through
    /// SQLite and declare an explicit ceiling; no caller can materialize an
    /// unbounded table by accident.
    pub fn list_live_chat_messages_recent(
        &self,
        session_id: &str,
        requested_limit: usize,
    ) -> Result<Vec<LiveChatMessage>> {
        let limit = requested_limit.clamp(1, 5_000);
        let mut messages = Vec::with_capacity(limit.min(500));
        let mut cursor = None;
        while messages.len() < limit {
            let page = self.list_live_chat_messages_page(
                session_id,
                cursor.as_deref(),
                (limit - messages.len()).min(200),
            )?;
            messages.splice(0..0, page.messages);
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        Ok(messages)
    }

    pub fn save_chat_send_operation(&self, operation: &CommentsSendOperation) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO live_chat_send_operations (
                id, session_id, message_text, phase_json, destinations_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                phase_json = excluded.phase_json,
                destinations_json = excluded.destinations_json,
                updated_at = excluded.updated_at",
            params![
                operation.id,
                operation.session_id,
                operation.text,
                serde_json::to_string(&operation.phase)?,
                serde_json::to_string(&operation.destinations)?,
                operation.created_at,
                operation.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_chat_send_operation(&self, id: &str) -> Result<Option<CommentsSendOperation>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, session_id, message_text, phase_json, destinations_json, created_at, updated_at
             FROM live_chat_send_operations WHERE id = ?1",
            params![id],
            chat_send_operation_from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn latest_chat_send_operation(
        &self,
        session_id: &str,
    ) -> Result<Option<CommentsSendOperation>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, session_id, message_text, phase_json, destinations_json, created_at, updated_at
             FROM live_chat_send_operations
             WHERE session_id = ?1
             ORDER BY created_at DESC, id DESC
             LIMIT 1",
            params![session_id],
            chat_send_operation_from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_chat_send_operations(
        &self,
        session_id: &str,
    ) -> Result<Vec<CommentsSendOperation>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT id, session_id, message_text, phase_json, destinations_json, created_at, updated_at
             FROM live_chat_send_operations
             WHERE session_id = ?1
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = statement.query_map(params![session_id], chat_send_operation_from_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    // --- Chat moderation operations (plan 140 S4) -----------------------------------

    pub fn save_chat_moderation_operation(&self, operation: &ModerationOperation) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO live_chat_moderation_operations (
                id, session_id, message_id, platform, target_id, provider_message_id,
                author_name, excerpt, source_json, reason, phase_json, confirm_mode_json,
                requires_explicit_confirm, confirm_by, execute_at, outcome, outcome_code_json,
                attempts, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)
             ON CONFLICT(id) DO UPDATE SET
                phase_json = excluded.phase_json,
                confirm_by = excluded.confirm_by,
                execute_at = excluded.execute_at,
                outcome = excluded.outcome,
                outcome_code_json = excluded.outcome_code_json,
                attempts = excluded.attempts,
                updated_at = excluded.updated_at",
            params![
                operation.operation_id,
                operation.session_id,
                operation.message_id,
                stream_platform_id(operation.platform),
                operation.target_id,
                operation.provider_message_id,
                operation.author_name,
                operation.excerpt,
                serde_json::to_string(&operation.source)?,
                operation.reason,
                serde_json::to_string(&operation.phase)?,
                serde_json::to_string(&operation.confirm_mode)?,
                operation.requires_explicit_confirm,
                operation.confirm_by,
                operation.execute_at,
                operation.outcome,
                operation
                    .outcome_code
                    .map(|code| serde_json::to_string(&code))
                    .transpose()?,
                i64::from(operation.attempts),
                operation.created_at,
                operation.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_chat_moderation_operation(&self, id: &str) -> Result<Option<ModerationOperation>> {
        let conn = self.lock()?;
        conn.query_row(
            &format!(
                "SELECT {CHAT_MODERATION_OPERATION_COLUMNS}
                 FROM live_chat_moderation_operations WHERE id = ?1"
            ),
            params![id],
            chat_moderation_operation_from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Newest first, at most `limit` (clamped to 1..=1000).
    pub fn list_chat_moderation_operations(
        &self,
        session_id: &str,
        limit: usize,
    ) -> Result<Vec<ModerationOperation>> {
        let limit = i64::try_from(limit.clamp(1, 1_000)).unwrap_or(200);
        let conn = self.lock()?;
        let mut statement = conn.prepare(&format!(
            "SELECT {CHAT_MODERATION_OPERATION_COLUMNS}
             FROM live_chat_moderation_operations
             WHERE session_id = ?1
             ORDER BY created_at DESC, id DESC
             LIMIT ?2"
        ))?;
        let rows = statement.query_map(
            params![session_id, limit],
            chat_moderation_operation_from_row,
        )?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    /// The restart sweep (plan 140): never act on a removal after a restart.
    /// Returns `(cancelled pending, executing marked delivery unknown)`.
    pub fn reconcile_orphaned_chat_moderation_operations(&self) -> Result<(usize, usize)> {
        let pending = serde_json::to_string(&ModerationPhase::PendingConfirm)?;
        let executing = serde_json::to_string(&ModerationPhase::Executing)?;
        let operations = {
            let conn = self.lock()?;
            let mut statement = conn.prepare(&format!(
                "SELECT {CHAT_MODERATION_OPERATION_COLUMNS}
                 FROM live_chat_moderation_operations
                 WHERE phase_json = ?1 OR phase_json = ?2"
            ))?;
            let rows = statement.query_map(
                params![pending, executing],
                chat_moderation_operation_from_row,
            )?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let now = Utc::now().to_rfc3339();
        let mut cancelled = 0;
        let mut unknown = 0;
        for mut operation in operations {
            match operation.phase {
                ModerationPhase::PendingConfirm => {
                    operation.phase = ModerationPhase::Cancelled;
                    operation.outcome =
                        Some(crate::live_chat_moderation::RESTART_CANCELLED_OUTCOME.to_string());
                    cancelled += 1;
                }
                ModerationPhase::Executing => {
                    operation.phase = ModerationPhase::DeliveryUnknown;
                    operation.outcome =
                        Some(crate::live_chat_moderation::RESTART_UNKNOWN_OUTCOME.to_string());
                    unknown += 1;
                }
                _ => continue,
            }
            operation.updated_at = now.clone();
            self.save_chat_moderation_operation(&operation)?;
        }
        Ok((cancelled, unknown))
    }

    /// One persisted chat row by its app id, whatever its session.
    pub fn get_live_chat_message(&self, id: &str) -> Result<Option<LiveChatMessage>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, session_id, provider_message_id, platform, target_id, author_id,
                    author_name, author_avatar_url, author_badges_json, author_roles_json,
                    published_at, received_at, message_text, fragments_json, event_type,
                    amount_text, is_deleted, raw_provider_type, details_json, reply_json, first_message,
                    author_affiliation_json, author_verified, arrival_json
             FROM live_chat_messages WHERE id = ?1",
            params![id],
            live_chat_message_from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn reconcile_orphaned_chat_send_operations(&self) -> Result<usize> {
        let sending = serde_json::to_string(&CommentsSendOperationPhase::Sending)?;
        let operations = {
            let conn = self.lock()?;
            let mut statement = conn.prepare(
                "SELECT id, session_id, message_text, phase_json, destinations_json, created_at, updated_at
                 FROM live_chat_send_operations WHERE phase_json = ?1",
            )?;
            let rows = statement.query_map(params![sending], chat_send_operation_from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let count = operations.len();
        let now = Utc::now().to_rfc3339();
        for mut operation in operations {
            operation.mark_interrupted_unknown(now.clone());
            self.save_chat_send_operation(&operation)?;
        }
        Ok(count)
    }

    /// Old Publish rows stay readable (sessions.list, the support bundle);
    /// nothing writes new ones since plan 119, so this is a test fixture.
    #[cfg(test)]
    pub fn save_ai_artifact(
        &self,
        session_id: &str,
        kind: AiArtifactKind,
        status: AiArtifactStatus,
        content: serde_json::Value,
        file_path: Option<String>,
    ) -> Result<AiArtifact> {
        let artifact = AiArtifact {
            id: Uuid::new_v4().to_string(),
            session_id: session_id.to_string(),
            kind,
            status,
            content,
            file_path,
            created_at: Utc::now().to_rfc3339(),
        };
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO ai_artifacts (
                id, session_id, kind, status, content_json, file_path, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                artifact.id,
                artifact.session_id,
                serde_json::to_string(&artifact.kind)?,
                serde_json::to_string(&artifact.status)?,
                serde_json::to_string(&artifact.content)?,
                artifact.file_path,
                artifact.created_at,
            ],
        )?;
        Ok(artifact)
    }

    pub fn list_ai_artifacts_page(
        &self,
        session_id: &str,
        cursor: Option<&str>,
        requested_limit: usize,
    ) -> Result<SessionAiArtifactsPage> {
        let limit = requested_limit.clamp(1, 120);
        let query_limit = i64::try_from(limit.saturating_add(1)).unwrap_or(121);
        let (cursor_created_at, cursor_id) = cursor
            .map(parse_session_detail_cursor)
            .transpose()?
            .map(|(created_at, id)| (Some(created_at), Some(id)))
            .unwrap_or((None, None));
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT id, session_id, kind, status, content_json, file_path, created_at
             FROM ai_artifacts
             WHERE session_id = ?1
               AND (
                    ?2 IS NULL
                    OR created_at < ?2
                    OR (created_at = ?2 AND id < ?3)
               )
             ORDER BY created_at DESC, id DESC
             LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![session_id, cursor_created_at, cursor_id, query_limit],
            ai_artifact_from_row,
        )?;
        let mut artifacts = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        let has_older = artifacts.len() > limit;
        artifacts.truncate(limit);
        let next_cursor = has_older
            .then(|| {
                artifacts
                    .last()
                    .map(|artifact| session_detail_cursor(&artifact.created_at, &artifact.id))
            })
            .flatten();
        artifacts.reverse();
        Ok(SessionAiArtifactsPage {
            artifacts,
            next_cursor,
        })
    }

    pub fn list_health_events(&self, session_id: &str) -> Result<Vec<HealthEvent>> {
        let conn = self.lock()?;
        self.health_events_for_session_locked(&conn, session_id)
    }

    pub fn list_health_events_page(
        &self,
        session_id: &str,
        cursor: Option<&str>,
        requested_limit: usize,
    ) -> Result<SessionHealthEventsPage> {
        let limit = requested_limit.clamp(1, 120);
        let query_limit = i64::try_from(limit.saturating_add(1)).unwrap_or(121);
        let (cursor_created_at, cursor_id) = cursor
            .map(parse_session_detail_cursor)
            .transpose()?
            .map(|(created_at, id)| (Some(created_at), Some(id)))
            .unwrap_or((None, None));
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT id, session_id, level, code, message, permission_pane, created_at
             FROM health_events
             WHERE session_id = ?1
               AND (
                    ?2 IS NULL
                    OR created_at < ?2
                    OR (created_at = ?2 AND id < ?3)
               )
             ORDER BY created_at DESC, id DESC
             LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![session_id, cursor_created_at, cursor_id, query_limit],
            health_event_from_row,
        )?;
        let mut events = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        let has_older = events.len() > limit;
        events.truncate(limit);
        let next_cursor = has_older
            .then(|| {
                events
                    .last()
                    .map(|event| session_detail_cursor(&event.created_at, &event.id))
            })
            .flatten();
        events.reverse();
        Ok(SessionHealthEventsPage {
            events,
            next_cursor,
        })
    }

    pub fn add_health_event(
        &self,
        session_id: Option<&str>,
        level: HealthLevel,
        code: &str,
        message: &str,
    ) -> Result<HealthEvent> {
        let event = Self::new_health_event(session_id, level, code, message);
        self.insert_health_event(&event)?;
        Ok(event)
    }

    /// The event alone, dated now, for a caller that stores it later
    /// ([`Self::insert_health_event`]).
    pub fn new_health_event(
        session_id: Option<&str>,
        level: HealthLevel,
        code: &str,
        message: &str,
    ) -> HealthEvent {
        let message = &crate::state::redact_stream_urls(message);
        HealthEvent {
            id: Uuid::new_v4().to_string(),
            session_id: session_id.map(str::to_string),
            level,
            code: code.to_string(),
            message: message.to_string(),
            permission_pane: permission_pane_for_log(code, message),
            created_at: Utc::now().to_rfc3339(),
        }
    }

    /// Stores one note. A note without a session (Clips, live captions, a
    /// talk show) goes with no session's delete, so storing one also removes
    /// the oldest beyond [`SESSIONLESS_HEALTH_EVENTS_MAX_ROWS`].
    pub fn insert_health_event(&self, event: &HealthEvent) -> Result<()> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        transaction.execute(
            "INSERT INTO health_events (id, session_id, level, code, message, permission_pane, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                event.id,
                event.session_id,
                serde_json::to_string(&event.level)?,
                event.code,
                event.message,
                event
                    .permission_pane
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                event.created_at,
            ],
        )?;
        if event.session_id.is_none() {
            prune_sessionless_health_events_locked(&transaction)?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn add_session_log(
        &self,
        session_id: &str,
        level: HealthLevel,
        code: &str,
        message: &str,
        source_id: Option<&str>,
    ) -> Result<SessionLogEntry> {
        let message = &crate::state::redact_stream_urls(message);
        let permission_pane = permission_pane_for_log(code, message);
        let entry = SessionLogEntry {
            id: Uuid::new_v4().to_string(),
            session_id: session_id.to_string(),
            level,
            code: code.to_string(),
            message: message.to_string(),
            source_id: source_id.map(str::to_string),
            permission_pane,
            created_at: Utc::now().to_rfc3339(),
        };
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO session_logs (
                id, session_id, level, code, message, source_id, permission_pane, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                entry.id,
                entry.session_id,
                serde_json::to_string(&entry.level)?,
                entry.code,
                entry.message,
                entry.source_id,
                entry
                    .permission_pane
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                entry.created_at,
            ],
        )?;
        Ok(entry)
    }

    pub fn list_session_logs_page(
        &self,
        session_id: &str,
        cursor: Option<&str>,
        requested_limit: usize,
    ) -> Result<SessionLogsPage> {
        let limit = requested_limit.clamp(1, 120);
        let query_limit = i64::try_from(limit.saturating_add(1)).unwrap_or(121);
        let (cursor_created_at, cursor_id) = cursor
            .map(parse_session_detail_cursor)
            .transpose()?
            .map(|(created_at, id)| (Some(created_at), Some(id)))
            .unwrap_or((None, None));
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT id, session_id, level, code, message, source_id, permission_pane, created_at
             FROM session_logs
             WHERE session_id = ?1
               AND (
                    ?2 IS NULL
                    OR created_at < ?2
                    OR (created_at = ?2 AND id < ?3)
               )
             ORDER BY created_at DESC, id DESC
             LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![session_id, cursor_created_at, cursor_id, query_limit],
            session_log_entry_from_row,
        )?;
        let mut entries = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        let has_older = entries.len() > limit;
        entries.truncate(limit);
        let next_cursor = has_older
            .then(|| {
                entries
                    .last()
                    .map(|entry| session_detail_cursor(&entry.created_at, &entry.id))
            })
            .flatten();
        entries.reverse();
        Ok(SessionLogsPage {
            entries,
            next_cursor,
        })
    }

    /// The latest `limit` log messages with `code` for a session, oldest first.
    pub fn list_session_log_messages(
        &self,
        session_id: &str,
        code: &str,
        limit: usize,
    ) -> Result<Vec<String>> {
        let limit = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT message FROM session_logs
             WHERE session_id = ?1 AND code = ?2
             ORDER BY created_at DESC, id DESC
             LIMIT ?3",
        )?;
        let rows = statement.query_map(params![session_id, code, limit], |row| {
            row.get::<_, String>(0)
        })?;
        let mut messages = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        messages.reverse();
        Ok(messages)
    }

    pub fn list_sessions(&self, limit: usize) -> Result<Vec<SessionSummary>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, title, started_at, ended_at, status, mode, output_path, mp4_path,
                    stream_preset, container, duration_ms, sources_json, layout_json,
                    diagnostics_json, file_size_bytes, derived_from_session_id, source_title,
                    processing_kind, finalization_state, finalization_error,
                    (SELECT source_session_id FROM clean_cut_jobs
                      WHERE clean_cut_jobs.output_session_id = sessions.id
                      ORDER BY clean_cut_jobs.updated_at DESC, clean_cut_jobs.id DESC
                      LIMIT 1),
                    (SELECT mode FROM clean_cut_jobs
                      WHERE clean_cut_jobs.output_session_id = sessions.id
                      ORDER BY clean_cut_jobs.updated_at DESC, clean_cut_jobs.id DESC
                      LIMIT 1)
             FROM sessions
             WHERE library_hidden = 0
             ORDER BY started_at DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            let id: String = row.get(0)?;
            let sources_json: String = row.get(11)?;
            let layout_json: String = row.get(12)?;
            let diagnostics_json: Option<String> = row.get(13)?;
            Ok((
                id,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, Option<i64>>(10)?,
                sources_json,
                layout_json,
                diagnostics_json,
                row.get::<_, Option<i64>>(14)?,
                row.get::<_, Option<String>>(15)?,
                row.get::<_, Option<String>>(16)?,
                row.get::<_, Option<String>>(17)?,
                row.get::<_, Option<String>>(18)?,
                row.get::<_, Option<String>>(19)?,
                row.get::<_, Option<String>>(20)?,
                row.get::<_, Option<String>>(21)?,
            ))
        })?;

        let mut sessions = Vec::new();
        for row in rows {
            let (
                id,
                title,
                started_at,
                ended_at,
                status,
                mode,
                output_path,
                mp4_path,
                stream_preset,
                container,
                duration_ms,
                sources_json,
                layout_json,
                diagnostics_json,
                stored_file_size,
                derived_from_session_id,
                source_title,
                processing_kind,
                finalization_state,
                finalization_error,
                clean_cut_of_session_id,
                clean_cut_mode,
            ) = row?;

            // Size truth (Library rewrite L1): stat the VISIBLE file live while
            // it exists (repairs and MP4 exports change it), fall back to the
            // last-known size when it has gone missing, and write changes back
            // so missing-file rows keep a truthful number. A stat is microseconds;
            // 200 rows cost less than a frame.
            let visible_path = mp4_path.as_deref().or(output_path.as_deref());
            let live_size = visible_path
                .and_then(|path| std::fs::metadata(path).ok())
                .map(|metadata| metadata.len() as i64);
            let file_size_bytes = live_size.or(stored_file_size);
            if live_size.is_some() && live_size != stored_file_size {
                let _ = conn.execute(
                    "UPDATE sessions SET file_size_bytes = ?2 WHERE id = ?1",
                    params![id, live_size],
                );
            }
            let layout: LayoutSettings = serde_json::from_str(&layout_json)?;
            let recorded_sources = serde_json::from_str(&sources_json).ok();
            let scene_label = session_scene_label(
                &layout,
                recorded_sources.as_ref(),
                stream_preset.as_deref(),
                &mode,
            );

            sessions.push(SessionSummary {
                file_size_bytes,
                scene_label,
                health_events: self.health_events_for_session_locked(&conn, &id)?,
                session_logs: self.session_logs_for_session_locked(&conn, &id)?,
                ai_artifacts: self.ai_artifacts_for_session_locked(&conn, &id)?,
                comment_count: self.live_chat_message_count_for_session_locked(&conn, &id)?,
                derived_from_session_id,
                source_title,
                processing_kind: normalized_processing_kind(processing_kind),
                clean_cut_of_session_id,
                clean_cut_mode,
                finalization_state: crate::recording_finalization::finalization_state_from_column(
                    finalization_state.as_deref(),
                ),
                finalization_error,
                quality_status: self.latest_quality_status_for_session_locked(
                    &conn,
                    output_path.as_deref(),
                    mp4_path.as_deref(),
                )?,
                id,
                title,
                started_at,
                ended_at,
                status,
                mode,
                output_path,
                mp4_path,
                stream_preset,
                container: normalized_session_container(container),
                duration_ms,
                final_diagnostics: diagnostics_json
                    .as_deref()
                    .and_then(|value| serde_json::from_str(value).ok()),
                sources: serde_json::from_str(&sources_json)?,
                layout,
            });
        }

        Ok(sessions)
    }

    /// The one statement behind [`Self::list_session_items_page`]: `?1`/`?2`
    /// are the cursor's `started_at`/`id` (NULL on the first page), `?3` the
    /// page size plus one. Every history CTE makes `page_sessions` the left
    /// table of a CROSS JOIN, which SQLite never reorders: the page stays the
    /// outer loop, so each count is an index search for the page's own rows
    /// instead of a scan of the user's whole history (plan 191).
    const SESSION_LIST_PAGE_SQL: &str = "WITH
                page_sessions AS (
                    SELECT id, title, started_at, ended_at, status, mode, output_path, mp4_path,
                           stream_preset, container, duration_ms, layout_json, file_size_bytes,
                           derived_from_session_id, source_title, processing_kind,
                           finalization_state, finalization_error, sources_json,
                           take_id, recording_role, interruption_recovery, source_label,
                           sound_missing_ms
                    FROM sessions
                    WHERE library_hidden = 0
                      AND (
                           ?1 IS NULL
                           OR started_at < ?1
                           OR (started_at = ?1 AND id < ?2)
                      )
                    ORDER BY started_at DESC, id DESC
                    LIMIT ?3
                ),
                health_counts AS (
                    SELECT health_events.session_id, COUNT(*) AS count
                    FROM page_sessions
                    CROSS JOIN health_events ON page_sessions.id = health_events.session_id
                    GROUP BY health_events.session_id
                ),
                log_counts AS (
                    SELECT session_logs.session_id, COUNT(*) AS count
                    FROM page_sessions
                    CROSS JOIN session_logs ON page_sessions.id = session_logs.session_id
                    GROUP BY session_logs.session_id
                ),
                artifact_summaries AS (
                    SELECT ai_artifacts.session_id, COUNT(*) AS count,
                           GROUP_CONCAT(
                               DISTINCT CASE
                                   WHEN ai_artifacts.status = '\"ready\"'
                                   THEN ai_artifacts.kind
                               END
                           )
                               AS ready_kinds
                    FROM page_sessions
                    CROSS JOIN ai_artifacts ON page_sessions.id = ai_artifacts.session_id
                    GROUP BY ai_artifacts.session_id
                ),
                comment_counts AS (
                    SELECT live_chat_messages.session_id, COUNT(*) AS count
                    FROM page_sessions
                    CROSS JOIN live_chat_messages ON page_sessions.id = live_chat_messages.session_id
                    GROUP BY live_chat_messages.session_id
                ),
                quality_candidate_values AS (
                    SELECT page_sessions.id AS session_id, repair_jobs.outcome_json,
                           repair_jobs.status AS job_status, repair_jobs.reason,
                           repair_jobs.updated_at, repair_jobs.created_at, repair_jobs.id,
                           CASE
                               WHEN repair_jobs.file_path = page_sessions.mp4_path THEN 0
                               ELSE 1
                           END AS path_priority,
                           CASE
                               WHEN json_valid(repair_jobs.outcome_json)
                               THEN json_extract(repair_jobs.outcome_json, '$.status')
                               ELSE NULL
                           END AS gate_status,
                           CASE
                               WHEN json_valid(repair_jobs.outcome_json)
                               THEN CASE
                                   WHEN json_type(repair_jobs.outcome_json) = 'object'
                                    AND (
                                        (
                                            json_extract(repair_jobs.outcome_json, '$.status') = 'ready'
                                            AND json_type(repair_jobs.outcome_json, '$.path') = 'text'
                                        )
                                        OR (
                                            json_extract(repair_jobs.outcome_json, '$.status') = 'repaired'
                                            AND json_type(repair_jobs.outcome_json, '$.path') = 'text'
                                            AND json_type(repair_jobs.outcome_json, '$.interpolated')
                                                IN ('true', 'false')
                                        )
                                        OR (
                                            json_extract(repair_jobs.outcome_json, '$.status') = 'not-hundred-percent'
                                            AND json_type(repair_jobs.outcome_json, '$.path') = 'text'
                                            AND json_type(repair_jobs.outcome_json, '$.reasons') = 'array'
                                            AND NOT EXISTS (
                                                SELECT 1
                                                FROM json_each(
                                                    repair_jobs.outcome_json,
                                                    '$.reasons'
                                                ) AS reason
                                                WHERE reason.type <> 'text'
                                            )
                                            AND (
                                                json_type(
                                                    repair_jobs.outcome_json,
                                                    '$.needs_attention'
                                                ) IS NULL
                                                OR json_type(
                                                    repair_jobs.outcome_json,
                                                    '$.needs_attention'
                                                ) IN ('true', 'false')
                                            )
                                        )
                                        OR (
                                            json_extract(repair_jobs.outcome_json, '$.status') = 'failed'
                                            AND json_type(repair_jobs.outcome_json, '$.path') = 'text'
                                            AND json_type(repair_jobs.outcome_json, '$.reason') = 'text'
                                        )
                                    )
                                   THEN 1
                                   ELSE 0
                               END
                               ELSE 0
                           END AS gate_status_valid
                    FROM page_sessions
                    CROSS JOIN repair_jobs
                      ON repair_jobs.file_path = page_sessions.output_path
                      OR repair_jobs.file_path = page_sessions.mp4_path
                    WHERE repair_jobs.status IN ('completed', 'running')
                      AND repair_jobs.outcome_json IS NOT NULL
                ),
                quality_candidates AS (
                    SELECT session_id, outcome_json,
                           ROW_NUMBER() OVER (
                               PARTITION BY session_id
                               ORDER BY updated_at DESC, path_priority ASC,
                                        created_at DESC, id DESC
                           ) AS rank
                    FROM quality_candidate_values
                    WHERE gate_status_valid = 1
                      AND NOT (
                          gate_status IN ('ready', 'repaired')
                          AND (job_status = 'running' OR COALESCE(reason, '') <> '')
                      )
                ),
                clean_cut_outputs AS (
                    SELECT output_session_id, source_session_id, mode
                    FROM (
                        SELECT clean_cut_jobs.output_session_id,
                               clean_cut_jobs.source_session_id, clean_cut_jobs.mode,
                               ROW_NUMBER() OVER (
                                   PARTITION BY clean_cut_jobs.output_session_id
                                   ORDER BY clean_cut_jobs.updated_at DESC,
                                            clean_cut_jobs.id DESC
                               ) AS rank
                        FROM page_sessions
                        CROSS JOIN clean_cut_jobs
                          ON page_sessions.id = clean_cut_jobs.output_session_id
                    ) WHERE rank = 1
                )
             SELECT page_sessions.id, page_sessions.title, page_sessions.started_at,
                    page_sessions.ended_at, page_sessions.status, page_sessions.mode,
                    page_sessions.output_path, page_sessions.mp4_path,
                    page_sessions.stream_preset, page_sessions.container,
                    page_sessions.duration_ms, page_sessions.layout_json,
                    page_sessions.file_size_bytes, page_sessions.derived_from_session_id,
                    page_sessions.source_title, page_sessions.processing_kind,
                    quality_candidates.outcome_json,
                    COALESCE(health_counts.count, 0), COALESCE(log_counts.count, 0),
                    COALESCE(artifact_summaries.count, 0), artifact_summaries.ready_kinds,
                    COALESCE(comment_counts.count, 0),
                    page_sessions.finalization_state, page_sessions.finalization_error,
                    clean_cut_outputs.source_session_id, clean_cut_outputs.mode,
                    page_sessions.sources_json,
                    page_sessions.take_id, page_sessions.recording_role,
                    page_sessions.interruption_recovery, page_sessions.source_label,
                    (
                        SELECT EXISTS (
                            SELECT 1 FROM sessions AS main
                            WHERE main.id = own.take_id
                              AND main.recording_role = 'combined'
                              AND main.library_hidden = 0
                              AND main.status = 'completed'
                              AND COALESCE(main.finalization_state, 'finalized') = 'finalized'
                              AND COALESCE(main.interruption_recovery, 'none') = 'none'
                              AND COALESCE(main.output_path, main.mp4_path) IS NOT NULL
                              -- A check found something missing in the file,
                              -- or couldn't read it.
                              AND NOT EXISTS (
                                  SELECT 1 FROM repair_jobs
                                  WHERE repair_jobs.file_path IN (main.output_path, main.mp4_path)
                                    AND (
                                        repair_jobs.status = 'failed'
                                        OR (
                                            json_valid(repair_jobs.outcome_json)
                                            AND (
                                                json_extract(
                                                    repair_jobs.outcome_json, '$.needs_attention'
                                                ) = 1
                                                OR json_extract(
                                                    repair_jobs.outcome_json, '$.status'
                                                ) = 'failed'
                                            )
                                        )
                                    )
                              )
                        )
                        FROM sessions AS own
                        WHERE own.id = page_sessions.id
                          AND own.recording_role IN ('screen', 'camera')
                          AND json_valid(own.diagnostics_json)
                          AND json_extract(own.diagnostics_json, '$.sourceIsoOutcome') = 'shed'
                    ),
                    page_sessions.sound_missing_ms
             FROM page_sessions
             LEFT JOIN health_counts ON health_counts.session_id = page_sessions.id
             LEFT JOIN log_counts ON log_counts.session_id = page_sessions.id
             LEFT JOIN artifact_summaries ON artifact_summaries.session_id = page_sessions.id
             LEFT JOIN comment_counts ON comment_counts.session_id = page_sessions.id
             LEFT JOIN quality_candidates
                    ON quality_candidates.session_id = page_sessions.id
                   AND quality_candidates.rank = 1
             LEFT JOIN clean_cut_outputs
                    ON clean_cut_outputs.output_session_id = page_sessions.id
             ORDER BY page_sessions.started_at DESC, page_sessions.id DESC";

    /// Return one bounded Library page with a fixed SQL statement count.
    /// Histories are represented only by counts/ready-kind summaries and are
    /// loaded through their dedicated detail endpoints when a row is opened.
    pub fn list_session_items_page(
        &self,
        cursor: Option<&str>,
        requested_limit: usize,
    ) -> Result<SessionListPage> {
        let limit = requested_limit.clamp(1, 200);
        let query_limit = i64::try_from(limit.saturating_add(1)).unwrap_or(201);
        let (cursor_started_at, cursor_id) = cursor
            .map(parse_session_list_cursor)
            .transpose()?
            .map(|(started_at, id)| (Some(started_at), Some(id)))
            .unwrap_or((None, None));

        let conn = self.lock()?;
        let mut statement = conn.prepare(Self::SESSION_LIST_PAGE_SQL)?;

        let rows =
            statement.query_map(params![cursor_started_at, cursor_id, query_limit], |row| {
                let layout_json: String = row.get(11)?;
                let stream_preset: Option<String> = row.get(8)?;
                let mode: String = row.get(5)?;
                let layout: LayoutSettings =
                    serde_json::from_str(&layout_json).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            11,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?;
                let ready_kinds: Option<String> = row.get(20)?;
                let ready_ai_artifact_kinds = ready_kinds
                    .as_deref()
                    .into_iter()
                    .flat_map(|value| value.split(','))
                    .filter_map(|value| serde_json::from_str(value).ok())
                    .collect();
                let quality_json: Option<String> = row.get(16)?;
                let sources: Option<crate::protocol::SourceSelection> = row
                    .get::<_, Option<String>>(26)?
                    .and_then(|json| serde_json::from_str(&json).ok());
                let voice_only = session_is_voice_take(sources.as_ref(), &mode);
                Ok(SessionListItem {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    started_at: row.get(2)?,
                    ended_at: row.get(3)?,
                    status: row.get(4)?,
                    mode: mode.clone(),
                    output_path: row.get(6)?,
                    mp4_path: row.get(7)?,
                    stream_preset: stream_preset.clone(),
                    container: normalized_session_container(row.get(9)?),
                    duration_ms: row.get(10)?,
                    file_size_bytes: row.get(12)?,
                    scene_label: session_scene_label(
                        &layout,
                        sources.as_ref(),
                        stream_preset.as_deref(),
                        &mode,
                    ),
                    quality_status: quality_json
                        .as_deref()
                        .and_then(|value| serde_json::from_str(value).ok()),
                    health_event_count: row.get::<_, i64>(17)?.max(0) as u64,
                    session_log_count: row.get::<_, i64>(18)?.max(0) as u64,
                    ai_artifact_count: row.get::<_, i64>(19)?.max(0) as u64,
                    ready_ai_artifact_kinds,
                    comment_count: row.get::<_, i64>(21)?.max(0) as u64,
                    derived_from_session_id: row.get(13)?,
                    source_title: row.get(14)?,
                    processing_kind: normalized_processing_kind(row.get(15)?),
                    clean_cut_of_session_id: row.get(24)?,
                    // Electron knows these as closed sets: a value a newer app
                    // wrote into the shared profile lists as none.
                    clean_cut_mode: row
                        .get::<_, Option<String>>(25)?
                        .filter(|value| matches!(value.as_str(), "clean" | "condensed")),
                    finalization_state:
                        crate::recording_finalization::finalization_state_from_column(
                            row.get::<_, Option<String>>(22)?.as_deref(),
                        ),
                    finalization_progress_percent: None,
                    finalization_error: row.get(23)?,
                    take_id: row.get(27)?,
                    recording_role: row
                        .get::<_, Option<String>>(28)?
                        .filter(|value| matches!(value.as_str(), "combined" | "screen" | "camera")),
                    source_label: row.get(30)?,
                    interruption_recovery: row
                        .get::<_, Option<String>>(29)?
                        .filter(|value| matches!(value.as_str(), "recovered" | "failed")),
                    voice_only,
                    ended_early: row
                        .get::<_, Option<bool>>(31)?
                        .map(
                            |main_recording_complete| crate::protocol::SeparateFileEndedEarly {
                                main_recording_complete,
                            },
                        ),
                    sound_missing_ms: row
                        .get::<_, Option<i64>>(32)?
                        .and_then(|ms| u64::try_from(ms).ok()),
                })
            })?;
        let mut items = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        drop(statement);
        drop(conn);

        let has_more = items.len() > limit;
        items.truncate(limit);

        // Filesystem metadata can block on removable/network volumes. It must
        // never run while the shared SQLite mutex is held.
        let mut live_size_writebacks = Vec::new();
        for item in &mut items {
            let Some(visible_path) = item.mp4_path.as_deref().or(item.output_path.as_deref())
            else {
                continue;
            };
            if let Some(live_size) = std::fs::metadata(visible_path)
                .ok()
                .map(|metadata| metadata.len() as i64)
            {
                let stored_size = item.file_size_bytes;
                item.file_size_bytes = Some(live_size);
                if Some(live_size) != stored_size {
                    live_size_writebacks.push((
                        item.id.clone(),
                        visible_path.to_string(),
                        live_size,
                        stored_size,
                    ));
                }
            }
        }
        self.persist_live_session_file_sizes(&live_size_writebacks)?;

        let next_cursor = has_more
            .then(|| items.last().map(session_list_cursor))
            .flatten();
        Ok(items_page(items, next_cursor))
    }

    /// Persist all live sizes observed by one bounded Library page in one SQL
    /// statement. The path and previous-size guards prevent a stat result from
    /// overwriting a concurrent session update while the SQLite mutex was
    /// intentionally released for filesystem I/O.
    fn persist_live_session_file_sizes(
        &self,
        writebacks: &[(String, String, i64, Option<i64>)],
    ) -> Result<()> {
        if writebacks.is_empty() {
            return Ok(());
        }
        let values = (0..writebacks.len())
            .map(|_| "(?, ?, ?, ?)")
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "WITH live_session_sizes(id, visible_path, observed_size, stored_size) AS (
                 VALUES {values}
             )
             UPDATE sessions
             SET file_size_bytes = (
                 SELECT live_session_sizes.observed_size
                 FROM live_session_sizes
                 WHERE live_session_sizes.id = sessions.id
             )
             WHERE EXISTS (
                 SELECT 1
                 FROM live_session_sizes
                 WHERE live_session_sizes.id = sessions.id
                   AND live_session_sizes.visible_path = COALESCE(sessions.mp4_path, sessions.output_path)
                   AND sessions.file_size_bytes IS live_session_sizes.stored_size
             )"
        );
        let mut parameters = Vec::with_capacity(writebacks.len() * 4);
        for (id, visible_path, observed_size, stored_size) in writebacks {
            parameters.push(Value::Text(id.clone()));
            parameters.push(Value::Text(visible_path.clone()));
            parameters.push(Value::Integer(*observed_size));
            parameters.push(stored_size.map(Value::Integer).unwrap_or(Value::Null));
        }
        self.lock()?.execute(&sql, params_from_iter(parameters))?;
        Ok(())
    }

    /// Rename a session (Library L3). Title is validated at the RPC edge.
    pub fn rename_session(&self, session_id: &str, title: &str) -> Result<bool> {
        let conn = self.lock()?;
        let changed = conn.execute(
            "UPDATE sessions SET title = ?2 WHERE id = ?1",
            params![session_id, title],
        )?;
        Ok(changed > 0)
    }

    /// Persist an import/duplicate file operation before bytes are copied.
    /// The durable journal lets startup discard an unowned final file or
    /// publish a completed row without guessing which side of the operation won.
    pub fn begin_session_file_operation(
        &self,
        kind: &str,
        session_id: &str,
        staging_path: &Path,
        final_path: &Path,
    ) -> Result<SessionFileOperation> {
        if !matches!(kind, "import" | "duplicate" | "noise-cleanup") {
            bail!("Unsupported session file operation kind: {kind}");
        }
        if staging_path == final_path {
            bail!("Session file staging and final paths must differ.");
        }
        let operation = SessionFileOperation {
            id: Uuid::new_v4().to_string(),
            kind: kind.to_string(),
            session_id: session_id.to_string(),
            staging_path: staging_path.display().to_string(),
            final_path: final_path.display().to_string(),
            created_at: Utc::now().to_rfc3339(),
            staging_cleanup_path: Some(
                staging_path
                    .with_file_name(format!(".videorc-session-op-cleanup-{}", Uuid::new_v4()))
                    .display()
                    .to_string(),
            ),
            staging_object_identity: None,
            published_identity: None,
        };
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO session_file_operations
                (id, kind, session_id, staging_path, final_path, created_at,
                 staging_cleanup_path)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                operation.id,
                operation.kind,
                operation.session_id,
                operation.staging_path,
                operation.final_path,
                operation.created_at,
                operation.staging_cleanup_path,
            ],
        )?;
        Ok(operation)
    }

    pub fn finish_session_file_operation(&self, operation_id: &str) -> Result<()> {
        let conn = self.lock()?;
        let deleted = conn.execute(
            "DELETE FROM session_file_operations WHERE id = ?1",
            params![operation_id],
        )?;
        if deleted != 1 {
            bail!("Session file operation {operation_id} was not found.");
        }
        Ok(())
    }

    /// Bind the journal to the exact staging bytes before the no-replace
    /// rename. If the destination is later replaced, startup can neither adopt
    /// nor delete the replacement by path alone.
    #[cfg(test)]
    pub fn bind_session_file_operation_identity(
        &self,
        operation_id: &str,
        staging_path: &Path,
    ) -> Result<SessionFileIdentity> {
        let identity = capture_session_file_identity(staging_path)?.with_context(|| {
            format!(
                "Session staging file {} disappeared before publication",
                staging_path.display()
            )
        })?;
        self.bind_session_file_operation_content_identity(operation_id, &identity)?;
        Ok(identity)
    }

    /// Persist bytes sampled from the already-open create-new staging handle.
    /// Live import/duplicate uses this form so replacing the path between the
    /// copy and content binding cannot redefine which bytes the journal owns.
    pub fn bind_session_file_operation_content_identity(
        &self,
        operation_id: &str,
        identity: &SessionFileIdentity,
    ) -> Result<()> {
        let identity_json = serde_json::to_string(&identity)?;
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE session_file_operations
             SET published_identity_json = ?2
             WHERE id = ?1",
            params![operation_id, identity_json],
        )?;
        if updated != 1 {
            bail!("Session file operation {operation_id} was not found.");
        }
        Ok(())
    }

    pub fn bind_session_file_operation_object_identity(
        &self,
        operation_id: &str,
        identity: &SessionFileObjectIdentity,
    ) -> Result<()> {
        let identity_json = serde_json::to_string(identity)?;
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE session_file_operations
             SET staging_object_identity_json = ?2
             WHERE id = ?1",
            params![operation_id, identity_json],
        )?;
        if updated != 1 {
            bail!("Session file operation {operation_id} was not found.");
        }
        Ok(())
    }

    pub fn cancel_session_file_operation(&self, operation: &SessionFileOperation) -> Result<()> {
        let Some(current) = self.session_file_operation(&operation.id)? else {
            return Ok(());
        };
        if self.reconcile_session_file_operation(&current)? {
            bail!(
                "Session file operation {} already owns a completed row and cannot be cancelled.",
                operation.id
            );
        }
        Ok(())
    }

    pub fn pending_session_file_operations(&self) -> Result<Vec<SessionFileOperation>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT id, kind, session_id, staging_path, final_path, created_at,
                    staging_cleanup_path, staging_object_identity_json,
                    published_identity_json
             FROM session_file_operations
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = statement.query_map([], session_file_operation_from_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    fn session_file_operation(&self, operation_id: &str) -> Result<Option<SessionFileOperation>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, kind, session_id, staging_path, final_path, created_at,
                    staging_cleanup_path, staging_object_identity_json,
                    published_identity_json
             FROM session_file_operations
             WHERE id = ?1",
            params![operation_id],
            session_file_operation_from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn reconcile_session_file_operations(&self) -> Result<SessionFileReconciliationSummary> {
        let mut summary = SessionFileReconciliationSummary::default();
        for operation in self.pending_session_file_operations()? {
            match self.reconcile_session_file_operation(&operation) {
                Ok(true) => summary.published = summary.published.saturating_add(1),
                Ok(false) => summary.discarded = summary.discarded.saturating_add(1),
                Err(error) => {
                    summary.pending = summary.pending.saturating_add(1);
                    summary
                        .errors
                        .push(format!("Operation {}: {error:#}", operation.id));
                }
            }
        }
        Ok(summary)
    }

    /// Returns true when a complete row/file pair was retained, false when an
    /// incomplete pair was rolled back. Journal deletion is always last.
    fn reconcile_session_file_operation(&self, operation: &SessionFileOperation) -> Result<bool> {
        let staging_path = Path::new(&operation.staging_path);
        let final_path = Path::new(&operation.final_path);
        let generated_cleanup_path;
        let cleanup_path = if let Some(path) = operation.staging_cleanup_path.as_deref() {
            Path::new(path)
        } else {
            // Legacy rows did not persist this column. The operation id is
            // already durable, so this remains deterministic across retries.
            generated_cleanup_path = staging_path
                .with_file_name(format!(".videorc-session-op-cleanup-{}", operation.id));
            &generated_cleanup_path
        };
        let row_exists = self
            .lock()?
            .query_row(
                "SELECT 1 FROM sessions WHERE id = ?1",
                params![operation.session_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        let staging_exists = staging_path.try_exists().with_context(|| {
            format!(
                "Could not inspect session staging file {}",
                staging_path.display()
            )
        })?;
        let final_exists = final_path
            .try_exists()
            .with_context(|| format!("Could not inspect session file {}", final_path.display()))?;
        let cleanup_exists = cleanup_path.try_exists().with_context(|| {
            format!(
                "Could not inspect session cleanup {}",
                cleanup_path.display()
            )
        })?;

        if !staging_exists && !final_exists && !cleanup_exists {
            let mut conn = self.lock()?;
            let transaction = conn.transaction()?;
            transaction.execute(
                "DELETE FROM sessions WHERE id = ?1",
                params![operation.session_id],
            )?;
            transaction.execute(
                "DELETE FROM session_file_operations WHERE id = ?1",
                params![operation.id],
            )?;
            transaction.commit()?;
            return Ok(false);
        }

        let Some(expected_identity) = operation.published_identity.as_ref() else {
            // A crash can land between create-new and binding the open file
            // handle. Retire that journal deterministically: an object-bound
            // staging file is verified and removed; a truly unbound path is
            // only moved to private quarantine and never deleted or adopted.
            if operation.staging_object_identity.is_some() {
                cleanup_identity_bound_session_file(
                    staging_path,
                    cleanup_path,
                    operation.staging_object_identity.as_ref(),
                    None,
                )?;
            } else {
                quarantine_unbound_session_file(staging_path, cleanup_path)?;
            }
            let mut conn = self.lock()?;
            let transaction = conn.transaction()?;
            transaction.execute(
                "DELETE FROM sessions WHERE id = ?1",
                params![operation.session_id],
            )?;
            transaction.execute(
                "DELETE FROM session_file_operations WHERE id = ?1",
                params![operation.id],
            )?;
            transaction.commit()?;
            return Ok(false);
        };

        if row_exists && !final_exists && staging_exists {
            crate::session_ops::rename_session_file_no_replace(staging_path, final_path)
                .with_context(|| {
                    format!(
                        "Could not publish recovered session file {}",
                        final_path.display()
                    )
                })?;
            crate::session_ops::sync_session_file_parent(final_path)?;
            let published_ownership = capture_session_file_bound_identity(final_path)?
                .with_context(|| {
                    format!(
                        "Published session file {} disappeared",
                        final_path.display()
                    )
                })?;
            if !session_file_bound_identity_matches(
                &published_ownership,
                expected_identity,
                operation.staging_object_identity.as_ref(),
            ) {
                if crate::session_ops::rename_session_file_no_replace(final_path, staging_path)
                    .is_ok()
                {
                    let _ = crate::session_ops::sync_session_file_parent(staging_path);
                }
                bail!(
                    "Session staging file {} changed before publication for operation {}; it was not adopted.",
                    staging_path.display(),
                    operation.id
                );
            }
        }

        let staging_exists = staging_path.try_exists().with_context(|| {
            format!(
                "Could not inspect session staging file {}",
                staging_path.display()
            )
        })?;
        let final_exists = final_path
            .try_exists()
            .with_context(|| format!("Could not inspect session file {}", final_path.display()))?;
        let cleanup_exists = cleanup_path.try_exists().with_context(|| {
            format!(
                "Could not inspect session cleanup {}",
                cleanup_path.display()
            )
        })?;
        if row_exists && final_exists {
            let final_ownership = capture_session_file_bound_identity(final_path)?
                .with_context(|| format!("Session file {} disappeared", final_path.display()))?;
            if !session_file_bound_identity_matches(
                &final_ownership,
                expected_identity,
                operation.staging_object_identity.as_ref(),
            ) {
                if staging_exists || cleanup_exists {
                    cleanup_identity_bound_session_file(
                        staging_path,
                        cleanup_path,
                        operation.staging_object_identity.as_ref(),
                        Some(expected_identity),
                    )?;
                }
                let mut conn = self.lock()?;
                let transaction = conn.transaction()?;
                transaction.execute(
                    "DELETE FROM sessions WHERE id = ?1",
                    params![operation.session_id],
                )?;
                transaction.execute(
                    "DELETE FROM session_file_operations WHERE id = ?1",
                    params![operation.id],
                )?;
                transaction.commit()?;
                return Ok(false);
            }
            if staging_exists || cleanup_exists {
                cleanup_identity_bound_session_file(
                    staging_path,
                    cleanup_path,
                    operation.staging_object_identity.as_ref(),
                    Some(expected_identity),
                )?;
            }
            self.finish_session_file_operation(&operation.id)?;
            return Ok(true);
        }

        if staging_exists || cleanup_exists {
            cleanup_identity_bound_session_file(
                staging_path,
                cleanup_path,
                operation.staging_object_identity.as_ref(),
                Some(expected_identity),
            )?;
        }
        if final_exists {
            let final_identity = capture_session_file_identity(final_path)?
                .with_context(|| format!("Session file {} disappeared", final_path.display()))?;
            if &final_identity == expected_identity {
                cleanup_identity_bound_session_file(
                    final_path,
                    cleanup_path,
                    operation.staging_object_identity.as_ref(),
                    Some(expected_identity),
                )?;
            }
        }
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        transaction.execute(
            "DELETE FROM sessions WHERE id = ?1",
            params![operation.session_id],
        )?;
        transaction.execute(
            "DELETE FROM session_file_operations WHERE id = ?1",
            params![operation.id],
        )?;
        transaction.commit()?;
        Ok(false)
    }

    /// Durably hide sessions before Electron moves their media to the system
    /// Trash. A crash at any later point leaves a retryable tombstone instead
    /// of either a visible broken row or an unmanaged deleted row.
    pub fn prepare_session_deletions(
        &self,
        session_ids: &[String],
    ) -> Result<Vec<PendingSessionDeletion>> {
        self.prepare_session_deletions_with_identity(session_ids, |path| {
            capture_session_file_bound_identity(path)
        })
    }

    fn prepare_session_deletions_with_identity<F>(
        &self,
        session_ids: &[String],
        mut capture_identity: F,
    ) -> Result<Vec<PendingSessionDeletion>>
    where
        F: FnMut(&Path) -> Result<Option<SessionFileBoundIdentity>>,
    {
        // Phase one snapshots only SQLite state. File hashing and identity
        // capture happen after this sole connection guard has been released,
        // so a slow disk can never stall recording finalization commits.
        let mut preparations = {
            let conn = self.lock()?;
            let mut preparations = Vec::new();
            for session_id in session_ids {
                let existing: Option<String> = conn
                    .query_row(
                        "SELECT id FROM session_delete_operations WHERE session_id = ?1",
                        params![session_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(operation_id) = existing {
                    preparations.push(SessionDeletionPreparation::Existing { operation_id });
                    continue;
                }

                let media: Option<(String, Option<String>, Option<String>)> = conn
                    .query_row(
                        "SELECT status, mp4_path, output_path
                         FROM sessions
                         WHERE id = ?1 AND library_hidden = 0",
                        params![session_id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                let Some((status, mp4_path, output_path)) = media else {
                    continue;
                };
                if status == "running" {
                    bail!("Session {session_id} is still active and cannot be deleted.");
                }
                preparations.push(SessionDeletionPreparation::New {
                    operation_id: Uuid::new_v4().to_string(),
                    session_id: session_id.clone(),
                    status,
                    mp4_path,
                    output_path,
                    path_records: Vec::new(),
                });
            }
            preparations
        };

        for preparation in &mut preparations {
            let SessionDeletionPreparation::New {
                operation_id,
                session_id,
                mp4_path,
                output_path,
                path_records,
                ..
            } = preparation
            else {
                continue;
            };
            let expected_capture = self.source_iso_recovery_ownership(session_id)?;
            let mut media_paths = distinct_nonempty_paths([mp4_path.clone(), output_path.clone()]);
            // Plan 200 C6: a repair's backup goes with its recording (and only
            // then; orphaned backups are never deleted automatically, D6).
            let backups = media_paths
                .iter()
                .filter_map(|path| crate::repair::backup_path_for(Path::new(path)))
                .filter(|backup| {
                    std::fs::symlink_metadata(backup)
                        .is_ok_and(|metadata| metadata.file_type().is_file())
                })
                .map(|backup| backup.display().to_string())
                .collect::<Vec<_>>();
            for backup in backups {
                if !media_paths.contains(&backup) {
                    media_paths.push(backup);
                }
            }
            *path_records = media_paths
                .into_iter()
                .enumerate()
                .map(|(index, path)| {
                    let ownership = capture_identity(Path::new(&path))?;
                    if output_path.as_deref() == Some(path.as_str())
                        && let Some(expected) = expected_capture.as_ref()
                        && ownership.is_some()
                    {
                        anyhow::ensure!(
                            expected.is_some() && &ownership == expected,
                            "ISO capture was replaced; deletion cannot adopt its current path"
                        );
                    }

                    Ok(SessionDeletionPathRecord {
                        original_path: path.clone(),
                        quarantine_path: Some(
                            session_deletion_quarantine_path(Path::new(&path), operation_id, index)
                                .display()
                                .to_string(),
                        ),
                        identity: ownership
                            .as_ref()
                            .map(|ownership| ownership.content_identity.clone()),
                        object_identity: ownership.map(|ownership| ownership.object_identity),
                    })
                })
                .collect::<Result<Vec<_>>>()?;

            // Re-read identity after the full external preparation pass and
            // immediately before acquiring SQLite. The later quarantine step
            // still verifies again at the use boundary, closing the remaining
            // check/use race without ever hashing under the DB guard.
            for record in path_records.iter() {
                let current = capture_identity(Path::new(&record.original_path))?;
                let unchanged = match (
                    record.identity.as_ref(),
                    record.object_identity.as_ref(),
                    current.as_ref(),
                ) {
                    (None, None, None) => true,
                    (Some(content), Some(object), Some(current)) => {
                        &current.content_identity == content && &current.object_identity == object
                    }
                    _ => false,
                };
                if !unchanged {
                    bail!(
                        "Session media {} changed while deletion ownership was being prepared; retry the deletion.",
                        record.original_path
                    );
                }
            }
        }

        // Phase two is a short transaction. Re-read every identity-bearing
        // row before adopting the out-of-lock filesystem evidence.
        let now = Utc::now().to_rfc3339();
        let mut operation_ids = Vec::new();
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        for preparation in preparations {
            match preparation {
                SessionDeletionPreparation::Existing { operation_id } => {
                    let still_exists: bool = transaction.query_row(
                        "SELECT EXISTS(SELECT 1 FROM session_delete_operations WHERE id = ?1)",
                        params![operation_id],
                        |row| row.get(0),
                    )?;
                    if still_exists {
                        operation_ids.push(operation_id);
                    }
                }
                SessionDeletionPreparation::New {
                    operation_id,
                    session_id,
                    status,
                    mp4_path,
                    output_path,
                    path_records,
                } => {
                    if let Some(existing) = transaction
                        .query_row(
                            "SELECT id FROM session_delete_operations WHERE session_id = ?1",
                            params![session_id],
                            |row| row.get::<_, String>(0),
                        )
                        .optional()?
                    {
                        operation_ids.push(existing);
                        continue;
                    }
                    let current: Option<(String, Option<String>, Option<String>, bool)> =
                        transaction
                            .query_row(
                                "SELECT status, mp4_path, output_path, library_hidden
                                 FROM sessions WHERE id = ?1",
                                params![session_id],
                                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                            )
                            .optional()?;
                    let Some((current_status, current_mp4, current_output, hidden)) = current
                    else {
                        continue;
                    };
                    if hidden
                        || current_status != status
                        || current_mp4 != mp4_path
                        || current_output != output_path
                    {
                        bail!(
                            "Session {session_id} changed while deletion ownership was being prepared; retry the deletion."
                        );
                    }
                    if current_status == "running" {
                        bail!("Session {session_id} is still active and cannot be deleted.");
                    }
                    transaction.execute(
                        "INSERT INTO session_delete_operations
                            (id, session_id, paths_json, last_error, created_at, updated_at)
                         VALUES (?1, ?2, ?3, NULL, ?4, ?4)",
                        params![
                            operation_id,
                            session_id,
                            serde_json::to_string(&path_records)?,
                            now,
                        ],
                    )?;
                    let hidden = transaction.execute(
                        "UPDATE sessions SET library_hidden = 1
                         WHERE id = ?1 AND library_hidden = 0 AND status = ?2
                           AND mp4_path IS ?3 AND output_path IS ?4",
                        params![session_id, current_status, current_mp4, current_output],
                    )?;
                    if hidden != 1 {
                        bail!("Session {session_id} could not be hidden for deletion.");
                    }
                    operation_ids.push(operation_id);
                }
            }
        }
        transaction.commit()?;
        drop(conn);
        let requested = operation_ids.into_iter().collect::<HashSet<_>>();
        Ok(self
            .pending_session_deletions()?
            .into_iter()
            .filter(|operation| requested.contains(&operation.operation_id))
            .collect())
    }

    pub fn pending_session_deletions(&self) -> Result<Vec<PendingSessionDeletion>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT id, session_id, paths_json
             FROM session_delete_operations
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let rows = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        drop(statement);
        drop(conn);
        rows.into_iter()
            .map(|(operation_id, session_id, paths_json)| {
                pending_session_deletion_from_records(
                    operation_id,
                    session_id,
                    parse_session_deletion_path_records(&paths_json)?,
                )
            })
            .collect()
    }

    pub fn has_pending_session_deletions(&self) -> Result<bool> {
        let conn = self.lock()?;
        let exists = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_delete_operations LIMIT 1)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        Ok(exists)
    }

    /// Resolve one Trash attempt. Successful paths are forgotten. If no paths
    /// remain, deleting the session and its tombstone is one SQLite transaction;
    /// otherwise the hidden row remains durable for the next retry.
    pub fn complete_session_deletion(
        &self,
        operation_id: &str,
        failed_paths: &[String],
    ) -> Result<SessionDeletionCompletion> {
        self.complete_session_deletion_with_inspector(operation_id, failed_paths, |record| {
            deletion_path_state(record)
        })
    }

    fn complete_session_deletion_with_inspector<F>(
        &self,
        operation_id: &str,
        failed_paths: &[String],
        mut inspect_path: F,
    ) -> Result<SessionDeletionCompletion>
    where
        F: FnMut(&SessionDeletionPathRecord) -> Result<DeletionPathState>,
    {
        let (session_id, paths_json): (String, String) = {
            let conn = self.lock()?;
            conn.query_row(
                "SELECT session_id, paths_json
                 FROM session_delete_operations
                 WHERE id = ?1",
                params![operation_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .with_context(|| format!("Delete operation {operation_id} was not found."))?
        };
        let expected_records = parse_session_deletion_path_records(&paths_json)?;
        let expected_paths_for_cleanup = expected_records
            .iter()
            .map(|record| record.original_path.clone())
            .collect::<Vec<_>>();
        let expected = expected_records
            .iter()
            .flat_map(|record| {
                std::iter::once(record.original_path.as_str())
                    .chain(record.quarantine_path.as_deref())
            })
            .collect::<HashSet<_>>();
        let explicitly_failed = failed_paths
            .iter()
            .filter(|path| !path.trim().is_empty())
            .cloned()
            .collect::<HashSet<_>>();
        if explicitly_failed
            .iter()
            .any(|path| !expected.contains(path.as_str()))
        {
            bail!("Delete completion contained a path outside its durable tombstone.");
        }
        let mut pending_records = Vec::new();
        let mut pending_paths = Vec::new();
        for record in expected_records {
            // The filesystem is authoritative after Electron's attempt. Even
            // when Trash reported an error, a now-missing path is complete;
            // any present or uninspectable path remains retryable.
            match inspect_path(&record)? {
                DeletionPathState::Missing => {
                    remove_empty_session_deletion_quarantine_directory(&record)
                }
                DeletionPathState::Ready(path) | DeletionPathState::Blocked(path) => {
                    pending_paths.push(path);
                    pending_records.push(record);
                }
            }
        }
        pending_paths.sort();

        // The path inspection above can hash, sync, and rename media. It must
        // not own the process-wide SQLite connection while doing so. Adopt its
        // result only if the durable tombstone is still byte-for-byte the one
        // we inspected.
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let current: Option<(String, String)> = transaction
            .query_row(
                "SELECT session_id, paths_json
                 FROM session_delete_operations
                 WHERE id = ?1",
                params![operation_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if current.as_ref() != Some(&(session_id.clone(), paths_json.clone())) {
            bail!(
                "Delete operation {operation_id} changed while its filesystem state was inspected; retry completion."
            );
        }
        let deleted = if pending_paths.is_empty() {
            let deleted = transaction.execute(
                "DELETE FROM sessions WHERE id = ?1 AND library_hidden = 1",
                params![session_id],
            )?;
            if deleted != 1 {
                bail!("Hidden session {session_id} could not be completed for deletion.");
            }
            true
        } else {
            transaction.execute(
                "UPDATE session_delete_operations
                 SET paths_json = ?2, last_error = ?3, updated_at = ?4
                 WHERE id = ?1",
                params![
                    operation_id,
                    serde_json::to_string(&pending_records)?,
                    format!(
                        "{} path(s) could not be moved to Trash.",
                        pending_paths.len()
                    ),
                    Utc::now().to_rfc3339(),
                ],
            )?;
            false
        };
        transaction.commit()?;
        if deleted {
            // Plan 200 C6: a separate file's private capture folder goes with
            // its row once nothing is left in it.
            for record in &expected_paths_for_cleanup {
                crate::source_iso::remove_empty_capture_directory(Path::new(record));
            }
        }
        Ok(SessionDeletionCompletion {
            session_id,
            deleted,
            pending_paths,
        })
    }

    /// Finish delete operations whose files were already moved before a crash,
    /// and retain existing paths as hidden retry work for Electron's Trash API.
    pub fn reconcile_session_deletions(&self) -> Result<SessionDeletionReconciliationSummary> {
        let mut summary = SessionDeletionReconciliationSummary::default();
        for operation in self.pending_session_deletions()? {
            let mut remaining = operation.paths.clone();
            remaining.extend(operation.blocked_paths.clone());
            if !remaining.is_empty() {
                summary.pending = summary.pending.saturating_add(1);
                continue;
            }
            match self.complete_session_deletion(&operation.operation_id, &remaining) {
                Ok(completion) if completion.deleted => {
                    summary.completed = summary.completed.saturating_add(1);
                }
                Ok(_) => summary.pending = summary.pending.saturating_add(1),
                Err(error) => {
                    summary.pending = summary.pending.saturating_add(1);
                    summary.errors.push(format!(
                        "Delete operation {}: {error:#}",
                        operation.operation_id
                    ));
                }
            }
        }
        Ok(summary)
    }

    pub(crate) fn register_caption_private_artifact(
        &self,
        record: &CaptionPrivateArtifactRecord,
    ) -> Result<()> {
        let conn = self.lock()?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO caption_private_artifacts (
                id, kind, path, owner_token, published_path, object_identity_json,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                record.id,
                record.kind,
                record.path,
                record.owner_token,
                record.published_path,
                record
                    .object_identity
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                now,
            ],
        )?;
        Ok(())
    }

    pub(crate) fn update_caption_private_artifact_publication(
        &self,
        id: &str,
        published_path: &Path,
        identity: &SessionFileObjectIdentity,
    ) -> Result<()> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE caption_private_artifacts
             SET published_path = ?2, object_identity_json = ?3, updated_at = ?4
             WHERE id = ?1",
            params![
                id,
                published_path.display().to_string(),
                serde_json::to_string(identity)?,
                Utc::now().to_rfc3339()
            ],
        )?;
        if updated != 1 {
            bail!("Caption private-artifact ownership {id} was not found.");
        }
        Ok(())
    }

    pub(crate) fn caption_private_artifacts(&self) -> Result<Vec<CaptionPrivateArtifactRecord>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT id, kind, path, owner_token, published_path, object_identity_json
             FROM caption_private_artifacts
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = statement.query_map([], |row| {
            let object_identity_json = row.get::<_, Option<String>>(5)?;
            let object_identity = object_identity_json
                .map(|value| {
                    serde_json::from_str(&value).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            5,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })
                })
                .transpose()?;
            Ok(CaptionPrivateArtifactRecord {
                id: row.get(0)?,
                kind: row.get(1)?,
                path: row.get(2)?,
                owner_token: row.get(3)?,
                published_path: row.get(4)?,
                object_identity,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    /// Clip that (plan 068 D6): one mark for a session that records to a file.
    pub fn insert_clip_mark(&self, mark: &crate::protocol::ClipMark) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO clip_marks (id, session_id, at_seconds, source, phrase, created_at, lookback_seconds)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                mark.id,
                mark.session_id,
                mark.at_seconds,
                clip_mark_source_label(mark.source),
                mark.phrase,
                mark.created_at,
                mark.lookback_seconds,
            ],
        )?;
        Ok(())
    }

    /// Every clip mark of a session, earliest file time first.
    pub fn list_clip_marks(&self, session_id: &str) -> Result<Vec<crate::protocol::ClipMark>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT id, session_id, at_seconds, source, phrase, created_at, lookback_seconds
             FROM clip_marks WHERE session_id = ?1 AND mark_kind = 'clip'
             ORDER BY at_seconds ASC, created_at ASC, id ASC",
        )?;
        let rows = statement.query_map(params![session_id], |row| {
            let source: String = row.get(3)?;
            Ok(crate::protocol::ClipMark {
                id: row.get(0)?,
                session_id: row.get(1)?,
                at_seconds: row.get(2)?,
                source: if source == "voice" {
                    crate::protocol::ClipMarkSource::Voice
                } else {
                    crate::protocol::ClipMarkSource::Manual
                },
                phrase: row.get(4)?,
                created_at: row.get(5)?,
                lookback_seconds: row.get(6)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    /// Buddy report (plan 119 S1): save one session's report, folding it into
    /// the report already there when the same session comes back (Buddy off
    /// and on mid-stream), in one transaction. `Ok(false)` when the session
    /// row is gone: a report without its session is skipped, never an error.
    /// A stored report this build cannot read is replaced.
    pub fn upsert_cohost_report(&self, report: &CohostSessionReport) -> Result<bool> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let saved = Self::upsert_cohost_report_locked(&transaction, report)?;
        transaction.commit()?;
        Ok(saved)
    }

    pub(crate) fn upsert_cohost_report_locked(
        conn: &Connection,
        report: &CohostSessionReport,
    ) -> Result<bool> {
        let session_exists = conn
            .query_row(
                "SELECT 1 FROM sessions WHERE id = ?1",
                params![report.session_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !session_exists {
            return Ok(false);
        }
        let stored: Option<String> = conn
            .query_row(
                "SELECT report_json FROM cohost_reports WHERE session_id = ?1",
                params![report.session_id],
                |row| row.get(0),
            )
            .optional()?;
        let merged = match stored
            .as_deref()
            .and_then(CohostSessionReport::from_stored_json)
        {
            Some(existing) => existing.merged_with(report.clone()),
            None => report.clone(),
        };
        conn.execute(
            "INSERT INTO cohost_reports (session_id, version, report_json, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(session_id) DO UPDATE SET
                version = excluded.version,
                report_json = excluded.report_json,
                updated_at = excluded.updated_at",
            params![
                merged.session_id,
                merged.version,
                serde_json::to_string(&merged)?,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(true)
    }

    /// Plan 164 D10: fold one automatic send into the session's report as it
    /// lands, so the report says what the Buddy posted even when the tick
    /// session never ran (greetings are free). Same session-row rule as
    /// `upsert_cohost_report`: `false` when the session row is gone.
    pub fn append_cohost_report_post(
        &self,
        session_id: &str,
        post: crate::protocol::CohostReportPost,
    ) -> Result<bool> {
        self.upsert_cohost_report(&CohostSessionReport::post_only(session_id, post))
    }

    /// Plan 211 D11: fold one line Buddy said in its bubble into the
    /// session's report as it shows, the same way posts land. Same
    /// session-row rule as `upsert_cohost_report`: `false` when the session
    /// row is gone.
    pub fn append_cohost_report_said(
        &self,
        session_id: &str,
        said: crate::protocol::CohostReportSaid,
    ) -> Result<bool> {
        self.upsert_cohost_report(&CohostSessionReport::said_only(session_id, said))
    }

    /// Plan 192 D7: add greeting skip counts to the session's report as they
    /// happen, the same way posts land. Nothing is written for empty counts.
    pub fn append_cohost_report_greeting_skips(
        &self,
        session_id: &str,
        skipped: crate::protocol::CohostReportGreetingsSkipped,
        at: &str,
    ) -> Result<bool> {
        if skipped.is_empty() {
            return Ok(true);
        }
        self.upsert_cohost_report(&CohostSessionReport::greeting_skips_only(
            session_id, skipped, at,
        ))
    }

    /// The saved Buddy report of a session; `None` when there is none or it
    /// was written in a format this build does not read.
    pub fn get_cohost_report(&self, session_id: &str) -> Result<Option<CohostSessionReport>> {
        let conn = self.lock()?;
        let stored: Option<String> = conn
            .query_row(
                "SELECT report_json FROM cohost_reports WHERE session_id = ?1",
                params![session_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(stored
            .as_deref()
            .and_then(CohostSessionReport::from_stored_json))
    }

    /// The newest Library session that has a Buddy report.
    pub fn latest_cohost_report_session_id(&self) -> Result<Option<String>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT reports.session_id
             FROM cohost_reports AS reports
             JOIN sessions ON sessions.id = reports.session_id
             WHERE sessions.library_hidden = 0
             ORDER BY sessions.started_at DESC, reports.updated_at DESC
             LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// The newest Library session that streamed (`stream` or
    /// `record+stream`), report or not.
    pub fn latest_streamed_session_id(&self) -> Result<Option<String>> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id FROM sessions
             WHERE library_hidden = 0 AND mode LIKE '%stream%'
             ORDER BY started_at DESC
             LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Chat rows of a session by platform, busiest first. Counts every kept
    /// row, like the Library's comment count.
    pub fn live_chat_message_counts_by_platform(
        &self,
        session_id: &str,
    ) -> Result<Vec<CohostReportChatPlatformCount>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT platform, COUNT(*) FROM live_chat_messages
             WHERE session_id = ?1
             GROUP BY platform
             ORDER BY COUNT(*) DESC, platform ASC",
        )?;
        let rows = statement.query_map(params![session_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut counts = Vec::new();
        for row in rows {
            let (platform_id, messages) = row?;
            let Some(platform) = stream_platform_from_id(&platform_id) else {
                continue;
            };
            counts.push(CohostReportChatPlatformCount {
                platform,
                messages: u64::try_from(messages).unwrap_or(0),
            });
        }
        Ok(counts)
    }

    pub(crate) fn remove_caption_private_artifact(&self, id: &str) -> Result<bool> {
        let conn = self.lock()?;
        Ok(conn.execute(
            "DELETE FROM caption_private_artifacts WHERE id = ?1",
            params![id],
        )? == 1)
    }

    /// Clone a session row for Duplicate (Library L3): same config lineage,
    /// new id/title/paths/timestamps; quality history and artifacts stay with
    /// the original.
    #[allow(clippy::too_many_arguments)]
    pub fn clone_session_row(
        &self,
        source_id: &str,
        new_id: &str,
        new_title: &str,
        new_output_path: Option<&str>,
        new_mp4_path: Option<&str>,
        started_at: &str,
        file_size_bytes: Option<i64>,
    ) -> Result<bool> {
        let conn = self.lock()?;
        let inserted = conn.execute(
            "INSERT INTO sessions (id, title, started_at, ended_at, status, mode, output_path,
                                   mp4_path, stream_preset, container, duration_ms, sources_json,
                                   layout_json, output_json, diagnostics_json, file_size_bytes,
                                   derived_from_session_id, source_title, processing_kind)
             SELECT ?2, ?3, ?6, ?6, 'completed', mode, ?4, ?5, stream_preset, container,
                    duration_ms, sources_json, layout_json, output_json, NULL, ?7,
                    derived_from_session_id, source_title, processing_kind
             FROM sessions WHERE id = ?1",
            params![
                source_id,
                new_id,
                new_title,
                new_output_path,
                new_mp4_path,
                started_at,
                file_size_bytes
            ],
        )?;
        Ok(inserted > 0)
    }

    /// Full facts Duplicate needs from the source row (Library L3).
    pub fn session_clone_facts(&self, session_id: &str) -> Result<Option<SessionCloneFacts>> {
        let conn = self.lock()?;
        let mut stmt =
            conn.prepare("SELECT title, output_path, mp4_path FROM sessions WHERE id = ?1")?;
        let mut rows = stmt.query(params![session_id])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        Ok(Some(SessionCloneFacts {
            title: row.get(0)?,
            output_path: row.get(1)?,
            mp4_path: row.get(2)?,
        }))
    }

    /// The visible file + duration for one session (poster backfill, L2).
    pub fn session_file_facts(&self, session_id: &str) -> Result<Option<(String, Option<i64>)>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT COALESCE(mp4_path, output_path), duration_ms FROM sessions WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![session_id])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let path: Option<String> = row.get(0)?;
        let duration_ms: Option<i64> = row.get(1)?;
        Ok(path.map(|path| (path, duration_ms)))
    }

    /// Library footer facts (L1): total sessions + the sum of last-known file
    /// sizes. Free disk space comes from the Electron-side directory facts —
    /// the renderer combines the two.
    pub fn session_storage_totals(&self) -> Result<SessionStorageTotals> {
        let conn = self.lock()?;
        let (count, total_bytes) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(file_size_bytes), 0)
             FROM sessions
             WHERE library_hidden = 0",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )?;
        Ok(SessionStorageTotals { count, total_bytes })
    }

    pub fn load_setting<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        reject_ui_settings_namespace(key)?;
        let conn = self.lock()?;
        let value_json: Option<String> = conn
            .query_row(
                "SELECT value_json FROM app_settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        value_json
            .map(|value_json| serde_json::from_str(&value_json).map_err(Into::into))
            .transpose()
    }

    /// Remembers a Record or Go Live request with every stream credential
    /// cleared ([`clear_capture_request_credentials`]). `request` is the
    /// started session's own, which carries the keys read from the secret
    /// store.
    pub fn save_last_capture_session(
        &self,
        request: &crate::protocol::StartSessionParams,
    ) -> Result<()> {
        let mut request = serde_json::to_value(request)?;
        clear_capture_request_credentials(&mut request);
        self.save_setting(LAST_CAPTURE_SESSION_SETTING_KEY, &request)
    }

    pub fn save_setting<T: serde::Serialize>(&self, key: &str, value: &T) -> Result<()> {
        reject_ui_settings_namespace(key)?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO app_settings (key, value_json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![key, serde_json::to_string(value)?, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Removes one app setting; a missing key is not an error.
    pub fn delete_setting(&self, key: &str) -> Result<()> {
        reject_ui_settings_namespace(key)?;
        let conn = self.lock()?;
        conn.execute("DELETE FROM app_settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    // --- UI settings store (plan 220 S1.4a) -------------------------------
    //
    // The renderer's product state (what `localStorage` held), one
    // `app_settings` row per key under the `ui:` namespace, so a UI key can
    // never collide with a backend-private row (none carries a colon; the
    // generic helpers above refuse the namespace outright). The bookkeeping
    // rows (`uiSettingsRevision`, `uiSettingsLocalStorageMigrated`) stay
    // outside the namespace, so a `get` of the whole store never lists them.

    /// Every UI setting, keyed by its renderer name (the `ui:` prefix removed),
    /// with the revision and the migration mark, all read in one transaction
    /// under one lock: a batch is wholly in the snapshot or wholly after it.
    pub fn ui_settings_snapshot(
        &self,
    ) -> Result<videorc_protocol::ui_settings::UiSettingsSnapshot> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let entries = ui_settings_entries(&transaction)?;
        let revision = setting_json::<u64>(&transaction, UI_SETTINGS_REVISION_KEY)?.unwrap_or(0);
        let local_storage_migrated =
            setting_json::<bool>(&transaction, UI_SETTINGS_LOCAL_STORAGE_MIGRATED_KEY)?
                .unwrap_or(false);
        transaction.commit()?;
        Ok(videorc_protocol::ui_settings::UiSettingsSnapshot {
            entries,
            revision,
            local_storage_migrated,
        })
    }

    /// One batch in one transaction: the puts (only onto absent keys when
    /// `if_absent`), then the deletes, then the migration mark. A key named in
    /// `unless_updated_after` is left out when its row (or, once deleted, its
    /// tombstone) changed after that time (Unix ms); when it lands it is
    /// stamped with that time, not now, so replays of several journals keep
    /// the order the writes happened in. Every delete not left out leaves a
    /// tombstone, the key held or not, which also keeps an `if_absent` copy
    /// from bringing the key back. Returns what landed and the revision after
    /// it; nothing landing (a delete of an absent key only moves its
    /// tombstone) and no mark leaves the revision alone.
    pub fn ui_settings_apply(
        &self,
        put: &BTreeMap<String, serde_json::Value>,
        delete: &[String],
        if_absent: bool,
        mark_local_storage_migrated: bool,
        unless_updated_after: &BTreeMap<String, u64>,
    ) -> Result<UiSettingsApplied> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let now = Utc::now().to_rfc3339();
        let mut landed_put = BTreeMap::new();
        let mut landed_delete = Vec::new();
        let updated_at = |key: &str| -> Result<Option<String>> {
            Ok(transaction
                .query_row(
                    "SELECT updated_at FROM app_settings WHERE key = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()?)
        };
        // The key's last change: its row's time, or its tombstone's once deleted.
        let last_change = |name: &str| -> Result<Option<String>> {
            match updated_at(&format!("{UI_SETTINGS_KEY_PREFIX}{name}"))? {
                Some(time) => Ok(Some(time)),
                None => updated_at(&format!("{UI_SETTINGS_TOMBSTONE_PREFIX}{name}")),
            }
        };
        let changed_since = |name: &str| -> Result<bool> {
            let Some(written_ms) = unless_updated_after.get(name) else {
                return Ok(false);
            };
            let written_ms = i64::try_from(*written_ms).unwrap_or(i64::MAX);
            Ok(match last_change(name)? {
                None => false,
                Some(time) => match chrono::DateTime::parse_from_rfc3339(&time) {
                    Ok(changed) => changed.timestamp_millis() > written_ms,
                    // A time that doesn't parse is treated as newer: the key stays.
                    Err(_) => true,
                },
            })
        };
        let stamp = |name: &str| -> String {
            unless_updated_after
                .get(name)
                .and_then(|ms| {
                    chrono::DateTime::<Utc>::from_timestamp_millis(i64::try_from(*ms).ok()?)
                })
                .map_or_else(|| now.clone(), |written| written.to_rfc3339())
        };
        for (name, value) in put {
            let key = format!("{UI_SETTINGS_KEY_PREFIX}{name}");
            if if_absent && last_change(name)?.is_some() {
                continue;
            }
            if changed_since(name)? {
                continue;
            }
            transaction.execute(
                "INSERT INTO app_settings (key, value_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
                params![key, serde_json::to_string(value)?, stamp(name)],
            )?;
            transaction.execute(
                "DELETE FROM app_settings WHERE key = ?1",
                params![format!("{UI_SETTINGS_TOMBSTONE_PREFIX}{name}")],
            )?;
            landed_put.insert(name.clone(), value.clone());
        }
        for name in delete {
            let key = format!("{UI_SETTINGS_KEY_PREFIX}{name}");
            if changed_since(name)? {
                continue;
            }
            let removed =
                transaction.execute("DELETE FROM app_settings WHERE key = ?1", params![key])?;
            // Even a key already absent gets (or advances) its tombstone: two
            // journals' delete at t20 and put at t10 must leave it deleted in
            // either order. Only a removed row changes what windows see, so
            // only that is announced and moves the revision.
            transaction.execute(
                "INSERT INTO app_settings (key, value_json, updated_at)
                 VALUES (?1, 'true', ?2)
                 ON CONFLICT(key) DO UPDATE SET updated_at = excluded.updated_at",
                params![format!("{UI_SETTINGS_TOMBSTONE_PREFIX}{name}"), stamp(name)],
            )?;
            if removed > 0 {
                landed_delete.push(name.clone());
            }
        }
        let previous_revision =
            setting_json::<u64>(&transaction, UI_SETTINGS_REVISION_KEY)?.unwrap_or(0);
        let landed = !landed_put.is_empty() || !landed_delete.is_empty();
        let revision = if landed || mark_local_storage_migrated {
            let next = previous_revision + 1;
            transaction.execute(
                "INSERT INTO app_settings (key, value_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
                params![UI_SETTINGS_REVISION_KEY, next.to_string(), now],
            )?;
            next
        } else {
            previous_revision
        };
        if mark_local_storage_migrated {
            transaction.execute(
                "INSERT INTO app_settings (key, value_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
                params![UI_SETTINGS_LOCAL_STORAGE_MIGRATED_KEY, "true", now],
            )?;
        }
        transaction.commit()?;
        Ok(UiSettingsApplied {
            revision,
            put: landed_put,
            delete: landed_delete,
        })
    }

    pub fn import_screen_image(&self, image_path: &str, ffmpeg_path: &str) -> Result<StreamScreen> {
        self.import_screen_image_with_optimizer(image_path, |source, destination| {
            optimize_screen_image(source, destination, ffmpeg_path)
        })
    }

    pub fn list_platform_accounts(&self) -> Result<Vec<PlatformAccount>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, platform, account_id, account_label, account_handle, avatar_url,
                    scopes_json, token_secret_ref, refresh_token_secret_ref, stream_key_secret_ref,
                    expires_at, connected_at, updated_at, status,
                    COALESCE((SELECT generation FROM platform_account_write_generations
                              WHERE platform = platform_accounts.platform), 0)
             FROM platform_accounts
             ORDER BY platform ASC",
        )?;
        let rows = stmt.query_map([], |row| self.platform_account_from_row(row))?;

        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn list_platform_account_credentials(&self) -> Result<Vec<PlatformAccountCredentials>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, platform, account_id, account_label, account_handle, avatar_url,
                    scopes_json, token_secret_ref, refresh_token_secret_ref, stream_key_secret_ref,
                    expires_at, connected_at, updated_at, status,
                    COALESCE((SELECT generation FROM platform_account_write_generations
                              WHERE platform = platform_accounts.platform), 0)
             FROM platform_accounts
             ORDER BY platform ASC",
        )?;
        let rows = stmt.query_map([], |row| self.platform_account_credentials_from_row(row))?;

        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn platform_account_write_expectation(
        &self,
        platform: StreamPlatform,
    ) -> Result<PlatformAccountWriteExpectation> {
        let conn = self.lock()?;
        self.platform_account_write_expectation_locked(&conn, platform)
    }

    #[allow(dead_code)]
    pub fn upsert_platform_account(
        &self,
        account: UpsertPlatformAccount,
    ) -> Result<PlatformAccount> {
        self.validate_platform_account_input(&account)?;
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let current =
            self.platform_account_write_expectation_locked(&transaction, account.platform)?;
        let generation = current.generation.saturating_add(1);
        let stored = self.upsert_platform_account_locked(&transaction, account, generation)?;
        transaction.commit()?;
        Ok(stored)
    }

    pub fn compare_and_upsert_platform_account<F>(
        &self,
        account: UpsertPlatformAccount,
        expected: Option<&PlatformAccountWriteExpectation>,
        write_generation: u64,
        allow_skipped_predecessor: bool,
        accept_already_applied: bool,
        before_apply: F,
    ) -> Result<PlatformAccountCasOutcome>
    where
        F: FnOnce() -> Result<()>,
    {
        self.validate_platform_account_input(&account)?;
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let current =
            self.platform_account_write_expectation_locked(&transaction, account.platform)?;
        let desired = PlatformAccountWriteExpectation::for_account(&account, write_generation);
        if accept_already_applied && current == desired {
            let stored =
                self.platform_account_by_platform_locked(&transaction, account.platform)?;
            transaction.commit()?;
            return Ok(PlatformAccountCasOutcome::AlreadyApplied(stored));
        }
        let expected_matches = expected.is_some_and(|expected| current == *expected);
        let predecessor_was_skipped = allow_skipped_predecessor
            && expected.is_some_and(|expected| current.generation < expected.generation);
        if (!expected_matches && !predecessor_was_skipped) || write_generation <= current.generation
        {
            transaction.commit()?;
            return Ok(PlatformAccountCasOutcome::Stale(current));
        }

        before_apply()?;
        let stored =
            self.upsert_platform_account_locked(&transaction, account, write_generation)?;
        transaction.commit()?;
        Ok(PlatformAccountCasOutcome::Applied(stored))
    }

    fn upsert_platform_account_locked(
        &self,
        conn: &Connection,
        account: UpsertPlatformAccount,
        generation: u64,
    ) -> Result<PlatformAccount> {
        let now = Utc::now().to_rfc3339();
        let account_platform = account.platform;
        let platform = stream_platform_id(account_platform);
        let existing_id = conn
            .query_row(
                "SELECT id FROM platform_accounts WHERE platform = ?1",
                params![platform],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let id = existing_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        let connected_at = conn
            .query_row(
                "SELECT connected_at FROM platform_accounts WHERE platform = ?1",
                params![platform],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .unwrap_or_else(|| now.clone());

        conn.execute(
            "INSERT INTO platform_accounts (
                id, platform, account_id, account_label, account_handle, avatar_url, scopes_json,
                token_secret_ref, refresh_token_secret_ref, stream_key_secret_ref, expires_at,
                connected_at, updated_at, status
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(platform) DO UPDATE SET
                account_id = excluded.account_id,
                account_label = excluded.account_label,
                account_handle = excluded.account_handle,
                avatar_url = excluded.avatar_url,
                scopes_json = excluded.scopes_json,
                token_secret_ref = excluded.token_secret_ref,
                refresh_token_secret_ref = CASE
                    WHEN excluded.refresh_token_secret_ref IS NOT NULL THEN excluded.refresh_token_secret_ref
                    WHEN platform_accounts.account_id = excluded.account_id THEN platform_accounts.refresh_token_secret_ref
                    ELSE NULL
                END,
                stream_key_secret_ref = excluded.stream_key_secret_ref,
                expires_at = excluded.expires_at,
                updated_at = excluded.updated_at,
                status = excluded.status",
            params![
                id,
                platform,
                account.account_id.trim(),
                account.account_label.trim(),
                account.account_handle,
                account.avatar_url,
                serde_json::to_string(&normalized_scopes(account.scopes))?,
                account.token_secret_ref,
                account.refresh_token_secret_ref,
                account.stream_key_secret_ref,
                account.expires_at,
                connected_at,
                now,
                serde_json::to_string(&account.status)?,
            ],
        )?;
        self.set_platform_account_generation_locked(conn, account_platform, generation)?;
        self.platform_account_by_platform_locked(conn, account_platform)
    }

    #[cfg(test)]
    #[cfg_attr(test, allow(dead_code))]
    pub fn disconnect_platform_account(
        &self,
        platform: StreamPlatform,
    ) -> Result<Option<PlatformAccount>> {
        self.disconnect_platform_account_after_generation(platform, 0)
    }

    pub fn disconnect_platform_account_after_generation(
        &self,
        platform: StreamPlatform,
        pending_generation: u64,
    ) -> Result<Option<PlatformAccount>> {
        self.disconnect_platform_account_with_generation_and_secret_deleter(
            platform,
            pending_generation,
            crate::secrets::delete_secret,
        )
    }

    #[cfg(test)]
    fn disconnect_platform_account_with_secret_deleter<F>(
        &self,
        platform: StreamPlatform,
        delete_secret: F,
    ) -> Result<Option<PlatformAccount>>
    where
        F: FnMut(&str) -> Result<()>,
    {
        self.disconnect_platform_account_with_generation_and_secret_deleter(
            platform,
            0,
            delete_secret,
        )
    }

    fn disconnect_platform_account_with_generation_and_secret_deleter<F>(
        &self,
        platform: StreamPlatform,
        pending_generation: u64,
        mut delete_secret: F,
    ) -> Result<Option<PlatformAccount>>
    where
        F: FnMut(&str) -> Result<()>,
    {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let platform_id = stream_platform_id(platform);
        let refs = transaction
            .query_row(
                "SELECT token_secret_ref, refresh_token_secret_ref, stream_key_secret_ref
                 FROM platform_accounts
                 WHERE platform = ?1",
                params![platform_id],
                |row| {
                    Ok([
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ])
                },
            )
            .optional()?;
        let Some(refs) = refs else {
            let current = self.platform_account_write_expectation_locked(&transaction, platform)?;
            self.set_platform_account_generation_locked(
                &transaction,
                platform,
                current.generation.max(pending_generation).saturating_add(1),
            )?;
            transaction.commit()?;
            return Ok(None);
        };
        let account = self.platform_account_by_platform_locked(&transaction, platform)?;
        let current = self.platform_account_write_expectation_locked(&transaction, platform)?;
        transaction.execute(
            "DELETE FROM platform_accounts WHERE platform = ?1",
            params![platform_id],
        )?;
        if platform == StreamPlatform::Youtube {
            let now = Utc::now().to_rfc3339();
            transaction.execute(
                "INSERT INTO app_settings (key, value_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
                params![YOUTUBE_DISCONNECTED_AT, serde_json::to_string(&now)?, now],
            )?;
        }
        self.set_platform_account_generation_locked(
            &transaction,
            platform,
            current.generation.max(pending_generation).saturating_add(1),
        )?;
        transaction.commit()?;
        drop(conn);
        for secret_ref in refs.into_iter().flatten() {
            delete_secret(&secret_ref)?;
        }
        Ok(Some(account))
    }

    pub fn stream_metadata_draft(&self) -> Result<StreamMetadataDraft> {
        let conn = self.lock()?;
        let value_json = conn
            .query_row(
                "SELECT value_json FROM app_settings WHERE key = 'streamMetadataDraft'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let mut draft = match value_json {
            Some(value) => serde_json::from_str::<StreamMetadataDraft>(&value)
                .unwrap_or_else(|_| default_stream_metadata_draft(Utc::now().to_rfc3339())),
            None => default_stream_metadata_draft(Utc::now().to_rfc3339()),
        };
        normalize_stream_metadata_draft(&mut draft);
        Ok(draft)
    }

    pub fn save_stream_metadata_draft(
        &self,
        mut draft: StreamMetadataDraft,
    ) -> Result<StreamMetadataDraft> {
        let now = Utc::now().to_rfc3339();
        draft.updated_at = now.clone();
        normalize_stream_metadata_draft(&mut draft);
        for target in &mut draft.target_overrides {
            target.updated_at = now.clone();
        }
        self.save_setting("streamMetadataDraft", &draft)?;
        Ok(draft)
    }

    pub(crate) fn import_screen_image_with_optimizer<F>(
        &self,
        image_path: &str,
        optimize: F,
    ) -> Result<StreamScreen>
    where
        F: FnOnce(&Path, &Path) -> Result<()>,
    {
        validate_screen_image_source(Path::new(image_path))?;
        self.import_screen_with(image_path, |source, destination, _, _| {
            optimize(source, destination).map(|()| None)
        })
    }

    /// Plan 268: import a video takeover. The video's first frame becomes
    /// its still (the picture optimizer reads one frame), its sound is
    /// extracted and levelled, and the file is copied as it is.
    pub fn import_screen_video(&self, video_path: &str, ffmpeg_path: &str) -> Result<StreamScreen> {
        let ffprobe_path = crate::ffmpeg::ffprobe_path_for(ffmpeg_path);
        self.import_screen_video_with(video_path, |source, still, id, screen_dir| {
            crate::video_takeover::prepare_video_takeover(
                &crate::video_takeover::VideoImportTools {
                    ffmpeg_path,
                    ffprobe_path: &ffprobe_path,
                },
                source,
                still,
                id,
                screen_dir,
                |source, destination| optimize_screen_image(source, destination, ffmpeg_path),
            )
        })
    }

    pub(crate) fn import_screen_video_with<F>(
        &self,
        video_path: &str,
        prepare: F,
    ) -> Result<StreamScreen>
    where
        F: FnOnce(&Path, &Path, &str, &Path) -> Result<StreamScreenVideo>,
    {
        crate::video_takeover::validate_video_source(Path::new(video_path))?;
        self.import_screen_with(video_path, |source, still, id, screen_dir| {
            prepare(source, still, id, screen_dir).map(Some)
        })
    }

    /// One takeover import: `prepare` writes the still at the given path
    /// (and, for a video, its managed files) and returns the video record.
    fn import_screen_with<F>(&self, image_path: &str, prepare: F) -> Result<StreamScreen>
    where
        F: FnOnce(&Path, &Path, &str, &Path) -> Result<Option<StreamScreenVideo>>,
    {
        let source_path = Path::new(image_path);
        let now = Utc::now().to_rfc3339();
        let id = Uuid::new_v4().to_string();
        let screen_dir = self.screen_assets_dir();
        std::fs::create_dir_all(&screen_dir)
            .with_context(|| format!("Could not create {}", screen_dir.display()))?;
        // The resolved folder, so a video's paths read as the list reads them.
        let canonical_dir = validate_managed_screen_root(&screen_dir)?;
        let optimized_path = screen_dir.join(format!("{id}.png"));
        let video = match prepare(source_path, &optimized_path, &id, &canonical_dir) {
            Ok(video) => video,
            Err(error) => {
                let _ = std::fs::remove_file(&optimized_path);
                crate::video_takeover::remove_video_files(&screen_dir, &id);
                return Err(error);
            }
        };
        let remove_video_files = || {
            if video.is_some() {
                crate::video_takeover::remove_video_files(&screen_dir, &id);
            }
        };
        let optimized_path =
            match resolve_managed_screen_image_path(&screen_dir, &id, &optimized_path)
                .context("Optimized Screen image did not remain a managed regular file")
            {
                Ok(path) => path,
                Err(error) => {
                    let _ = std::fs::remove_file(&optimized_path);
                    remove_video_files();
                    return Err(error);
                }
            };
        let optimized_identity = match capture_session_file_bound_identity(&optimized_path)
            .and_then(|identity| {
                identity.context("Optimized Screen image disappeared before database publication")
            }) {
            Ok(identity) => identity,
            Err(error) => {
                let _ = std::fs::remove_file(&optimized_path);
                remove_video_files();
                return Err(error);
            }
        };
        let video_json = video.as_ref().map(serde_json::to_string).transpose()?;

        let insertion = (|| -> Result<StreamScreen> {
            // Revalidate the exact managed asset immediately before the short
            // SQLite transaction. FFmpeg and directory creation have already
            // finished, so recording finalization is never queued behind them.
            let current_identity = capture_session_file_bound_identity(&optimized_path)?
                .context("Optimized Screen image disappeared before database publication")?;
            if current_identity != optimized_identity {
                bail!("Optimized Screen image changed before database publication.");
            }

            let mut conn = self.lock()?;
            let transaction = conn.transaction()?;
            let id_available: bool = transaction.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM stream_screens WHERE id = ?1)",
                params![id],
                |row| row.get(0),
            )?;
            if !id_available {
                bail!("Screen import identity already exists; retry the import.");
            }
            let next_order: i64 = transaction.query_row(
                "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM stream_screens",
                [],
                |row| row.get(0),
            )?;
            let screen = StreamScreen {
                id: id.clone(),
                name: screen_name_from_path(image_path),
                image_path: optimized_path.display().to_string(),
                thumbnail_path: None,
                sort_order: next_order,
                status: StreamScreenStatus::Ready,
                created_at: now.clone(),
                updated_at: now.clone(),
                video: video.clone(),
            };
            transaction.execute(
                "INSERT INTO stream_screens (
                    id, name, image_path, thumbnail_path, sort_order, status, created_at, updated_at,
                    video_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    screen.id,
                    screen.name,
                    screen.image_path,
                    screen.thumbnail_path,
                    screen.sort_order,
                    serde_json::to_string(&screen.status)?,
                    screen.created_at,
                    screen.updated_at,
                    video_json,
                ],
            )?;
            transaction.commit()?;
            Ok(screen)
        })();

        if insertion.is_err() {
            // A failed COMMIT has an outcome-unknown edge on some storage
            // failures. Never delete an exact optimized asset until a fresh
            // short read proves SQLite did not adopt it.
            let asset_was_adopted = self
                .lock()
                .and_then(|conn| {
                    conn.query_row(
                        "SELECT EXISTS(
                            SELECT 1 FROM stream_screens
                            WHERE id = ?1 AND image_path = ?2
                         )",
                        params![id, optimized_path.display().to_string()],
                        |row| row.get::<_, bool>(0),
                    )
                    .map_err(Into::into)
                })
                // If SQLite itself cannot answer, retaining an orphan is
                // safer than deleting a potentially referenced Screen.
                .unwrap_or(true);
            if !asset_was_adopted
                && capture_session_file_bound_identity(&optimized_path)
                    .ok()
                    .flatten()
                    .as_ref()
                    == Some(&optimized_identity)
            {
                let _ = std::fs::remove_file(&optimized_path);
                remove_video_files();
            }
        }
        insertion
    }

    pub fn list_stream_screens(&self) -> Result<Vec<StreamScreen>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, image_path, thumbnail_path, sort_order, status, created_at, updated_at,
                    video_json
             FROM stream_screens
             ORDER BY sort_order ASC, created_at ASC",
        )?;
        let rows = stmt.query_map([], stream_screen_from_row)?;
        let screens = rows.collect::<Result<Vec<_>, _>>()?;
        Ok(screens
            .into_iter()
            .map(|screen| self.validate_stream_screen(screen))
            .collect())
    }

    pub fn rename_stream_screen(&self, screen_id: &str, name: &str) -> Result<StreamScreen> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            anyhow::bail!("Screen name cannot be empty.");
        }

        let conn = self.lock()?;
        let updated_at = Utc::now().to_rfc3339();
        let changed = conn.execute(
            "UPDATE stream_screens SET name = ?2, updated_at = ?3 WHERE id = ?1",
            params![screen_id, trimmed, updated_at],
        )?;
        if changed == 0 {
            anyhow::bail!("Screen not found.");
        }

        self.stream_screen_by_id_locked(&conn, screen_id)
    }

    /// Plan 268 V4: a video takeover's Loop and Volume (−24 to +12 dB).
    pub fn set_stream_screen_video_options(
        &self,
        screen_id: &str,
        loop_playback: Option<bool>,
        volume_db: Option<f64>,
    ) -> Result<StreamScreen> {
        let conn = self.lock()?;
        let screen = self
            .stream_screen_by_id_raw_locked(&conn, screen_id)
            .optional()?
            .context("Screen not found.")?;
        let Some(mut video) = screen.video else {
            bail!("This takeover is not a video.");
        };
        if let Some(loop_playback) = loop_playback {
            video.loop_playback = loop_playback;
        }
        if let Some(volume_db) = volume_db {
            if !volume_db.is_finite() {
                bail!("Volume must be a number.");
            }
            video.volume_db = crate::sound_loudness::round_tenth(volume_db.clamp(
                crate::video_takeover::MIN_VOLUME_DB,
                crate::video_takeover::MAX_VOLUME_DB,
            ));
        }
        conn.execute(
            "UPDATE stream_screens SET video_json = ?2, updated_at = ?3 WHERE id = ?1",
            params![
                screen_id,
                serde_json::to_string(&video)?,
                Utc::now().to_rfc3339()
            ],
        )?;
        self.stream_screen_by_id_locked(&conn, screen_id)
    }

    pub fn delete_stream_screen(&self, screen_id: &str) -> Result<()> {
        let mut conn = self.lock()?;
        let screen = self
            .stream_screen_by_id_raw_locked(&conn, screen_id)
            .optional()?;
        let Some(screen) = screen else {
            anyhow::bail!("Screen not found.");
        };

        // Invalid persisted paths are retired from SQLite without ever being
        // followed or deleted. In particular, a forged row cannot turn
        // screens.delete into an arbitrary file deletion primitive.
        let managed_image_path = resolve_managed_screen_image_path(
            &self.screen_assets_dir(),
            &screen.id,
            Path::new(&screen.image_path),
        )
        .ok();

        // Removing the row and clearing activeScreenId are one authoritative
        // transition. The managed asset is deliberately left untouched until
        // that transaction commits, so an SQLite failure can roll back to a
        // fully usable Screen rather than a row pointing at a deleted file.
        let transaction = conn.transaction()?;
        transaction.execute(
            "DELETE FROM stream_screens WHERE id = ?1",
            params![screen_id],
        )?;
        if self.active_screen_id_locked(&transaction)?.as_deref() == Some(screen_id) {
            self.save_setting_locked(&transaction, "activeScreenId", &Option::<String>::None)?;
        }
        transaction.commit()?;
        drop(conn);

        // Once SQLite is authoritative, asset cleanup is best effort. A
        // cleanup failure may leave an inert orphan, but must not report a
        // false transactional failure that makes the caller roll output back
        // to a Screen whose row is already gone.
        if let Some(path) = managed_image_path
            && let Err(error) = std::fs::remove_file(&path)
        {
            tracing::warn!(
                path = %path.display(),
                "Could not remove deleted Screen asset after database commit: {error}"
            );
        }
        // Plan 268: a video takeover's video and sound go with it. Only the
        // managed names for this id are touched, never a stored path.
        if screen.video.is_some() && Uuid::parse_str(&screen.id).is_ok() {
            crate::video_takeover::remove_video_files(&self.screen_assets_dir(), &screen.id);
        }
        Ok(())
    }

    pub fn reorder_stream_screens(&self, screen_ids: &[String]) -> Result<Vec<StreamScreen>> {
        let conn = self.lock()?;
        let existing_ids = {
            let mut stmt = conn.prepare("SELECT id FROM stream_screens")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let existing = existing_ids.iter().collect::<HashSet<_>>();
        let requested = screen_ids.iter().collect::<HashSet<_>>();
        if existing.len() != requested.len()
            || existing_ids.len() != screen_ids.len()
            || existing != requested
        {
            anyhow::bail!("Screen reorder must include every Screen exactly once.");
        }

        let updated_at = Utc::now().to_rfc3339();
        for (index, screen_id) in screen_ids.iter().enumerate() {
            conn.execute(
                "UPDATE stream_screens SET sort_order = ?2, updated_at = ?3 WHERE id = ?1",
                params![screen_id, index as i64, updated_at],
            )?;
        }

        drop(conn);
        self.list_stream_screens()
    }

    // --- Banners (plan 186) ------------------------------------------------

    /// Every banner in Assets order, which is also the drawing order.
    pub(crate) fn list_banners(&self) -> Result<Vec<Banner>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {BANNER_COLUMNS} FROM banners ORDER BY sort_order ASC, created_at ASC"
        ))?;
        let rows = stmt.query_map([], banner_from_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub(crate) fn banner_by_id(&self, id: &str) -> Result<Banner> {
        let conn = self.lock()?;
        banner_by_id_locked(&conn, id)
    }

    pub(crate) fn count_banners(&self) -> Result<usize> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM banners", [], |row| row.get(0))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Inserts an imported banner last in Assets order: hidden, both
    /// "Appears in" switches on, opacity 1.0, no timer. The count cap is
    /// checked again inside the transaction so two imports can never exceed
    /// it, and a refusal rolls back.
    pub(crate) fn insert_banner(&self, new: NewBanner, max_count: usize) -> Result<Banner> {
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let count: i64 =
            transaction.query_row("SELECT COUNT(*) FROM banners", [], |row| row.get(0))?;
        if usize::try_from(count).unwrap_or(usize::MAX) >= max_count {
            bail!(REFUSAL_TOO_MANY);
        }
        let next_order: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM banners",
            [],
            |row| row.get(0),
        )?;
        let banner = Banner {
            image_file: banner_image_file_name(&new.id),
            thumbnail_file: banner_thumbnail_file_name(&new.id),
            id: new.id,
            name: new.name,
            kind: new.kind,
            width: new.width,
            height: new.height,
            has_alpha: new.has_alpha,
            sort_order: next_order,
            shown: false,
            horizontal: new.horizontal,
            vertical: new.vertical,
            show_on_stream: true,
            show_in_recording: true,
            opacity: 1.0,
            hide_after_sec: None,
            repeat_every_min: None,
            created_at: now.clone(),
            updated_at: now,
        };
        transaction.execute(
            "INSERT INTO banners (
                id, name, image_file, thumbnail_file, width, height, has_alpha, sort_order,
                shown, horizontal_json, vertical_json, show_on_stream, show_in_recording,
                opacity, hide_after_sec, repeat_every_min, created_at, updated_at, kind
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            params![
                banner.id,
                banner.name,
                banner.image_file,
                banner.thumbnail_file,
                banner.width,
                banner.height,
                banner.has_alpha,
                banner.sort_order,
                banner.shown,
                serde_json::to_string(&banner.horizontal)?,
                serde_json::to_string(&banner.vertical)?,
                banner.show_on_stream,
                banner.show_in_recording,
                banner.opacity,
                banner.hide_after_sec,
                banner.repeat_every_min,
                banner.created_at,
                banner.updated_at,
                banner.kind.column(),
            ],
        )?;
        transaction.commit()?;
        Ok(banner)
    }

    /// Plan 232 D10: an HTML overlay's own picture was saved as its stored
    /// image. Records whether it has see-through pixels and bumps
    /// `updated_at` so every thumbnail reloads.
    pub(crate) fn mark_banner_picture_saved(&self, id: &str, has_alpha: bool) -> Result<Banner> {
        let conn = self.lock()?;
        let mut banner = banner_by_id_locked(&conn, id)?;
        banner.has_alpha = has_alpha;
        banner.updated_at = Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE banners SET has_alpha = ?2, updated_at = ?3 WHERE id = ?1",
            params![banner.id, banner.has_alpha, banner.updated_at],
        )?;
        Ok(banner)
    }

    /// Applies a validated `banners.update`. A field left `None` keeps its
    /// stored value; `Some(None)` on a timer turns that timer off.
    pub(crate) fn update_banner(&self, id: &str, update: BannerUpdate) -> Result<Banner> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let mut banner = banner_by_id_locked(&transaction, id)?;
        if let Some(name) = update.name {
            banner.name = name;
        }
        if let Some(rect) = update.horizontal {
            banner.horizontal = rect;
        }
        if let Some(rect) = update.vertical {
            banner.vertical = rect;
        }
        if let Some(value) = update.show_on_stream {
            banner.show_on_stream = value;
        }
        if let Some(value) = update.show_in_recording {
            banner.show_in_recording = value;
        }
        if let Some(value) = update.opacity {
            banner.opacity = value;
        }
        if let Some(value) = update.hide_after_sec {
            banner.hide_after_sec = value;
        }
        if let Some(value) = update.repeat_every_min {
            banner.repeat_every_min = value;
        }
        banner.updated_at = Utc::now().to_rfc3339();
        transaction.execute(
            "UPDATE banners SET name = ?2, horizontal_json = ?3, vertical_json = ?4,
                    show_on_stream = ?5, show_in_recording = ?6, opacity = ?7,
                    hide_after_sec = ?8, repeat_every_min = ?9, updated_at = ?10
             WHERE id = ?1",
            params![
                banner.id,
                banner.name,
                serde_json::to_string(&banner.horizontal)?,
                serde_json::to_string(&banner.vertical)?,
                banner.show_on_stream,
                banner.show_in_recording,
                banner.opacity,
                banner.hide_after_sec,
                banner.repeat_every_min,
                banner.updated_at,
            ],
        )?;
        transaction.commit()?;
        Ok(banner)
    }

    /// `ids` is the new Assets order and must name every banner exactly once.
    pub(crate) fn reorder_banners(&self, ids: &[String]) -> Result<Vec<Banner>> {
        let conn = self.lock()?;
        let existing_ids = {
            let mut stmt = conn.prepare("SELECT id FROM banners")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let existing = existing_ids.iter().collect::<HashSet<_>>();
        let requested = ids.iter().collect::<HashSet<_>>();
        if existing.len() != requested.len()
            || existing_ids.len() != ids.len()
            || existing != requested
        {
            bail!("Banner reorder must include every banner exactly once.");
        }

        let updated_at = Utc::now().to_rfc3339();
        for (index, id) in ids.iter().enumerate() {
            conn.execute(
                "UPDATE banners SET sort_order = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, index as i64, updated_at],
            )?;
        }

        drop(conn);
        self.list_banners()
    }

    /// The row only. `banners::delete_banner` owns the session refusal, the
    /// path guard and the files, and calls this once SQLite may commit.
    pub(crate) fn delete_banner_row(&self, id: &str) -> Result<()> {
        let conn = self.lock()?;
        let changed = conn.execute("DELETE FROM banners WHERE id = ?1", params![id])?;
        if changed == 0 {
            bail!("Banner not found.");
        }
        Ok(())
    }

    /// Show a banner, idempotently, under the cap of `max_shown` showing at
    /// once. The cap is enforced here, in the backend, not only in the UI.
    pub(crate) fn show_banner(&self, id: &str, max_shown: usize) -> Result<Banner> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let mut banner = banner_by_id_locked(&transaction, id)?;
        if banner.shown {
            return Ok(banner);
        }
        let shown: i64 =
            transaction.query_row("SELECT COUNT(*) FROM banners WHERE shown = 1", [], |row| {
                row.get(0)
            })?;
        if usize::try_from(shown).unwrap_or(usize::MAX) >= max_shown {
            bail!(REFUSAL_FOUR_SHOWING);
        }
        banner.shown = true;
        banner.updated_at = Utc::now().to_rfc3339();
        transaction.execute(
            "UPDATE banners SET shown = 1, updated_at = ?2 WHERE id = ?1",
            params![banner.id, banner.updated_at],
        )?;
        transaction.commit()?;
        Ok(banner)
    }

    pub(crate) fn hide_banner(&self, id: &str) -> Result<Banner> {
        let conn = self.lock()?;
        let mut banner = banner_by_id_locked(&conn, id)?;
        if banner.shown {
            banner.shown = false;
            banner.updated_at = Utc::now().to_rfc3339();
            conn.execute(
                "UPDATE banners SET shown = 0, updated_at = ?2 WHERE id = ?1",
                params![banner.id, banner.updated_at],
            )?;
        }
        Ok(banner)
    }

    pub(crate) fn hide_all_banners(&self) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE banners SET shown = 0, updated_at = ?1 WHERE shown = 1",
            params![Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    // --- Sounds (plan 189) ---------------------------------------------------

    pub(crate) fn sound_by_id(&self, id: &str) -> Result<Sound> {
        let conn = self.lock()?;
        sound_by_id_locked(&conn, id)
    }

    /// The sound seeded from a starter slug, if the streamer still has it.
    pub(crate) fn sound_by_starter(&self, slug: &str) -> Result<Option<Sound>> {
        let conn = self.lock()?;
        sound_by_starter_locked(&conn, slug)
    }

    pub(crate) fn count_sounds(&self) -> Result<usize> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM sounds", [], |row| row.get(0))?;
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    /// Every sound's duration added up (D8: 5 minutes in all).
    pub(crate) fn total_sound_duration_ms(&self) -> Result<u64> {
        let conn = self.lock()?;
        total_sound_duration_ms_locked(&conn)
    }

    /// Inserts an imported sound last in board order with its key: a user
    /// import takes the lowest free key 1-9, a starter its manifest key when
    /// free, else none. Both caps (D8) are checked again inside the
    /// transaction so two imports can never exceed them. A starter whose slug
    /// is already present returns the existing sound, so a rerun of the seed
    /// never duplicates.
    pub(crate) fn insert_sound(&self, new: NewSound) -> Result<Sound> {
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        if let Some(slug) = new.starter.as_deref()
            && let Some(existing) = sound_by_starter_locked(&transaction, slug)?
        {
            transaction.commit()?;
            return Ok(existing);
        }
        let count: i64 =
            transaction.query_row("SELECT COUNT(*) FROM sounds", [], |row| row.get(0))?;
        if usize::try_from(count).unwrap_or(usize::MAX) >= SOUND_MAX_COUNT {
            bail!(REFUSAL_SOUND_TOO_MANY);
        }
        let total = total_sound_duration_ms_locked(&transaction)?;
        if total.saturating_add(u64::from(new.duration_ms)) > SOUND_TOTAL_MAX_DURATION_MS {
            bail!(REFUSAL_SOUNDS_TOTAL_TOO_LONG);
        }
        let next_order: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM sounds",
            [],
            |row| row.get(0),
        )?;
        let taken = {
            let mut stmt =
                transaction.prepare("SELECT hotkey FROM sounds WHERE hotkey IS NOT NULL")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let hotkey = if new.starter.is_some() {
            starter_hotkey(new.hotkey.as_deref(), &taken)
        } else {
            lowest_free_hotkey(&taken)
        };
        let sound = Sound {
            file: sound_file_name(&new.id),
            id: new.id,
            name: new.name,
            duration_ms: new.duration_ms,
            loudness_lufs: new.loudness_lufs,
            level_db: new.level_db,
            volume_db: 0,
            mode: SoundMode::OneShot,
            hotkey,
            starter: new.starter,
            sort_order: next_order,
            created_at: now.clone(),
            updated_at: now,
        };
        transaction.execute(
            "INSERT INTO sounds (
                id, name, file, duration_ms, loudness_lufs, level_db, volume_db, mode,
                hotkey, starter, sort_order, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                sound.id,
                sound.name,
                sound.file,
                sound.duration_ms,
                sound.loudness_lufs,
                sound.level_db,
                sound.volume_db,
                sound_mode_to_db(sound.mode),
                sound.hotkey,
                sound.starter,
                sound.sort_order,
                sound.created_at,
                sound.updated_at,
            ],
        )?;
        transaction.commit()?;
        Ok(sound)
    }

    /// Applies a validated `sounds.update`. A field left `None` keeps its
    /// value; a key another sound holds moves to this one.
    pub(crate) fn update_sound(&self, id: &str, update: SoundUpdate) -> Result<Sound> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let mut sound = sound_by_id_locked(&transaction, id)?;
        if let Some(name) = update.name {
            sound.name = name;
        }
        if let Some(volume_db) = update.volume_db {
            sound.volume_db = volume_db;
        }
        if let Some(mode) = update.mode {
            sound.mode = mode;
        }
        sound.updated_at = Utc::now().to_rfc3339();
        if let Some(hotkey) = update.hotkey {
            if let Some(key) = hotkey.as_deref() {
                transaction.execute(
                    "UPDATE sounds SET hotkey = NULL, updated_at = ?2 WHERE hotkey = ?1 AND id != ?3",
                    params![key, sound.updated_at, sound.id],
                )?;
            }
            sound.hotkey = hotkey;
        }
        transaction.execute(
            "UPDATE sounds SET name = ?2, volume_db = ?3, mode = ?4, hotkey = ?5, updated_at = ?6
             WHERE id = ?1",
            params![
                sound.id,
                sound.name,
                sound.volume_db,
                sound_mode_to_db(sound.mode),
                sound.hotkey,
                sound.updated_at,
            ],
        )?;
        transaction.commit()?;
        Ok(sound)
    }

    /// `ids` is the new board order and must name every sound exactly once.
    pub(crate) fn reorder_sounds(&self, ids: &[String]) -> Result<Vec<Sound>> {
        let conn = self.lock()?;
        let existing_ids = {
            let mut stmt = conn.prepare("SELECT id FROM sounds")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let existing = existing_ids.iter().collect::<HashSet<_>>();
        let requested = ids.iter().collect::<HashSet<_>>();
        if existing.len() != requested.len()
            || existing_ids.len() != ids.len()
            || existing != requested
        {
            bail!("Sound reorder must include every sound exactly once.");
        }
        let updated_at = Utc::now().to_rfc3339();
        for (index, id) in ids.iter().enumerate() {
            conn.execute(
                "UPDATE sounds SET sort_order = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, index as i64, updated_at],
            )?;
        }
        list_sounds_locked(&conn)
    }

    /// The row only. `sound_store::delete_sound` owns the voices, the path
    /// guard and the file, and calls this once SQLite may commit.
    pub(crate) fn delete_sound_row(&self, id: &str) -> Result<()> {
        let conn = self.lock()?;
        let changed = conn.execute("DELETE FROM sounds WHERE id = ?1", params![id])?;
        if changed == 0 {
            bail!("Sound not found.");
        }
        Ok(())
    }

    /// The one-row `sound_settings` table.
    pub(crate) fn sound_settings(&self) -> Result<SoundSettings> {
        let conn = self.lock()?;
        sound_settings_locked(&conn)
    }

    /// Applies a validated `sounds.settings`: only the fields present change.
    pub(crate) fn update_sound_settings(
        &self,
        params: &SoundboardSettingsParams,
    ) -> Result<SoundSettings> {
        let conn = self.lock()?;
        let mut settings = sound_settings_locked(&conn)?;
        if let Some(volume_db) = params.volume_db {
            settings.volume_db = volume_db;
        }
        if let Some(monitor) = params.monitor {
            settings.monitor = monitor;
        }
        if let Some(seeded) = params.starters_seeded {
            settings.starters_seeded = seeded;
        }
        conn.execute(
            "UPDATE sound_settings SET volume_db = ?1, monitor = ?2, starters_seeded = ?3
             WHERE id = 1",
            params![
                settings.volume_db,
                settings.monitor,
                settings.starters_seeded
            ],
        )?;
        Ok(settings)
    }

    /// `sounds.list` and `sounds.changed`: the sounds and the settings in one
    /// read.
    pub(crate) fn soundboard_state(&self) -> Result<SoundboardState> {
        let conn = self.lock()?;
        let settings = sound_settings_locked(&conn)?;
        Ok(SoundboardState {
            sounds: list_sounds_locked(&conn)?,
            volume_db: settings.volume_db,
            monitor: settings.monitor,
            starters_seeded: settings.starters_seeded,
        })
    }

    // --- Chat commands (plan 226) -------------------------------------------

    /// `chatCommands.list` and `chatCommands.changed`: every command A–Z by
    /// name and the `!commands` switch (default on), in one read.
    pub(crate) fn chat_commands_state(&self) -> Result<ChatCommandsState> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {CHAT_COMMAND_COLUMNS} FROM chat_commands ORDER BY name ASC"
        ))?;
        let commands = stmt
            .query_map([], chat_command_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        let list_enabled = conn
            .query_row(
                "SELECT value_json FROM app_settings WHERE key = ?1",
                params![crate::chat_commands::LIST_ENABLED_SETTING_KEY],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .and_then(|value_json| serde_json::from_str::<bool>(&value_json).ok())
            .unwrap_or(true);
        Ok(ChatCommandsState {
            commands,
            list_enabled,
        })
    }

    /// Creates (`id` absent) or replaces one validated command. An unknown
    /// id, a name another command holds and the count cap are checked inside
    /// the transaction, so two saves can never break them; a refusal rolls
    /// back with the editor's words.
    pub(crate) fn save_chat_command(
        &self,
        id: Option<&str>,
        draft: &ChatCommandDraft,
    ) -> Result<ChatCommand> {
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock()?;
        let transaction = conn.transaction()?;
        let existing = match id {
            Some(id) => Some(
                transaction
                    .query_row(
                        &format!("SELECT {CHAT_COMMAND_COLUMNS} FROM chat_commands WHERE id = ?1"),
                        params![id],
                        chat_command_from_row,
                    )
                    .optional()?
                    .context(crate::chat_commands::REFUSAL_GONE)?,
            ),
            None => None,
        };
        let holder: Option<String> = transaction
            .query_row(
                "SELECT id FROM chat_commands WHERE name = ?1",
                params![draft.name],
                |row| row.get(0),
            )
            .optional()?;
        if holder.is_some_and(|holder| Some(holder.as_str()) != id) {
            bail!(crate::chat_commands::duplicate_name_error(&draft.name));
        }
        let command = match existing {
            Some(existing) => {
                let command = ChatCommand {
                    name: draft.name.clone(),
                    description: draft.description.clone(),
                    reply: draft.reply.clone(),
                    enabled: draft.enabled,
                    updated_at: now,
                    ..existing
                };
                transaction.execute(
                    "UPDATE chat_commands SET name = ?2, description = ?3, reply = ?4,
                        enabled = ?5, updated_at = ?6
                     WHERE id = ?1",
                    params![
                        command.id,
                        command.name,
                        command.description,
                        command.reply,
                        command.enabled,
                        command.updated_at,
                    ],
                )?;
                command
            }
            None => {
                let count: i64 =
                    transaction
                        .query_row("SELECT COUNT(*) FROM chat_commands", [], |row| row.get(0))?;
                if usize::try_from(count).unwrap_or(usize::MAX) >= crate::chat_commands::MAX_COUNT {
                    bail!(crate::chat_commands::REFUSAL_TOO_MANY);
                }
                let command = ChatCommand {
                    id: Uuid::new_v4().to_string(),
                    name: draft.name.clone(),
                    description: draft.description.clone(),
                    reply: draft.reply.clone(),
                    enabled: draft.enabled,
                    created_at: now.clone(),
                    updated_at: now,
                };
                transaction.execute(
                    "INSERT INTO chat_commands (
                        id, name, description, reply, enabled, created_at, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        command.id,
                        command.name,
                        command.description,
                        command.reply,
                        command.enabled,
                        command.created_at,
                        command.updated_at,
                    ],
                )?;
                command
            }
        };
        transaction.commit()?;
        Ok(command)
    }

    pub(crate) fn delete_chat_command(&self, id: &str) -> Result<()> {
        let conn = self.lock()?;
        let changed = conn.execute("DELETE FROM chat_commands WHERE id = ?1", params![id])?;
        if changed == 0 {
            bail!(crate::chat_commands::REFUSAL_GONE);
        }
        Ok(())
    }

    pub(crate) fn active_stream_screen_selection(&self) -> Result<ActiveStreamScreenSelection> {
        let conn = self.lock()?;
        let Some(screen_id) = self.active_screen_id_locked(&conn)? else {
            return Ok(ActiveStreamScreenSelection::Inactive);
        };
        let screen = self
            .stream_screen_by_id_raw_locked(&conn, &screen_id)
            .optional()?
            .map(|screen| self.validate_stream_screen(screen));
        Ok(match screen {
            Some(screen) if screen.status == StreamScreenStatus::Ready => {
                ActiveStreamScreenSelection::Ready(screen)
            }
            _ => ActiveStreamScreenSelection::Unavailable { screen_id },
        })
    }

    /// Pure snapshot read. Retirement of a missing/tampered active asset owns
    /// output state too, so only Main's active-screen transition may clear the
    /// persisted pointer.
    pub fn active_stream_screen(&self) -> Result<Option<StreamScreen>> {
        Ok(match self.active_stream_screen_selection()? {
            ActiveStreamScreenSelection::Ready(screen) => Some(screen),
            ActiveStreamScreenSelection::Inactive
            | ActiveStreamScreenSelection::Unavailable { .. } => None,
        })
    }

    pub fn stream_screen_by_id(&self, screen_id: &str) -> Result<StreamScreen> {
        let conn = self.lock()?;
        self.stream_screen_by_id_locked(&conn, screen_id)
    }

    pub fn activate_stream_screen(&self, screen_id: &str) -> Result<StreamScreen> {
        let conn = self.lock()?;
        let screen = self.stream_screen_by_id_locked(&conn, screen_id)?;
        if screen.status != StreamScreenStatus::Ready {
            anyhow::bail!("Screen image is missing and cannot be activated.");
        }
        self.save_setting_locked(&conn, "activeScreenId", &Some(screen_id.to_string()))?;
        Ok(screen)
    }

    /// Re-resolve an active takeover from its authoritative persisted row at
    /// the compositor boundary. Caller-supplied/stale paths are ignored, and
    /// a path that was swapped after activation becomes a pathless Missing
    /// screen before the image decoder can touch it.
    pub(crate) fn revalidate_stream_screen_for_compositor(
        &self,
        requested: StreamScreen,
    ) -> StreamScreen {
        match self.stream_screen_by_id(&requested.id) {
            Ok(screen) => screen,
            Err(_) => {
                // Compositor unit tests use synthetic in-memory screens that
                // deliberately have no database row. Production must fail
                // closed for the same input.
                #[cfg(test)]
                {
                    requested
                }
                #[cfg(not(test))]
                {
                    missing_stream_screen(requested)
                }
            }
        }
    }

    pub fn clear_active_stream_screen(&self) -> Result<()> {
        let conn = self.lock()?;
        self.save_setting_locked(&conn, "activeScreenId", &Option::<String>::None)
    }

    /// A takeover never survives a relaunch. A fresh backend has no takeover
    /// output, so a pointer left by the previous run is stale by definition;
    /// left in place it would be composited into the next recording while the
    /// Studio shows nothing selected. Returns the retired id, if any.
    pub fn retire_active_stream_screen_at_launch(&self) -> Result<Option<String>> {
        let conn = self.lock()?;
        let Some(screen_id) = self.active_screen_id_locked(&conn)? else {
            return Ok(None);
        };
        self.save_setting_locked(&conn, "activeScreenId", &Option::<String>::None)?;
        Ok(Some(screen_id))
    }

    fn stream_screen_by_id_locked(
        &self,
        conn: &Connection,
        screen_id: &str,
    ) -> Result<StreamScreen> {
        let screen = self.stream_screen_by_id_raw_locked(conn, screen_id)?;
        Ok(self.validate_stream_screen(screen))
    }

    fn stream_screen_by_id_raw_locked(
        &self,
        conn: &Connection,
        screen_id: &str,
    ) -> rusqlite::Result<StreamScreen> {
        conn.query_row(
            "SELECT id, name, image_path, thumbnail_path, sort_order, status, created_at, updated_at,
                    video_json
             FROM stream_screens
             WHERE id = ?1",
            params![screen_id],
            stream_screen_from_row,
        )
    }

    fn validate_stream_screen(&self, mut screen: StreamScreen) -> StreamScreen {
        match resolve_managed_screen_image_path(
            &self.screen_assets_dir(),
            &screen.id,
            Path::new(&screen.image_path),
        ) {
            Ok(path) => {
                screen.image_path = path.display().to_string();
                // Takeover thumbnails are not currently generated. Never echo
                // an old/tampered auxiliary path merely because the primary
                // image was valid.
                screen.thumbnail_path = None;
                match screen.video.take() {
                    None => screen,
                    Some(video) => match self.validate_screen_video(&screen.id, video) {
                        Some(video) => {
                            screen.video = Some(video);
                            screen
                        }
                        // A video takeover whose video is gone is missing,
                        // never silently a picture.
                        None => missing_stream_screen(screen),
                    },
                }
            }
            Err(_) => missing_stream_screen(screen),
        }
    }

    /// Plan 268: the video's managed files, resolved; `None` when the video
    /// itself is gone. A missing sound plays the picture silent.
    fn validate_screen_video(
        &self,
        screen_id: &str,
        mut video: StreamScreenVideo,
    ) -> Option<StreamScreenVideo> {
        let root = self.screen_assets_dir();
        let video_path = Path::new(&video.file_path);
        let extension = video_path
            .extension()
            .and_then(|value| value.to_str())
            .filter(|value| crate::video_takeover::is_video_extension(value))?
            .to_string();
        video.file_path = resolve_managed_screen_asset(&root, screen_id, video_path, &extension)
            .ok()?
            .display()
            .to_string();
        video.audio_path = video.audio_path.as_deref().and_then(|audio| {
            resolve_managed_screen_asset(&root, screen_id, Path::new(audio), "wav")
                .ok()
                .map(|path| path.display().to_string())
        });
        Some(video)
    }

    fn active_screen_id_locked(&self, conn: &Connection) -> Result<Option<String>> {
        let value_json = conn
            .query_row(
                "SELECT value_json FROM app_settings WHERE key = 'activeScreenId'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        match value_json {
            Some(value) => Ok(serde_json::from_str::<Option<String>>(&value)?),
            None => Ok(None),
        }
    }

    fn save_setting_locked<T: serde::Serialize>(
        &self,
        conn: &Connection,
        key: &str,
        value: &T,
    ) -> Result<()> {
        conn.execute(
            "INSERT INTO app_settings (key, value_json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![key, serde_json::to_string(value)?, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    #[allow(dead_code)]
    fn validate_platform_account_input(&self, account: &UpsertPlatformAccount) -> Result<()> {
        if matches!(account.platform, StreamPlatform::Custom) {
            anyhow::bail!("Custom RTMP does not support OAuth accounts.");
        }
        if account.account_id.trim().is_empty() {
            anyhow::bail!("Platform account id cannot be empty.");
        }
        if account.account_label.trim().is_empty() {
            anyhow::bail!("Platform account label cannot be empty.");
        }
        Ok(())
    }

    fn platform_account_by_platform_locked(
        &self,
        conn: &Connection,
        platform: StreamPlatform,
    ) -> Result<PlatformAccount> {
        conn.query_row(
            "SELECT id, platform, account_id, account_label, account_handle, avatar_url,
                    scopes_json, token_secret_ref, refresh_token_secret_ref, stream_key_secret_ref,
                    expires_at, connected_at, updated_at, status
             FROM platform_accounts
             WHERE platform = ?1",
            params![stream_platform_id(platform)],
            |row| self.platform_account_from_row(row),
        )
        .map_err(Into::into)
    }

    fn platform_account_from_row(
        &self,
        row: &rusqlite::Row<'_>,
    ) -> rusqlite::Result<PlatformAccount> {
        let platform_id: String = row.get(1)?;
        let scopes_json: String = row.get(6)?;
        let status_json: String = row.get(13)?;
        Ok(PlatformAccount {
            id: row.get(0)?,
            platform: stream_platform_from_id(&platform_id).unwrap_or(StreamPlatform::Custom),
            account_id: row.get(2)?,
            account_label: row.get(3)?,
            account_handle: row.get(4)?,
            avatar_url: row.get(5)?,
            scopes: serde_json::from_str(&scopes_json).unwrap_or_default(),
            access_token_present: row.get::<_, Option<String>>(7)?.is_some(),
            refresh_token_present: row.get::<_, Option<String>>(8)?.is_some(),
            stream_key_present: row.get::<_, Option<String>>(9)?.is_some(),
            expires_at: row.get(10)?,
            connected_at: row.get(11)?,
            updated_at: row.get(12)?,
            status: serde_json::from_str(&status_json)
                .unwrap_or(PlatformAccountStatus::NeedsReconnect),
        })
    }

    fn platform_account_credentials_from_row(
        &self,
        row: &rusqlite::Row<'_>,
    ) -> rusqlite::Result<PlatformAccountCredentials> {
        let account = self.platform_account_from_row(row)?;
        Ok(PlatformAccountCredentials {
            account,
            token_secret_ref: row.get(7)?,
            refresh_token_secret_ref: row.get(8)?,
            stream_key_secret_ref: row.get(9)?,
            write_generation: row.get::<_, i64>(14)?.max(0) as u64,
        })
    }

    fn platform_account_write_expectation_locked(
        &self,
        conn: &Connection,
        platform: StreamPlatform,
    ) -> Result<PlatformAccountWriteExpectation> {
        let platform_id = stream_platform_id(platform);
        let generation = conn
            .query_row(
                "SELECT generation FROM platform_account_write_generations WHERE platform = ?1",
                params![platform_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0)
            .max(0) as u64;
        let refs = conn
            .query_row(
                "SELECT token_secret_ref, refresh_token_secret_ref, stream_key_secret_ref
                 FROM platform_accounts WHERE platform = ?1",
                params![platform_id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?;
        Ok(match refs {
            Some((token_secret_ref, refresh_token_secret_ref, stream_key_secret_ref)) => {
                PlatformAccountWriteExpectation {
                    exists: true,
                    token_secret_ref,
                    refresh_token_secret_ref,
                    stream_key_secret_ref,
                    generation,
                }
            }
            None => PlatformAccountWriteExpectation::absent(generation),
        })
    }

    fn set_platform_account_generation_locked(
        &self,
        conn: &Connection,
        platform: StreamPlatform,
        generation: u64,
    ) -> Result<()> {
        let generation = i64::try_from(generation)
            .context("Platform account write generation exceeded SQLite bounds")?;
        conn.execute(
            "INSERT INTO platform_account_write_generations (platform, generation)
             VALUES (?1, ?2)
             ON CONFLICT(platform) DO UPDATE SET generation = excluded.generation",
            params![stream_platform_id(platform), generation],
        )?;
        Ok(())
    }

    pub(crate) fn screen_assets_dir(&self) -> PathBuf {
        if let Some(parent) = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            return parent.join("Screens");
        }

        std::env::temp_dir().join("videorc-screens")
    }

    /// The managed `Banners` directory beside `Screens` (plan 186). Only
    /// basenames reach the renderer; main's `videorc-asset://banner/<file>`
    /// resolver and the compositor join them onto this root.
    pub(crate) fn banner_assets_dir(&self) -> PathBuf {
        if let Some(parent) = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            return parent.join("Banners");
        }

        std::env::temp_dir().join("videorc-banners")
    }

    /// The chat image cache beside the database (plan 260 S1.5a): the
    /// `avatar-cache` folder Electron main kept in its userData folder, which
    /// is this folder on macOS and Windows, so the cache carries over.
    pub(crate) fn chat_image_cache_dir(&self) -> PathBuf {
        if let Some(parent) = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            return parent.join(crate::chat_images::CACHE_DIR_NAME);
        }

        std::env::temp_dir().join("videorc-avatar-cache")
    }

    /// The managed `Sounds` directory beside `Screens` and `Banners` (plan
    /// 189). Only basenames reach the renderer; main's
    /// `videorc-asset://sound/<file>` resolver and the player join them onto
    /// this root.
    pub(crate) fn sound_assets_dir(&self) -> PathBuf {
        if let Some(parent) = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            return parent.join("Sounds");
        }

        std::env::temp_dir().join("videorc-sounds")
    }

    #[cfg(test)]
    pub(crate) fn migrate_for_marker_test(&self) {
        self.migrate().unwrap();
    }

    /// Creates the schema, or brings an older one up to date, in ONE
    /// transaction (W238). Every statement on its own is a commit, and every
    /// commit waits for the disk (`synchronous = FULL`): a new database took
    /// more than 100 of those waits. On Windows just after a boot, with the
    /// disk busy, that was a minute or more of a first start, and past 90 s
    /// the supervisor ended the engine as hung in the middle of it. One transaction waits
    /// once, and a start cut off leaves the database as it was.
    #[cfg(test)]
    fn migrate(&self) -> Result<()> {
        self.migrate_in_steps(&mut |_| {})
    }

    fn migrate_in_steps(&self, step_ended: &mut dyn FnMut(&'static str)) -> Result<()> {
        let mut conn = self.lock()?;
        // SQLite ignores this one inside a transaction.
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        let transaction =
            conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Asked before anything is created: a database with no schema yet is
        // one this open creates, which no older build ever wrote to.
        let created_by_this_open =
            !transaction.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master)", [], |row| {
                row.get::<_, bool>(0)
            })?;
        Self::write_schema(&transaction)?;
        if created_by_this_open {
            mark_new_database_purged(&transaction)?;
        }
        transaction.commit()?;
        if created_by_this_open {
            return Ok(());
        }
        // A cleanup never keeps the app from opening its data: what did not
        // finish leaves its marker unwritten, and the next launch tries again.
        if let Err(error) = tidy_session_texts(&mut conn) {
            tracing::warn!(
                "Older session texts were not tidied; the next launch tries again: {error:#}"
            );
        }
        if let Err(error) = scrub_stored_stream_credentials_once(&mut conn) {
            tracing::warn!(
                "Could not scrub stream credentials older builds stored; the next launch retries: {error:#}"
            );
        }
        // One rebuild for both, after both.
        compact::compact_at_open(&conn, &self.path, step_ended);
        Ok(())
    }

    /// The schema's statements. Only [`Self::migrate`] runs them, inside its
    /// transaction: nothing here may need to be outside one (`VACUUM`, a
    /// `PRAGMA` that changes the connection).
    fn write_schema(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS scheduled_stream_events (
                id TEXT PRIMARY KEY, provider TEXT NOT NULL, account_id TEXT NOT NULL,
                provider_event_id TEXT, start_utc TEXT NOT NULL, revision INTEGER NOT NULL,
                lifecycle TEXT NOT NULL, lease TEXT, payload TEXT NOT NULL
            );
            CREATE UNIQUE INDEX IF NOT EXISTS scheduled_stream_remote_identity
                ON scheduled_stream_events(provider,account_id,provider_event_id) WHERE provider_event_id IS NOT NULL;
            CREATE INDEX IF NOT EXISTS scheduled_stream_account_start ON scheduled_stream_events(account_id,start_utc);
            CREATE TABLE IF NOT EXISTS scheduled_stream_operations (
                id TEXT PRIMARY KEY, event_id TEXT NOT NULL REFERENCES scheduled_stream_events(id),
                state TEXT NOT NULL, payload TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                started_at TEXT NOT NULL,
                ended_at TEXT,
                status TEXT NOT NULL,
                mode TEXT NOT NULL,
                output_path TEXT,
                mp4_path TEXT,
                stream_preset TEXT,
                container TEXT,
                duration_ms INTEGER,
                sources_json TEXT NOT NULL,
                layout_json TEXT NOT NULL,
                output_json TEXT NOT NULL,
                diagnostics_json TEXT,
                derived_from_session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
                source_title TEXT,
                processing_kind TEXT
            );

            CREATE TABLE IF NOT EXISTS health_events (
                id TEXT PRIMARY KEY,
                session_id TEXT,
                level TEXT NOT NULL,
                code TEXT NOT NULL,
                message TEXT NOT NULL,
                permission_pane TEXT,
                created_at TEXT NOT NULL,
                FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS session_logs (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                level TEXT NOT NULL,
                code TEXT NOT NULL,
                message TEXT NOT NULL,
                source_id TEXT,
                permission_pane TEXT,
                created_at TEXT NOT NULL,
                FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS ai_artifacts (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                status TEXT NOT NULL,
                content_json TEXT NOT NULL,
                file_path TEXT,
                created_at TEXT NOT NULL,
                FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS live_chat_messages (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                provider_message_id TEXT NOT NULL,
                platform TEXT NOT NULL,
                target_id TEXT,
                author_id TEXT,
                author_name TEXT NOT NULL,
                author_avatar_url TEXT,
                author_badges_json TEXT NOT NULL,
                author_roles_json TEXT NOT NULL,
                published_at TEXT NOT NULL,
                received_at TEXT NOT NULL,
                message_text TEXT NOT NULL,
                fragments_json TEXT NOT NULL,
                event_type TEXT NOT NULL,
                amount_text TEXT,
                is_deleted INTEGER NOT NULL DEFAULT 0,
                raw_provider_type TEXT,
                FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_live_chat_messages_session_received
                ON live_chat_messages(session_id, received_at, id);

            CREATE TABLE IF NOT EXISTS session_chat_totals (
                session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                totals_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS live_chat_contributions (
                message_id TEXT PRIMARY KEY REFERENCES live_chat_messages(id) ON DELETE CASCADE,
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                contribution_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS session_chat_authors (
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                author_key TEXT NOT NULL,
                message_count INTEGER NOT NULL CHECK(message_count >= 0),
                PRIMARY KEY(session_id, author_key)
            );
            CREATE TABLE IF NOT EXISTS session_chat_currencies (
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                currency TEXT NOT NULL,
                message_count INTEGER NOT NULL CHECK(message_count >= 0),
                PRIMARY KEY(session_id, currency)
            );
            CREATE TABLE IF NOT EXISTS session_chat_gifts (
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                gift_group TEXT NOT NULL,
                parent_count INTEGER NOT NULL CHECK(parent_count >= 0),
                child_supporters INTEGER NOT NULL CHECK(child_supporters >= 0),
                PRIMARY KEY(session_id, gift_group)
            );

            CREATE TABLE IF NOT EXISTS live_chat_send_operations (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                message_text TEXT NOT NULL,
                phase_json TEXT NOT NULL,
                destinations_json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_live_chat_send_operations_session_created
                ON live_chat_send_operations(session_id, created_at, id);

            CREATE TABLE IF NOT EXISTS app_settings (
                key TEXT PRIMARY KEY,
                value_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS stream_screens (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                image_path TEXT NOT NULL,
                thumbnail_path TEXT,
                sort_order INTEGER NOT NULL,
                status TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS banners (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                image_file TEXT NOT NULL,
                thumbnail_file TEXT NOT NULL,
                width INTEGER NOT NULL,
                height INTEGER NOT NULL,
                has_alpha INTEGER NOT NULL,
                sort_order INTEGER NOT NULL,
                shown INTEGER NOT NULL,
                horizontal_json TEXT NOT NULL,
                vertical_json TEXT NOT NULL,
                show_on_stream INTEGER NOT NULL,
                show_in_recording INTEGER NOT NULL,
                opacity REAL NOT NULL,
                hide_after_sec INTEGER,
                repeat_every_min INTEGER,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sounds (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                file TEXT NOT NULL,
                duration_ms INTEGER NOT NULL,
                loudness_lufs REAL NOT NULL,
                level_db REAL NOT NULL,
                volume_db INTEGER NOT NULL,
                mode TEXT NOT NULL,
                hotkey TEXT,
                starter TEXT,
                sort_order INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE UNIQUE INDEX IF NOT EXISTS sounds_hotkey
                ON sounds(hotkey) WHERE hotkey IS NOT NULL;
            CREATE UNIQUE INDEX IF NOT EXISTS sounds_starter
                ON sounds(starter) WHERE starter IS NOT NULL;
            CREATE TABLE IF NOT EXISTS sound_settings (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                volume_db INTEGER NOT NULL,
                monitor INTEGER NOT NULL,
                starters_seeded INTEGER NOT NULL
            );
            INSERT OR IGNORE INTO sound_settings (id, volume_db, monitor, starters_seeded)
                VALUES (1, 0, 1, 0);

            CREATE TABLE IF NOT EXISTS chat_commands (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL UNIQUE,
                description TEXT NOT NULL,
                reply TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS platform_accounts (
                id TEXT PRIMARY KEY,
                platform TEXT NOT NULL UNIQUE,
                account_id TEXT NOT NULL,
                account_label TEXT NOT NULL,
                account_handle TEXT,
                avatar_url TEXT,
                scopes_json TEXT NOT NULL,
                token_secret_ref TEXT,
                refresh_token_secret_ref TEXT,
                stream_key_secret_ref TEXT,
                expires_at TEXT,
                connected_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                status TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS platform_account_write_generations (
                platform TEXT PRIMARY KEY,
                generation INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS repair_jobs (
                id TEXT PRIMARY KEY,
                file_path TEXT NOT NULL,
                status TEXT NOT NULL,
                intended_fps REAL,
                expect_audio INTEGER NOT NULL,
                outcome_json TEXT,
                reason TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS session_file_operations (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                session_id TEXT NOT NULL UNIQUE,
                staging_path TEXT NOT NULL,
                final_path TEXT NOT NULL UNIQUE,
                created_at TEXT NOT NULL,
                staging_cleanup_path TEXT,
                staging_object_identity_json TEXT,
                published_identity_json TEXT
            );

            CREATE TABLE IF NOT EXISTS noise_cleanup_jobs (
                id TEXT PRIMARY KEY,
                source_session_id TEXT NOT NULL,
                source_identity_json TEXT NOT NULL,
                source_object_identity_json TEXT NOT NULL,
                source_full_sha256 TEXT NOT NULL,
                status TEXT NOT NULL,
                progress_percent INTEGER NOT NULL DEFAULT 0,
                preset TEXT NOT NULL,
                output_session_id TEXT,
                output_path TEXT,
                error_code TEXT,
                error_message TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                FOREIGN KEY(source_session_id) REFERENCES sessions(id) ON DELETE CASCADE,
                FOREIGN KEY(output_session_id) REFERENCES sessions(id) ON DELETE SET NULL
            );

            CREATE UNIQUE INDEX IF NOT EXISTS idx_noise_cleanup_one_active_per_source
                ON noise_cleanup_jobs(source_session_id)
                WHERE status IN ('queued', 'processing', 'validating');
            CREATE TRIGGER IF NOT EXISTS trg_noise_cleanup_derivative_deleted
            BEFORE DELETE ON sessions
            FOR EACH ROW
            BEGIN
                UPDATE noise_cleanup_jobs
                SET status = 'failed', progress_percent = 0, output_session_id = NULL,
                    output_path = NULL, error_code = 'file-missing',
                    error_message = 'The cleaned recording was deleted.',
                    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                WHERE output_session_id = OLD.id AND status = 'completed';
            END;

            CREATE TABLE IF NOT EXISTS session_delete_operations (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL UNIQUE,
                paths_json TEXT NOT NULL,
                last_error TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS caption_private_artifacts (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                path TEXT NOT NULL,
                owner_token TEXT NOT NULL,
                published_path TEXT,
                object_identity_json TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS clip_marks (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                at_seconds REAL NOT NULL,
                source TEXT NOT NULL,
                phrase TEXT,
                created_at TEXT NOT NULL,
                FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_clip_marks_session_at
                ON clip_marks(session_id, at_seconds);

            CREATE TABLE IF NOT EXISTS cohost_reports (
                session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                version INTEGER NOT NULL,
                report_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            -- Plan 237: one row per live session whose stream report email
            -- is due, sent or given up. Holds no numbers: the report is built
            -- from the session's own rows when it is sent. Deleting the
            -- session deletes its pending report.
            CREATE TABLE IF NOT EXISTS stream_report_emails (
                session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                report_id TEXT NOT NULL,
                platforms_json TEXT NOT NULL,
                account_email TEXT NOT NULL,
                status TEXT NOT NULL,
                due_at TEXT NOT NULL,
                ended_at TEXT NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_stream_report_emails_status_due
                ON stream_report_emails(status, due_at);
            -- Plan 249 S25: one report per cloud live interval, keyed by
            -- show and interval (a show can go live again; a solo resume is
            -- a new local session in the same interval). Holds no numbers.
            CREATE TABLE IF NOT EXISTS cloud_interval_report_emails (
                show_id TEXT NOT NULL,
                interval_id TEXT NOT NULL,
                report_id TEXT NOT NULL,
                platforms_json TEXT NOT NULL,
                account_email TEXT NOT NULL,
                status TEXT NOT NULL,
                due_at TEXT NOT NULL,
                started_at TEXT NOT NULL,
                ended_at TEXT NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (show_id, interval_id)
            );
            CREATE INDEX IF NOT EXISTS idx_cloud_interval_report_emails_status_due
                ON cloud_interval_report_emails(status, due_at);
            -- The local sessions that fed a solo cloud interval, whose rows
            -- its report reads.
            CREATE TABLE IF NOT EXISTS cloud_interval_sessions (
                interval_id TEXT NOT NULL,
                show_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                PRIMARY KEY (interval_id, session_id)
            );
            ",
        )?;
        // Named timeline markers share ownership and deletion with clip marks.
        for (column, definition) in [
            ("mark_kind", "mark_kind TEXT NOT NULL DEFAULT 'clip'"),
            ("label", "label TEXT"),
            ("create_payload_hash", "create_payload_hash TEXT"),
            ("revision", "revision INTEGER NOT NULL DEFAULT 0"),
            ("deleted_at", "deleted_at TEXT"),
            // Plan 199 D8: a clip mark's press length (30 or 60). NULL is
            // every mark made before it, which reads as 30 s.
            ("lookback_seconds", "lookback_seconds INTEGER"),
        ] {
            ensure_column(conn, "clip_marks", column, definition)?;
        }
        ensure_column(conn, "sessions", "container", "container TEXT")?;
        // Plan 268: a video takeover's video (JSON), NULL for a picture.
        ensure_column(conn, "stream_screens", "video_json", "video_json TEXT")?;
        // Noise-cleanup derivatives used to store their literal mp4-family
        // extension as the container, which the session protocol enum rejects —
        // one such row broke sessions.list (and with it recording) for every
        // client (2026-08-17). mp4-family files follow the import convention:
        // the file lives in mp4_path, container stays empty.
        conn.execute(
            "UPDATE sessions
             SET mp4_path = COALESCE(mp4_path, output_path),
                 output_path = NULL,
                 container = NULL
             WHERE container IN ('mp4', 'mov', 'm4v')",
            [],
        )?;
        ensure_column(conn, "sessions", "duration_ms", "duration_ms INTEGER")?;
        ensure_column(
            conn,
            "sessions",
            "file_size_bytes",
            "file_size_bytes INTEGER",
        )?;
        ensure_column(
            conn,
            "sessions",
            "diagnostics_json",
            "diagnostics_json TEXT",
        )?;
        ensure_column(
            conn,
            "session_file_operations",
            "published_identity_json",
            "published_identity_json TEXT",
        )?;
        ensure_column(
            conn,
            "session_file_operations",
            "staging_cleanup_path",
            "staging_cleanup_path TEXT",
        )?;
        ensure_column(
            conn,
            "session_file_operations",
            "staging_object_identity_json",
            "staging_object_identity_json TEXT",
        )?;
        ensure_column(
            conn,
            "sessions",
            "library_hidden",
            "library_hidden INTEGER NOT NULL DEFAULT 0",
        )?;
        ensure_column(
            conn,
            "sessions",
            "derived_from_session_id",
            "derived_from_session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL",
        )?;
        conn.execute_batch(include_str!("storage/cloud_recordings.sql"))?;
        conn.execute_batch(include_str!("storage/cloud_speech.sql"))?;
        conn.execute_batch(include_str!("storage/cloud_archives.sql"))?;
        conn.execute_batch(include_str!("storage/cloud_source_iso.sql"))?;
        conn.execute_batch(include_str!("storage/cloud_clips.sql"))?;
        conn.execute_batch(include_str!("storage/cloud_latency.sql"))?;
        ensure_column(conn, "sessions", "source_title", "source_title TEXT")?;
        ensure_column(conn, "sessions", "processing_kind", "processing_kind TEXT")?;
        // Stream Manager (plan 055): structured event facts, reply context and
        // the first-message flag travel with each persisted chat row.
        ensure_column(
            conn,
            "live_chat_messages",
            "details_json",
            "details_json TEXT",
        )?;
        ensure_column(conn, "live_chat_messages", "reply_json", "reply_json TEXT")?;
        ensure_column(
            conn,
            "live_chat_messages",
            "first_message",
            "first_message INTEGER NOT NULL DEFAULT 0",
        )?;
        // Plan 086: the author's organization badge (X affiliation).
        ensure_column(
            conn,
            "live_chat_messages",
            "author_affiliation_json",
            "author_affiliation_json TEXT",
        )?;
        // Plan 167: the author's verified check (X `verified_type`).
        ensure_column(
            conn,
            "live_chat_messages",
            "author_verified",
            "author_verified TEXT",
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_live_chat_messages_platform_author
                 ON live_chat_messages(platform, author_id)",
            [],
        )?;
        // Plan 225: a returning person's arrival facts, so History shows
        // the chip; and the community store's own tables.
        ensure_column(
            conn,
            "live_chat_messages",
            "arrival_json",
            "arrival_json TEXT",
        )?;
        crate::community_store::create_community_schema(conn)?;
        // Background MP4 finalization (instant-record P2). Never write into
        // `container` (the 0.9.55 "mp4" row bricked sessions.list).
        ensure_column(
            conn,
            "sessions",
            "finalization_state",
            "finalization_state TEXT",
        )?;
        ensure_column(
            conn,
            "sessions",
            "finalization_error",
            "finalization_error TEXT",
        )?;
        // Plan 157: separate source recordings. Every file of one take shares
        // `take_id` (the Combined session's id); `recording_role` names the
        // file (`combined`, `screen`, `camera`). Both NULL on ordinary rows.
        ensure_column(conn, "sessions", "take_id", "take_id TEXT")?;
        // An interrupted take's automatic recovery: `pending` | `recovered` |
        // `failed` | `none`. NULL on every row Videorc did not stop mid-take.
        ensure_column(
            conn,
            "sessions",
            "interruption_recovery",
            "interruption_recovery TEXT",
        )?;
        ensure_column(conn, "sessions", "recording_role", "recording_role TEXT")?;
        // Plan 279 M7: the camera's name, on the Camera files of a take with
        // more than one. Every one of them has the role `camera`.
        ensure_column(conn, "sessions", "source_label", "source_label TEXT")?;
        // W424: NULL on a take that kept its sound, and on older ones.
        ensure_column(
            conn,
            "sessions",
            "sound_missing_ms",
            "sound_missing_ms INTEGER",
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_sessions_take_id ON sessions(take_id)",
            [],
        )?;
        ensure_column(
            conn,
            "noise_cleanup_jobs",
            "source_object_identity_json",
            "source_object_identity_json TEXT",
        )?;
        ensure_column(
            conn,
            "noise_cleanup_jobs",
            "source_full_sha256",
            "source_full_sha256 TEXT",
        )?;
        conn.execute(
            "UPDATE noise_cleanup_jobs
             SET status = 'failed', progress_percent = 0,
                 source_object_identity_json = COALESCE(
                    source_object_identity_json, '{\"volumeId\":0,\"fileId\":0}'
                 ),
                 source_full_sha256 = COALESCE(source_full_sha256, 'legacy-unverified'),
                 output_session_id = NULL, output_path = NULL,
                 error_code = 'source-changed',
                 error_message = 'Noise Cleanup must be retried after the safety upgrade.',
                 updated_at = ?1
             WHERE source_object_identity_json IS NULL OR source_full_sha256 IS NULL",
            params![Utc::now().to_rfc3339()],
        )?;
        conn.execute_batch(
            "DROP INDEX IF EXISTS idx_noise_cleanup_completed_identity_preset;
             CREATE INDEX idx_noise_cleanup_completed_identity_preset
                ON noise_cleanup_jobs(source_session_id, source_identity_json,
                                      source_object_identity_json, source_full_sha256, preset)
                WHERE status = 'completed';
             CREATE INDEX IF NOT EXISTS idx_sessions_library_started
                ON sessions(library_hidden, started_at DESC, id DESC);
             CREATE INDEX IF NOT EXISTS idx_health_events_session_created
                ON health_events(session_id, created_at DESC, id DESC);
             CREATE INDEX IF NOT EXISTS idx_session_logs_session_created
                ON session_logs(session_id, created_at DESC, id DESC);
             CREATE INDEX IF NOT EXISTS idx_ai_artifacts_session_created
                ON ai_artifacts(session_id, created_at DESC, id DESC);",
        )?;
        // Chat moderation (plan 140 S4): every removal is an audited row,
        // persisted before any provider call. A new table only; older backends
        // ignore it. Enum columns hold the serde JSON string (`"removed"`),
        // like `live_chat_send_operations.phase_json`.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS live_chat_moderation_operations (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                message_id TEXT NOT NULL,
                platform TEXT NOT NULL,
                target_id TEXT,
                provider_message_id TEXT NOT NULL,
                author_name TEXT NOT NULL,
                excerpt TEXT NOT NULL,
                source_json TEXT NOT NULL,
                reason TEXT,
                phase_json TEXT NOT NULL,
                confirm_mode_json TEXT NOT NULL,
                requires_explicit_confirm INTEGER NOT NULL DEFAULT 0,
                confirm_by TEXT,
                execute_at TEXT,
                outcome TEXT,
                outcome_code_json TEXT,
                attempts INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_live_chat_moderation_operations_session_created
                ON live_chat_moderation_operations(session_id, created_at DESC, id DESC);
            CREATE INDEX IF NOT EXISTS idx_live_chat_moderation_operations_phase
                ON live_chat_moderation_operations(phase_json);",
        )?;
        // Clean cut jobs (plan 119 S12a). A new table only: older backends
        // ignore it, and `sessions.processing_kind` never gains a value.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS clean_cut_jobs (
                id TEXT PRIMARY KEY,
                source_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                mode TEXT NOT NULL,
                state TEXT NOT NULL,
                step TEXT,
                progress REAL,
                source_identity_json TEXT,
                transcript_path TEXT,
                analysis_json TEXT,
                edl_json TEXT,
                edl_revision INTEGER NOT NULL DEFAULT 0,
                output_session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
                error_code TEXT,
                error_message TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
             );
             CREATE UNIQUE INDEX IF NOT EXISTS idx_clean_cut_one_active_per_source_mode
                ON clean_cut_jobs(source_session_id, mode)
                WHERE state IN ('queued', 'transcribing', 'analyzing', 'rendering', 'validating');
             CREATE INDEX IF NOT EXISTS idx_clean_cut_source_mode_created
                ON clean_cut_jobs(source_session_id, mode, created_at DESC, id DESC);",
        )?;
        // Library page (plan 191): its quality and Clean cut joins search these
        // by the page's own paths and session ids instead of reading every job.
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_repair_jobs_file_path
                ON repair_jobs(file_path, status);
             CREATE INDEX IF NOT EXISTS idx_clean_cut_jobs_output_session
                ON clean_cut_jobs(output_session_id, updated_at DESC, id DESC);",
        )?;
        // Plan 119 S13: the render's staging and final paths. A column on
        // Clean cut's own table, never a new `session_file_operations` kind:
        // older readers name their columns and never see it.
        ensure_column(conn, "clean_cut_jobs", "render_json", "render_json TEXT")?;
        ensure_column(
            conn,
            "health_events",
            "permission_pane",
            "permission_pane TEXT",
        )?;
        ensure_column(
            conn,
            "repair_jobs",
            "pipeline_reported_audio_loss",
            "pipeline_reported_audio_loss INTEGER NOT NULL DEFAULT 0",
        )?;
        // Win11 grind B7: the session's freeze evidence, so the manual
        // Check quality and a resumed job answer as the post-recording gate
        // did. Older readers name their columns and never see these.
        ensure_column(
            conn,
            "repair_jobs",
            "pipeline_reported_freezes",
            "pipeline_reported_freezes INTEGER NOT NULL DEFAULT 0",
        )?;
        ensure_column(
            conn,
            "repair_jobs",
            "still_source_json",
            "still_source_json TEXT",
        )?;
        // W50: when a camera or a screen joined a voice take, so its Library
        // picture comes from after the join. Older readers name their columns
        // and never see it.
        ensure_column(
            conn,
            "sessions",
            "sources_joined_at_ms",
            "sources_joined_at_ms INTEGER",
        )?;
        // Plan 232: what a banner's picture is. Every row an older build
        // wrote is an image; an older build reading a newer database names
        // its columns and never sees this one (it would draw nothing for an
        // HTML overlay, whose stored image may not exist yet).
        ensure_column(
            conn,
            "banners",
            "kind",
            "kind TEXT NOT NULL DEFAULT 'image'",
        )?;
        // Plan 209 S2: every agent action, who made it and how it ended.
        // Capped at AGENT_ACTIVITY_MAX_ROWS rows or AGENT_ACTIVITY_MAX_DAYS
        // days by `prune_agent_activity`. A new table only; older backends
        // ignore it.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS agent_activity (
                id TEXT PRIMARY KEY,
                at TEXT NOT NULL,
                agent_id TEXT NOT NULL,
                agent_name TEXT NOT NULL,
                tool TEXT NOT NULL,
                summary TEXT NOT NULL,
                outcome TEXT NOT NULL,
                message TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_agent_activity_at ON agent_activity(at DESC, id DESC);
            CREATE INDEX IF NOT EXISTS idx_agent_activity_agent_at
                ON agent_activity(agent_id, at DESC, id DESC);
            CREATE TABLE IF NOT EXISTS persistent_output_directories (
                id TEXT PRIMARY KEY,
                canonical_path TEXT NOT NULL,
                display_name TEXT NOT NULL,
                identity_json TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );",
        )?;
        Ok(())
    }

    // --- Agent activity (plan 209) -------------------------------------------

    /// Insert one activity row, then keep the table inside its caps.
    pub(crate) fn insert_agent_activity(&self, entry: &AgentActivityEntry) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO agent_activity (id, at, agent_id, agent_name, tool, summary, outcome, message)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                entry.id,
                entry.at,
                entry.agent_id,
                entry.agent_name,
                entry.tool,
                entry.summary,
                entry.outcome.as_str(),
                entry.message,
            ],
        )?;
        prune_agent_activity_locked(&conn, Utc::now())
    }

    /// A Studio call that ended unanswered, then answered late (plan 209
    /// review fix 1): its row takes the answer's outcome and sentence.
    pub(crate) fn update_agent_activity_outcome(
        &self,
        id: &str,
        outcome: AgentActivityOutcome,
        message: Option<&str>,
    ) -> Result<bool> {
        let conn = self.lock()?;
        let changed = conn.execute(
            "UPDATE agent_activity SET outcome = ?2, message = ?3 WHERE id = ?1",
            params![id, outcome.as_str(), message],
        )?;
        Ok(changed > 0)
    }

    /// The newest rows first, optionally one agent's, at most `limit`.
    pub(crate) fn list_agent_activity(
        &self,
        limit: usize,
        agent_id: Option<&str>,
    ) -> Result<Vec<AgentActivityEntry>> {
        let conn = self.lock()?;
        let limit = i64::try_from(limit.clamp(1, AGENT_ACTIVITY_MAX_ROWS)).unwrap_or(100);
        let mut rows = Vec::new();
        let map = |row: &rusqlite::Row<'_>| -> rusqlite::Result<AgentActivityEntry> {
            let outcome: String = row.get(6)?;
            Ok(AgentActivityEntry {
                id: row.get(0)?,
                at: row.get(1)?,
                agent_id: row.get(2)?,
                agent_name: row.get(3)?,
                tool: row.get(4)?,
                summary: row.get(5)?,
                outcome: AgentActivityOutcome::parse(&outcome),
                message: row.get(7)?,
            })
        };
        match agent_id {
            Some(agent_id) => {
                let mut stmt = conn.prepare(
                    "SELECT id, at, agent_id, agent_name, tool, summary, outcome, message
                     FROM agent_activity WHERE agent_id = ?1
                     ORDER BY at DESC, id DESC LIMIT ?2",
                )?;
                for row in stmt.query_map(params![agent_id, limit], map)? {
                    rows.push(row?);
                }
            }
            None => {
                let mut stmt = conn.prepare(
                    "SELECT id, at, agent_id, agent_name, tool, summary, outcome, message
                     FROM agent_activity ORDER BY at DESC, id DESC LIMIT ?1",
                )?;
                for row in stmt.query_map(params![limit], map)? {
                    rows.push(row?);
                }
            }
        }
        Ok(rows)
    }

    #[cfg(test)]
    pub(crate) fn prune_agent_activity_for_test(&self, now: chrono::DateTime<Utc>) -> Result<()> {
        let conn = self.lock()?;
        prune_agent_activity_locked(&conn, now)
    }

    #[cfg(test)]
    pub(crate) fn agent_activity_count(&self) -> Result<i64> {
        let conn = self.lock()?;
        Ok(conn.query_row("SELECT COUNT(*) FROM agent_activity", [], |row| row.get(0))?)
    }

    /// Inserts or replaces a persisted repair job so it survives an app restart.
    pub fn upsert_repair_job(&self, job: &RepairJob) -> Result<()> {
        let conn = self.lock()?;
        let outcome_json = match &job.outcome {
            Some(value) => Some(serde_json::to_string(value)?),
            None => None,
        };
        let still_source_json = match &job.still_source {
            Some(evidence) => Some(serde_json::to_string(evidence)?),
            None => None,
        };
        conn.execute(
            "INSERT OR REPLACE INTO repair_jobs
                (id, file_path, status, intended_fps, expect_audio, outcome_json, reason, created_at, updated_at, pipeline_reported_audio_loss, pipeline_reported_freezes, still_source_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                job.id,
                job.file_path,
                job.status.as_str(),
                job.intended_fps,
                job.expect_audio as i64,
                outcome_json,
                job.reason,
                job.created_at,
                job.updated_at,
                job.pipeline_reported_audio_loss as i64,
                job.pipeline_reported_freezes as i64,
                still_source_json,
            ],
        )?;
        Ok(())
    }

    /// Repair jobs that were not finished (pending or running) — the set to resume on the
    /// next launch. Listing all jobs and deleting them are added with the history UI.
    pub fn incomplete_repair_jobs(&self) -> Result<Vec<RepairJob>> {
        let conn = self.lock()?;
        query_repair_jobs(&conn, "WHERE status IN ('pending', 'running')")
    }

    /// Win11 grind B7: the freeze evidence the recording at this path stored
    /// with its quality job, so the manual Check quality reads what the
    /// post-recording gate read. Only the post-recording gate and its resume
    /// write jobs, one per recording, so the newest job for the path is that
    /// recording's own: a path reused by a later recording reads the later
    /// recording's job, never an earlier one's evidence. `None` for a file
    /// no session recorded (an import), or a job that stored none (recorded
    /// before the evidence, off Windows, or resumed after a restart).
    pub fn session_freeze_evidence_for_path(
        &self,
        file_path: &str,
    ) -> Result<Option<(bool, Option<crate::repair::StillSourceEvidence>)>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT pipeline_reported_freezes, still_source_json
             FROM repair_jobs
             WHERE file_path = ?1
             ORDER BY created_at DESC, updated_at DESC
             LIMIT 1",
        )?;
        let mut rows = stmt.query(params![file_path])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let pipeline_reported_freezes = row.get::<_, i64>(0)? != 0;
        let still_source = row
            .get::<_, Option<String>>(1)?
            .as_deref()
            .and_then(|value| serde_json::from_str(value).ok());
        if !pipeline_reported_freezes && still_source.is_none() {
            return Ok(None);
        }
        Ok(Some((pipeline_reported_freezes, still_source)))
    }

    fn ai_artifacts_for_session_locked(
        &self,
        conn: &Connection,
        session_id: &str,
    ) -> Result<Vec<AiArtifact>> {
        let mut stmt = conn.prepare(
            "SELECT id, session_id, kind, status, content_json, file_path, created_at
             FROM ai_artifacts
             WHERE session_id = ?1
             ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![session_id], ai_artifact_from_row)?;

        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    fn live_chat_message_count_for_session_locked(
        &self,
        conn: &Connection,
        session_id: &str,
    ) -> Result<u64> {
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM live_chat_messages WHERE session_id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as u64)
    }

    fn live_chat_messages_for_session_locked(
        &self,
        conn: &Connection,
        session_id: &str,
    ) -> Result<Vec<LiveChatMessage>> {
        let mut stmt = conn.prepare(
            "SELECT id, session_id, provider_message_id, platform, target_id, author_id,
                    author_name, author_avatar_url, author_badges_json, author_roles_json,
                    published_at, received_at, message_text, fragments_json, event_type,
                    amount_text, is_deleted, raw_provider_type, details_json, reply_json, first_message,
                    author_affiliation_json, author_verified, arrival_json
             FROM live_chat_messages
             WHERE session_id = ?1
             ORDER BY received_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![session_id], live_chat_message_from_row)?;

        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    fn latest_quality_status_for_session_locked(
        &self,
        conn: &Connection,
        output_path: Option<&str>,
        mp4_path: Option<&str>,
    ) -> Result<Option<GateStatus>> {
        let mut latest: Option<(String, GateStatus)> = None;
        let mut seen_paths = HashSet::new();

        for path in [mp4_path, output_path].into_iter().flatten() {
            if !seen_paths.insert(path) {
                continue;
            }
            let Some((updated_at, status)) = latest_quality_status_for_path_locked(conn, path)?
            else {
                continue;
            };
            let replace = latest
                .as_ref()
                .map(|(current_updated_at, _)| updated_at.as_str() > current_updated_at.as_str())
                .unwrap_or(true);
            if replace {
                latest = Some((updated_at, status));
            }
        }

        Ok(latest.map(|(_, status)| status))
    }

    fn health_events_for_session_locked(
        &self,
        conn: &Connection,
        session_id: &str,
    ) -> Result<Vec<HealthEvent>> {
        let mut stmt = conn.prepare(
            "SELECT id, session_id, level, code, message, permission_pane, created_at
             FROM health_events
             WHERE session_id = ?1
             ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![session_id], health_event_from_row)?;

        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    fn session_logs_for_session_locked(
        &self,
        conn: &Connection,
        session_id: &str,
    ) -> Result<Vec<SessionLogEntry>> {
        let mut stmt = conn.prepare(
            "SELECT id, session_id, level, code, message, source_id, permission_pane, created_at
             FROM session_logs
             WHERE session_id = ?1
             ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![session_id], session_log_entry_from_row)?;

        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Whether nothing holds the connection right now. Never waits.
    pub(crate) fn is_free(&self) -> bool {
        !matches!(
            self.conn.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        )
    }

    pub(crate) fn lock(&self) -> Result<ConnectionGuard<'_>> {
        // Busy from here on: whoever waits for the connection waits for the
        // disk under its holder.
        let busy = self.busy.enter();
        // A panic on another thread while it held the connection must not
        // turn every later database call into a permanent error for the rest
        // of the process (chat persistence terminal, session rows unwritable).
        // rusqlite rolls an open transaction back when its guard drops, so the
        // connection behind a poisoned lock is still consistent.
        // Clearing the flag makes one panic one warning, not one per query.
        let conn = self.conn.lock().unwrap_or_else(|poisoned| {
            tracing::warn!(
                "[storage] SQLite connection lock was poisoned by a panic; recovering the connection"
            );
            self.conn.clear_poison();
            poisoned.into_inner()
        });
        Ok(ConnectionGuard { conn, _busy: busy })
    }

    /// How long, in total, the connection was held or waited for.
    pub(crate) fn busy_for(&self) -> Duration {
        self.busy.busy_for()
    }

    /// How many hold or wait for the connection right now.
    #[cfg(test)]
    pub(crate) fn users_for_tests(&self) -> usize {
        self.busy.users()
    }
}

fn stream_screen_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StreamScreen> {
    let status_json: String = row.get(5)?;
    Ok(StreamScreen {
        id: row.get(0)?,
        name: row.get(1)?,
        image_path: row.get(2)?,
        thumbnail_path: row.get(3)?,
        sort_order: row.get(4)?,
        status: serde_json::from_str(&status_json).unwrap_or(StreamScreenStatus::Missing),
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
        // Plan 268: an unreadable video record reads as a picture takeover
        // showing the video's first frame, never as an error.
        video: row
            .get::<_, Option<String>>(8)?
            .and_then(|json| serde_json::from_str(&json).ok()),
    })
}

/// The `banners` columns in `banner_from_row` order.
const BANNER_COLUMNS: &str = "id, name, image_file, thumbnail_file, width, height, has_alpha, \
     sort_order, shown, horizontal_json, vertical_json, show_on_stream, show_in_recording, \
     opacity, hide_after_sec, repeat_every_min, created_at, updated_at, kind";

/// The `sounds` columns in `sound_from_row` order (plan 189).
const SOUND_COLUMNS: &str = "id, name, file, duration_ms, loudness_lufs, level_db, volume_db, \
     mode, hotkey, starter, sort_order, created_at, updated_at";

/// The `chat_commands` columns in `chat_command_from_row` order (plan 226).
const CHAT_COMMAND_COLUMNS: &str = "id, name, description, reply, enabled, created_at, updated_at";

fn chat_command_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatCommand> {
    Ok(ChatCommand {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        reply: row.get(3)?,
        enabled: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

/// The wire string of a mode (`oneShot`), the form the `mode` column holds.
fn sound_mode_to_db(mode: SoundMode) -> String {
    serde_json::to_value(mode)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "oneShot".to_string())
}

fn sound_mode_from_db(value: &str) -> SoundMode {
    serde_json::from_value(serde_json::Value::String(value.to_string())).unwrap_or_default()
}

fn list_sounds_locked(conn: &Connection) -> Result<Vec<Sound>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SOUND_COLUMNS} FROM sounds ORDER BY sort_order ASC, created_at ASC"
    ))?;
    let rows = stmt.query_map([], sound_from_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn sound_by_id_locked(conn: &Connection, id: &str) -> Result<Sound> {
    conn.query_row(
        &format!("SELECT {SOUND_COLUMNS} FROM sounds WHERE id = ?1"),
        params![id],
        sound_from_row,
    )
    .optional()?
    .context("Sound not found.")
}

fn sound_by_starter_locked(conn: &Connection, slug: &str) -> Result<Option<Sound>> {
    conn.query_row(
        &format!("SELECT {SOUND_COLUMNS} FROM sounds WHERE starter = ?1"),
        params![slug],
        sound_from_row,
    )
    .optional()
    .map_err(Into::into)
}

fn total_sound_duration_ms_locked(conn: &Connection) -> Result<u64> {
    let total: i64 = conn.query_row(
        "SELECT COALESCE(SUM(duration_ms), 0) FROM sounds",
        [],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(total).unwrap_or(0))
}

fn sound_settings_locked(conn: &Connection) -> Result<SoundSettings> {
    conn.query_row(
        "SELECT volume_db, monitor, starters_seeded FROM sound_settings WHERE id = 1",
        [],
        |row| {
            Ok(SoundSettings {
                volume_db: row.get(0)?,
                monitor: row.get(1)?,
                starters_seeded: row.get(2)?,
            })
        },
    )
    .optional()?
    .context("Sound settings row is missing.")
}

fn sound_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Sound> {
    let mode: String = row.get(7)?;
    Ok(Sound {
        id: row.get(0)?,
        name: row.get(1)?,
        file: row.get(2)?,
        duration_ms: row.get(3)?,
        loudness_lufs: row.get(4)?,
        level_db: row.get(5)?,
        volume_db: row.get(6)?,
        mode: sound_mode_from_db(&mode),
        hotkey: row.get(8)?,
        starter: row.get(9)?,
        sort_order: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn banner_by_id_locked(conn: &Connection, id: &str) -> Result<Banner> {
    conn.query_row(
        &format!("SELECT {BANNER_COLUMNS} FROM banners WHERE id = ?1"),
        params![id],
        banner_from_row,
    )
    .optional()?
    .context("Banner not found.")
}

fn banner_rect_from_json(json: &str, index: usize) -> rusqlite::Result<OverlayRect> {
    serde_json::from_str(json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn banner_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Banner> {
    let horizontal_json: String = row.get(9)?;
    let vertical_json: String = row.get(10)?;
    Ok(Banner {
        id: row.get(0)?,
        name: row.get(1)?,
        image_file: row.get(2)?,
        thumbnail_file: row.get(3)?,
        width: row.get(4)?,
        height: row.get(5)?,
        has_alpha: row.get(6)?,
        sort_order: row.get(7)?,
        shown: row.get(8)?,
        horizontal: banner_rect_from_json(&horizontal_json, 9)?,
        vertical: banner_rect_from_json(&vertical_json, 10)?,
        show_on_stream: row.get(11)?,
        show_in_recording: row.get(12)?,
        opacity: row.get(13)?,
        hide_after_sec: row.get(14)?,
        repeat_every_min: row.get(15)?,
        created_at: row.get(16)?,
        updated_at: row.get(17)?,
        kind: crate::protocol::BannerKind::from_column(&row.get::<_, String>(18)?),
    })
}

fn health_event_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<HealthEvent> {
    let level_json: String = row.get(2)?;
    let permission_json: Option<String> = row.get(5)?;
    Ok(HealthEvent {
        id: row.get(0)?,
        session_id: row.get(1)?,
        level: serde_json::from_str(&level_json).unwrap_or(HealthLevel::Warn),
        code: row.get(3)?,
        message: row.get(4)?,
        permission_pane: permission_json
            .as_deref()
            .and_then(|value| serde_json::from_str(value).ok()),
        created_at: row.get(6)?,
    })
}

fn session_log_entry_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionLogEntry> {
    let level_json: String = row.get(2)?;
    let permission_json: Option<String> = row.get(6)?;
    Ok(SessionLogEntry {
        id: row.get(0)?,
        session_id: row.get(1)?,
        level: serde_json::from_str(&level_json).unwrap_or(HealthLevel::Warn),
        code: row.get(3)?,
        message: row.get(4)?,
        source_id: row.get(5)?,
        permission_pane: permission_json
            .as_deref()
            .and_then(|value| serde_json::from_str(value).ok()),
        created_at: row.get(7)?,
    })
}

fn ai_artifact_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AiArtifact> {
    let kind_json: String = row.get(2)?;
    let status_json: String = row.get(3)?;
    let content_json: String = row.get(4)?;
    Ok(AiArtifact {
        id: row.get(0)?,
        session_id: row.get(1)?,
        kind: serde_json::from_str(&kind_json).unwrap_or(AiArtifactKind::Transcript),
        status: serde_json::from_str(&status_json).unwrap_or(AiArtifactStatus::Failed),
        content: serde_json::from_str(&content_json).unwrap_or_else(|_| serde_json::json!({})),
        file_path: row.get(5)?,
        created_at: row.get(6)?,
    })
}

fn missing_stream_screen(mut screen: StreamScreen) -> StreamScreen {
    screen.status = StreamScreenStatus::Missing;
    screen.image_path.clear();
    screen.thumbnail_path = None;
    screen
}

fn validate_managed_screen_root(root: &Path) -> Result<PathBuf> {
    let metadata = std::fs::symlink_metadata(root)
        .with_context(|| "Managed Screens directory is unavailable.")?;
    if !metadata.is_dir() || metadata_is_symlink_or_reparse(&metadata) {
        bail!("Managed Screens directory is not a direct regular directory.");
    }
    std::fs::canonicalize(root).context("Managed Screens directory could not be resolved.")
}

fn resolve_managed_screen_image_path(root: &Path, screen_id: &str, path: &Path) -> Result<PathBuf> {
    resolve_managed_screen_asset(root, screen_id, path, "png")
}

/// Plan 268: a managed takeover file, `Screens/<id>.<extension>`, reached
/// without a symlink: the still (`png`), the video (its own extension) or
/// its sound (`wav`).
pub(crate) fn resolve_managed_screen_asset(
    root: &Path,
    screen_id: &str,
    path: &Path,
    extension: &str,
) -> Result<PathBuf> {
    Uuid::parse_str(screen_id).context("Screen id is invalid.")?;
    let root = validate_managed_screen_root(root)?;
    let expected_name = format!("{screen_id}.{extension}");
    if path.file_name() != Some(OsStr::new(&expected_name)) {
        bail!("Screen image does not match its managed object id.");
    }
    let parent = path
        .parent()
        .context("Screen image has no managed parent directory.")?;
    let canonical_parent = std::fs::canonicalize(parent)
        .context("Screen image parent directory could not be resolved.")?;
    if canonical_parent != root {
        bail!("Screen image is outside the managed Screens directory.");
    }
    let metadata = std::fs::symlink_metadata(path)
        .context("Screen image is missing or could not be inspected.")?;
    if !metadata.is_file() || metadata_is_symlink_or_reparse(&metadata) {
        bail!("Screen image is not a direct regular file.");
    }
    let canonical = std::fs::canonicalize(path).context("Screen image could not be resolved.")?;
    if canonical.parent() != Some(root.as_path())
        || canonical.file_name() != Some(OsStr::new(&expected_name))
    {
        bail!("Screen image escaped the managed Screens directory.");
    }
    let opened = File::open(&canonical).context("Screen image could not be opened.")?;
    if !opened
        .metadata()
        .context("Screen image metadata could not be read.")?
        .is_file()
    {
        bail!("Screen image is not a regular file.");
    }
    Ok(canonical)
}

pub(crate) fn metadata_is_symlink_or_reparse(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink() || metadata_is_reparse_point(metadata)
}

#[cfg(target_os = "windows")]
fn metadata_is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Only Windows has reparse points beyond symlinks.
#[cfg(not(target_os = "windows"))]
fn metadata_is_reparse_point(_metadata: &std::fs::Metadata) -> bool {
    false
}

fn chat_fact(value: u64) -> Result<i64> {
    if value > MAX_CHAT_TOTAL {
        bail!("Live chat accounting fact exceeds the safe wire range.");
    }
    Ok(value as i64)
}

fn chat_contribution(
    message: &LiveChatMessage,
    old: &ChatContribution,
) -> Result<ChatContribution> {
    if message.is_deleted {
        let known = if old.gift_group.is_some() {
            old.clone()
        } else {
            let mut visible = message.clone();
            visible.is_deleted = false;
            chat_contribution(&visible, old)?
        };
        return Ok(ChatContribution {
            gift_group: known.gift_group,
            gift_parent: known.gift_parent,
            gift_child: known.gift_child,
            ..Default::default()
        });
    }
    let mut next = ChatContribution::default();
    if matches!(
        message.event_type,
        LiveChatEventType::Message | LiveChatEventType::Paid
    ) {
        next.chatter = Some(format!(
            "{}:{}",
            stream_platform_id(message.platform),
            message.author_id.as_deref().unwrap_or(&message.author_name)
        ));
    }
    match &message.details {
        Some(LiveChatEventDetails::Follow { .. }) => next.follows = 1,
        Some(LiveChatEventDetails::Subscription {
            subscription,
            gift_count,
            community_gift_id,
            ..
        }) => {
            next.supporters = match subscription {
                SubscriptionKind::CommunitySubGift => i64::from(gift_count.unwrap_or(1)),
                _ => 1,
            };
            next.gift_parent = *subscription == SubscriptionKind::CommunitySubGift;
            next.gift_child = *subscription == SubscriptionKind::SubGift;
            if next.gift_parent || next.gift_child {
                next.gift_group = community_gift_id.clone().filter(|group| !group.is_empty());
            }
        }
        Some(LiveChatEventDetails::Membership {
            membership,
            gift_count,
            ..
        }) => {
            next.supporters = match membership {
                MembershipKind::Gift => i64::from(gift_count.unwrap_or(1)),
                MembershipKind::GiftReceived => 0,
                _ => 1,
            };
        }
        Some(LiveChatEventDetails::Cheer { bits })
        | Some(LiveChatEventDetails::PowerUp { bits, .. }) => next.bits = chat_fact(*bits)?,
        Some(LiveChatEventDetails::SuperChat {
            amount_micros,
            currency,
            ..
        })
        | Some(LiveChatEventDetails::SuperSticker {
            amount_micros,
            currency,
            ..
        }) => {
            if currency.encode_utf16().count() > 64 {
                bail!("Live chat currency exceeds the accounting wire bound.");
            }
            next.currency = Some(currency.clone());
            next.amount_micros = chat_fact(*amount_micros)?;
        }
        Some(LiveChatEventDetails::Raid { .. }) => next.raids = 1,
        _ => {}
    }
    Ok(next)
}

fn adjust_chat_total(total: &mut u64, delta: i64) -> Result<()> {
    let value = i128::from(*total) + i128::from(delta);
    if !(0..=i128::from(MAX_CHAT_TOTAL)).contains(&value) {
        bail!("Live chat total exceeds the safe wire range.");
    }
    *total = value as u64;
    Ok(())
}

/// Each delivery touches only its row, indexed author reference and gift
/// group counters. No full-session row scan or in-memory lifetime ID set.
fn update_chat_totals(conn: &Connection, message: &LiveChatMessage, inserted: bool) -> Result<()> {
    let payload = conn
        .query_row(
            "SELECT totals_json FROM session_chat_totals WHERE session_id = ?1",
            params![message.session_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    let Some(payload) = payload else {
        return Ok(());
    }; // historical coverage stays unavailable
    let mut totals: SessionChatTotals = serde_json::from_str(&payload)?;
    let old = conn
        .query_row(
            "SELECT contribution_json FROM live_chat_contributions WHERE message_id = ?1",
            params![message.id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    let old: ChatContribution = old
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    let next = chat_contribution(message, &old)?;
    if !inserted && old == next {
        return Ok(());
    }
    let SessionChatTotals::Available {
        revision,
        message_count,
        chatters,
        platforms,
        follows,
        supporters,
        bits,
        tips,
        raids,
        ..
    } = &mut totals
    else {
        return Ok(());
    };
    adjust_chat_total(revision, 1)?;
    if inserted {
        adjust_chat_total(message_count, 1)?;
    }
    if !platforms.contains(&message.platform) {
        platforms.push(message.platform);
    }
    for (contribution, sign) in [(&old, -1), (&next, 1)] {
        if let Some(author) = &contribution.chatter {
            let before = conn.query_row("SELECT message_count FROM session_chat_authors WHERE session_id = ?1 AND author_key = ?2",
                params![message.session_id, author], |row| row.get::<_, i64>(0)).optional()?.unwrap_or(0);
            let after = before
                .checked_add(sign)
                .filter(|value| (0..=MAX_CHAT_TOTAL as i64).contains(value))
                .ok_or_else(|| {
                    anyhow::anyhow!("Live chat author accounting exceeds the safe range.")
                })?;
            if after < 0 {
                bail!("Live chat author accounting is inconsistent.");
            }
            adjust_chat_total(chatters, i64::from(after > 0) - i64::from(before > 0))?;
            if after == 0 {
                conn.execute(
                    "DELETE FROM session_chat_authors WHERE session_id = ?1 AND author_key = ?2",
                    params![message.session_id, author],
                )?;
            } else {
                conn.execute("INSERT INTO session_chat_authors (session_id, author_key, message_count) VALUES (?1, ?2, ?3)
                    ON CONFLICT(session_id, author_key) DO UPDATE SET message_count = excluded.message_count", params![message.session_id, author, after])?;
            }
        }
        adjust_chat_total(follows, sign * contribution.follows)?;
        adjust_chat_total(bits, sign * contribution.bits)?;
        adjust_chat_total(raids, sign * contribution.raids)?;
        if contribution.gift_child && contribution.gift_group.is_some() {
            // Singles are represented by the group's unsuppressed child sum.
        } else {
            adjust_chat_total(supporters, sign * contribution.supporters)?;
        }
        if let Some(group) = &contribution.gift_group {
            let (parents, children) = conn.query_row("SELECT parent_count, child_supporters FROM session_chat_gifts WHERE session_id = ?1 AND gift_group = ?2",
                params![message.session_id, group], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))).optional()?.unwrap_or((0, 0));
            let next_parents = parents
                .checked_add(sign * i64::from(contribution.gift_parent))
                .filter(|value| (0..=MAX_CHAT_TOTAL as i64).contains(value))
                .ok_or_else(|| anyhow::anyhow!("Live chat gift parents exceed the safe range."))?;
            let next_children = children
                .checked_add(
                    sign * if contribution.gift_child {
                        contribution.supporters
                    } else {
                        0
                    },
                )
                .filter(|value| (0..=MAX_CHAT_TOTAL as i64).contains(value))
                .ok_or_else(|| anyhow::anyhow!("Live chat gift children exceed the safe range."))?;
            if next_parents < 0 || next_children < 0 {
                bail!("Live chat gift accounting is inconsistent.");
            }
            let before = if parents == 0 { children } else { 0 };
            let after = if next_parents == 0 { next_children } else { 0 };
            adjust_chat_total(supporters, after - before)?;
            conn.execute("INSERT INTO session_chat_gifts (session_id, gift_group, parent_count, child_supporters) VALUES (?1, ?2, ?3, ?4)
                ON CONFLICT(session_id, gift_group) DO UPDATE SET parent_count = excluded.parent_count, child_supporters = excluded.child_supporters",
                params![message.session_id, group, next_parents, next_children])?;
        }
        if let Some(currency) = &contribution.currency {
            // Zero-valued active tips still establish a measured currency.
            // Remove it only after its last active old/new contribution retires.
            let references = conn.query_row("SELECT message_count FROM session_chat_currencies WHERE session_id = ?1 AND currency = ?2",
                params![message.session_id, currency], |row| row.get::<_, i64>(0)).optional()?.unwrap_or(0);
            let next_references = references
                .checked_add(sign)
                .filter(|value| (0..=MAX_CHAT_TOTAL as i64).contains(value))
                .ok_or_else(|| {
                    anyhow::anyhow!("Live chat currency references exceed the safe range.")
                })?;
            let index = tips
                .iter()
                .position(|tip| &tip.currency == currency)
                .unwrap_or_else(|| {
                    tips.push(SessionChatTipTotal {
                        currency: currency.clone(),
                        amount_micros: 0,
                    });
                    tips.len() - 1
                });
            adjust_chat_total(
                &mut tips[index].amount_micros,
                sign * contribution.amount_micros,
            )?;
            if next_references == 0 {
                if tips[index].amount_micros != 0 {
                    bail!("Live chat currency accounting is inconsistent.");
                }
                tips.remove(index);
                conn.execute(
                    "DELETE FROM session_chat_currencies WHERE session_id = ?1 AND currency = ?2",
                    params![message.session_id, currency],
                )?;
            } else {
                conn.execute("INSERT INTO session_chat_currencies (session_id, currency, message_count) VALUES (?1, ?2, ?3)
                    ON CONFLICT(session_id, currency) DO UPDATE SET message_count = excluded.message_count", params![message.session_id, currency, next_references])?;
            }
        }
    }
    if tips.len() > MAX_CHAT_CURRENCIES {
        bail!("Live chat currencies exceed the accounting wire bound.");
    }
    tips.sort_by_key(|tip| std::cmp::Reverse(tip.amount_micros));
    conn.execute("INSERT INTO live_chat_contributions (message_id, session_id, contribution_json) VALUES (?1, ?2, ?3)
        ON CONFLICT(message_id) DO UPDATE SET contribution_json = excluded.contribution_json",
        params![message.id, message.session_id, serde_json::to_string(&next)?])?;
    conn.execute(
        "UPDATE session_chat_totals SET totals_json = ?2 WHERE session_id = ?1",
        params![message.session_id, serde_json::to_string(&totals)?],
    )?;
    Ok(())
}

fn live_chat_cursor(message: &LiveChatMessage) -> String {
    format!("{}\n{}", message.received_at, message.id)
}

fn items_page(items: Vec<SessionListItem>, next_cursor: Option<String>) -> SessionListPage {
    SessionListPage { items, next_cursor }
}

fn session_list_cursor(item: &SessionListItem) -> String {
    format!("{}\n{}", item.started_at, item.id)
}

fn parse_session_list_cursor(cursor: &str) -> Result<(&str, &str)> {
    let (started_at, id) = cursor
        .split_once('\n')
        .ok_or_else(|| anyhow::anyhow!("Session list cursor is invalid."))?;
    if started_at.is_empty() || id.is_empty() || id.contains('\n') {
        bail!("Session list cursor is invalid.");
    }
    Ok((started_at, id))
}

fn session_detail_cursor(created_at: &str, id: &str) -> String {
    format!("{created_at}\n{id}")
}

fn parse_session_detail_cursor(cursor: &str) -> Result<(&str, &str)> {
    let (created_at, id) = cursor
        .split_once('\n')
        .ok_or_else(|| anyhow::anyhow!("Session detail cursor is invalid."))?;
    if created_at.is_empty() || id.is_empty() || id.contains('\n') {
        bail!("Session detail cursor is invalid.");
    }
    Ok((created_at, id))
}

fn parse_live_chat_cursor(cursor: &str) -> Result<(&str, &str)> {
    let (received_at, id) = cursor
        .split_once('\n')
        .ok_or_else(|| anyhow::anyhow!("Comments cursor is invalid."))?;
    if received_at.is_empty()
        || id.is_empty()
        || received_at.len() > 128
        || id.len() > 512
        || id.contains('\n')
    {
        bail!("Comments cursor is invalid.");
    }
    Ok((received_at, id))
}

/// Every chat row of one session, oldest first, for the community backfill
/// (plan 225 A3). The caller holds the lock.
pub(crate) fn live_chat_messages_for_session_for_community(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<LiveChatMessage>> {
    let mut stmt = conn.prepare(
        "SELECT id, session_id, provider_message_id, platform, target_id, author_id,
                author_name, author_avatar_url, author_badges_json, author_roles_json,
                published_at, received_at, message_text, fragments_json, event_type,
                amount_text, is_deleted, raw_provider_type, details_json, reply_json, first_message,
                author_affiliation_json, author_verified, arrival_json
         FROM live_chat_messages
         WHERE session_id = ?1
         ORDER BY received_at ASC, id ASC",
    )?;
    let rows = stmt.query_map(params![session_id], live_chat_message_from_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn live_chat_message_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LiveChatMessage> {
    let platform_id: String = row.get(3)?;
    let author_badges_json: String = row.get(8)?;
    let author_roles_json: String = row.get(9)?;
    let fragments_json: String = row.get(13)?;
    let event_type_json: String = row.get(14)?;
    let mut message = LiveChatMessage {
        id: row.get(0)?,
        session_id: row.get(1)?,
        provider_message_id: row.get(2)?,
        platform: stream_platform_from_id(&platform_id).unwrap_or(StreamPlatform::Custom),
        target_id: row.get(4)?,
        author_id: row.get(5)?,
        author_name: row.get(6)?,
        author_avatar_url: row.get(7)?,
        author_badges: serde_json::from_str(&author_badges_json).unwrap_or_default(),
        author_roles: serde_json::from_str(&author_roles_json).unwrap_or_default(),
        published_at: row.get(10)?,
        received_at: row.get(11)?,
        message_text: row.get(12)?,
        fragments: serde_json::from_str::<Vec<LiveChatMessageFragment>>(&fragments_json)
            .unwrap_or_default(),
        event_type: serde_json::from_str::<LiveChatEventType>(&event_type_json)
            .unwrap_or(LiveChatEventType::Message),
        amount_text: row.get(15)?,
        is_deleted: row.get(16)?,
        raw_provider_type: row.get(17)?,
        // An unreadable stored detail degrades to a plain row, never a load failure.
        details: row
            .get::<_, Option<String>>(18)?
            .and_then(|json| serde_json::from_str(&json).ok()),
        reply: row
            .get::<_, Option<String>>(19)?
            .and_then(|json| serde_json::from_str(&json).ok()),
        first_message: row.get::<_, Option<bool>>(20)?.unwrap_or(false),
        first_in_session: false,
        author_handle: None,
        author_affiliation: row
            .get::<_, Option<String>>(21)?
            .and_then(|json| serde_json::from_str(&json).ok()),
        // An unknown stored word shows no check, never a load failure.
        author_verified: row
            .get::<_, Option<String>>(22)?
            .as_deref()
            .and_then(LiveChatAuthorVerified::from_stored),
        // Plan 225: the arrival facts, when the row carried them. An
        // unreadable stored value reads as none, never a load failure.
        arrival: row
            .get::<_, Option<String>>(23)?
            .and_then(|json| serde_json::from_str(&json).ok()),
    };
    // Kick rows stored before plan 085 hold the raw `[emote:<id>:<name>]`
    // tokens and no fragments; a rehydrated session still shows the images.
    if message.platform == StreamPlatform::Kick
        && message.fragments.is_empty()
        && !message.is_deleted
        && message.message_text.contains("[emote:")
    {
        (message.message_text, message.fragments) =
            crate::kick_chat::kick_message_parts(&message.message_text);
    }
    Ok(message)
}

/// The moderation operation columns, in the order `chat_moderation_operation_from_row` reads.
const CHAT_MODERATION_OPERATION_COLUMNS: &str =
    "id, session_id, message_id, platform, target_id, provider_message_id,
     author_name, excerpt, source_json, reason, phase_json, confirm_mode_json,
     requires_explicit_confirm, confirm_by, execute_at, outcome, outcome_code_json,
     attempts, created_at, updated_at";

fn chat_moderation_operation_from_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<ModerationOperation> {
    fn json_column<T: serde::de::DeserializeOwned>(
        row: &rusqlite::Row<'_>,
        index: usize,
    ) -> rusqlite::Result<T> {
        let json: String = row.get(index)?;
        serde_json::from_str(&json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })
    }
    let platform_id: String = row.get(3)?;
    let outcome_code = row
        .get::<_, Option<String>>(16)?
        .map(|json| {
            serde_json::from_str(&json).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    16,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .transpose()?;
    let attempts: i64 = row.get(17)?;
    Ok(ModerationOperation {
        operation_id: row.get(0)?,
        session_id: row.get(1)?,
        message_id: row.get(2)?,
        platform: stream_platform_from_id(&platform_id).unwrap_or(StreamPlatform::Custom),
        target_id: row.get(4)?,
        provider_message_id: row.get(5)?,
        author_name: row.get(6)?,
        excerpt: row.get(7)?,
        // Plan 209 review fix 20: a source this build doesn't know (one a
        // newer Videorc wrote) reads as `manual` instead of failing the row.
        source: serde_json::from_str(&row.get::<_, String>(8)?)
            .unwrap_or(crate::live_chat_moderation::ModerationSource::Manual),
        reason: row.get(9)?,
        phase: json_column(row, 10)?,
        confirm_mode: json_column(row, 11)?,
        requires_explicit_confirm: row.get(12)?,
        confirm_by: row.get(13)?,
        execute_at: row.get(14)?,
        outcome: row.get(15)?,
        outcome_code,
        attempts: u32::try_from(attempts).unwrap_or(0),
        created_at: row.get(18)?,
        updated_at: row.get(19)?,
    })
}

fn chat_send_operation_from_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<CommentsSendOperation> {
    let phase_json: String = row.get(3)?;
    let destinations_json: String = row.get(4)?;
    let phase = serde_json::from_str(&phase_json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let destinations = serde_json::from_str(&destinations_json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(CommentsSendOperation {
        id: row.get(0)?,
        session_id: row.get(1)?,
        text: row.get(2)?,
        phase,
        destinations,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn noise_cleanup_job_from_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<PersistedNoiseCleanupJob> {
    let status_text: String = row.get(5)?;
    let status = status_text.parse().map_err(|error: String| {
        rusqlite::Error::FromSqlConversionFailure(
            5,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
        )
    })?;
    let progress: i64 = row.get(6)?;
    let source_identity_json: String = row.get(2)?;
    let source_content_identity = serde_json::from_str(&source_identity_json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let source_object_identity_json: String = row.get(3)?;
    let source_object_identity =
        serde_json::from_str(&source_object_identity_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                3,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?;
    Ok(PersistedNoiseCleanupJob {
        job: NoiseCleanupJob {
            id: row.get(0)?,
            source_session_id: row.get(1)?,
            status,
            progress_percent: u8::try_from(progress.clamp(0, 100)).unwrap_or(0),
            preset: row.get(7)?,
            output_session_id: row.get(8)?,
            output_path: row.get(9)?,
            error_code: row.get(10)?,
            error_message: row.get(11)?,
            created_at: row.get(12)?,
            updated_at: row.get(13)?,
        },
        source_identity: SessionFileBoundIdentity {
            content_identity: source_content_identity,
            object_identity: source_object_identity,
        },
        source_full_sha256: row.get(4)?,
    })
}

fn query_noise_cleanup_jobs<P: rusqlite::Params>(
    conn: &Connection,
    filter: &str,
    params: P,
) -> Result<Vec<PersistedNoiseCleanupJob>> {
    let sql = format!(
        "SELECT id, source_session_id, source_identity_json, source_object_identity_json,
                source_full_sha256, status, progress_percent, preset,
                output_session_id, output_path, error_code, error_message, created_at, updated_at
         FROM noise_cleanup_jobs {filter}"
    );
    let mut statement = conn.prepare(&sql)?;
    let rows = statement.query_map(params, noise_cleanup_job_from_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn query_one_noise_cleanup_job<P: rusqlite::Params>(
    conn: &Connection,
    filter: &str,
    params: P,
) -> Result<Option<PersistedNoiseCleanupJob>> {
    let mut jobs = query_noise_cleanup_jobs(conn, filter, params)?;
    Ok(jobs.pop())
}

fn clean_cut_text_column_error(index: usize, error: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        index,
        rusqlite::types::Type::Text,
        Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
    )
}

fn clean_cut_job_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PersistedCleanCutJob> {
    let mode_text: String = row.get(2)?;
    let mode: CleanCutMode = mode_text
        .parse()
        .map_err(|error: String| clean_cut_text_column_error(2, error))?;
    let state_text: String = row.get(3)?;
    let state: CleanCutJobState = state_text
        .parse()
        .map_err(|error: String| clean_cut_text_column_error(3, error))?;
    let progress: Option<f64> = row.get(5)?;
    let edl_json: Option<String> = row.get(9)?;
    let edl_revision: i64 = row.get(10)?;
    // A cut list that no longer parses is reported as absent rather than
    // failing every list; the worker rebuilds it on the next start.
    let edl_summary = edl_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<CleanCutEdl>(json).ok())
        .map(|edl| edl.summary());
    Ok(PersistedCleanCutJob {
        job: CleanCutJob {
            id: row.get(0)?,
            source_session_id: row.get(1)?,
            mode,
            state,
            step: row.get(4)?,
            progress: progress.unwrap_or(0.0).clamp(0.0, 1.0),
            edl_revision: u32::try_from(edl_revision.max(0)).unwrap_or(u32::MAX),
            edl_summary,
            transcript_path: row.get(7)?,
            output_session_id: row.get(11)?,
            error_code: row.get(12)?,
            error_message: row.get(13)?,
            created_at: row.get(14)?,
            updated_at: row.get(15)?,
        },
        source_identity_json: row.get(6)?,
        analysis_json: row.get(8)?,
        edl_json,
        render_json: row.get(16)?,
    })
}

fn query_clean_cut_jobs<P: rusqlite::Params>(
    conn: &Connection,
    filter: &str,
    params: P,
) -> Result<Vec<PersistedCleanCutJob>> {
    let sql = format!(
        "SELECT id, source_session_id, mode, state, step, progress, source_identity_json,
                transcript_path, analysis_json, edl_json, edl_revision, output_session_id,
                error_code, error_message, created_at, updated_at, render_json
         FROM clean_cut_jobs {filter}"
    );
    let mut statement = conn.prepare(&sql)?;
    let rows = statement.query_map(params, clean_cut_job_from_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn query_one_clean_cut_job<P: rusqlite::Params>(
    conn: &Connection,
    filter: &str,
    params: P,
) -> Result<Option<PersistedCleanCutJob>> {
    let mut jobs = query_clean_cut_jobs(conn, filter, params)?;
    Ok(jobs.pop())
}

fn query_repair_jobs(conn: &Connection, filter: &str) -> Result<Vec<RepairJob>> {
    let sql = format!(
        "SELECT id, file_path, status, intended_fps, expect_audio, outcome_json, reason, created_at, updated_at, pipeline_reported_audio_loss, pipeline_reported_freezes, still_source_json
         FROM repair_jobs {filter} ORDER BY created_at DESC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| {
        let status: String = row.get(2)?;
        let expect_audio: i64 = row.get(4)?;
        let outcome_json: Option<String> = row.get(5)?;
        Ok(RepairJob {
            id: row.get(0)?,
            file_path: row.get(1)?,
            status: RepairJobStatus::from_db(&status),
            intended_fps: row.get(3)?,
            expect_audio: expect_audio != 0,
            pipeline_reported_audio_loss: row.get::<_, i64>(9)? != 0,
            pipeline_reported_freezes: row.get::<_, i64>(10)? != 0,
            still_source: row
                .get::<_, Option<String>>(11)?
                .as_deref()
                .and_then(|value| serde_json::from_str(value).ok()),
            outcome: outcome_json
                .as_deref()
                .and_then(|value| serde_json::from_str(value).ok()),
            reason: row.get(6)?,
            created_at: row.get(7)?,
            updated_at: row.get(8)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn latest_quality_status_for_path_locked(
    conn: &Connection,
    file_path: &str,
) -> Result<Option<(String, GateStatus)>> {
    let mut stmt = conn.prepare(
        "SELECT outcome_json, reason, updated_at, status
         FROM repair_jobs
         WHERE file_path = ?1
           AND status IN ('completed', 'running')
           AND outcome_json IS NOT NULL
         ORDER BY updated_at DESC, created_at DESC",
    )?;
    let rows = stmt.query_map(params![file_path], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;

    for row in rows {
        let (outcome_json, reason, updated_at, job_status) = row?;
        if let Ok(status) = serde_json::from_str::<GateStatus>(&outcome_json) {
            if reason.as_deref().is_some_and(|value| !value.is_empty())
                && matches!(
                    status,
                    GateStatus::Ready { .. } | GateStatus::Repaired { .. }
                )
            {
                continue;
            }
            if job_status == "running"
                && matches!(
                    status,
                    GateStatus::Ready { .. } | GateStatus::Repaired { .. }
                )
            {
                continue;
            }
            return Ok(Some((updated_at, status)));
        }
    }

    Ok(None)
}

/// Human label for a session's composition (Library rewrite L1): the layout
/// preset name, or the stream preset for stream-only sessions. A two-source
/// preset recorded with one of its sources off says what was recorded (ogre
/// 2026-10-13: camera Off, every take read "Screen + Camera"). Pure + tested.
/// The Library's Scene column for a voice take.
pub const VOICE_ONLY_SCENE_LABEL: &str = "Voice only";

/// W50: a recording made with no camera, no screen or window and no test
/// pattern: its picture is the scene's background held still, its sound the
/// microphone. A take's sources are the ones it started with, plus any that
/// joined a voice take ([`Database::add_joined_session_sources`]).
pub fn session_is_voice_take(
    sources: Option<&crate::protocol::SourceSelection>,
    mode: &str,
) -> bool {
    mode == "record"
        && sources.is_some_and(|sources| {
            sources.camera_id.is_none()
                && sources.screen_id.is_none()
                && sources.window_id.is_none()
                && !sources.test_pattern
        })
}

/// W50: a voice take that a camera and a screen joined one after the other
/// has both in the file, whatever the last layout showed.
fn preset_naming_both_sources(
    preset: crate::protocol::LayoutPreset,
) -> crate::protocol::LayoutPreset {
    use crate::protocol::LayoutPreset;
    match preset {
        LayoutPreset::ScreenOnly
        | LayoutPreset::CameraOnly
        | LayoutPreset::DualSplit
        | LayoutPreset::CameraPip => LayoutPreset::ScreenCamera,
        LayoutPreset::VerticalScreenOnly
        | LayoutPreset::VerticalCameraOnly
        | LayoutPreset::VerticalDualSplit
        | LayoutPreset::VerticalCameraPip => LayoutPreset::VerticalScreenCamera,
        shows_both => shows_both,
    }
}

pub fn session_scene_label(
    layout: &LayoutSettings,
    sources: Option<&crate::protocol::SourceSelection>,
    stream_preset: Option<&str>,
    mode: &str,
) -> Option<String> {
    use crate::protocol::LayoutPreset;
    if mode == "streaming"
        && let Some(preset) = stream_preset
            .map(str::trim)
            .filter(|value| !value.is_empty())
    {
        return Some(preset.to_string());
    }
    if session_is_voice_take(sources, mode) {
        return Some(VOICE_ONLY_SCENE_LABEL.to_string());
    }
    if let Some(sources) = sources {
        let has_camera = sources.camera_id.is_some();
        let has_screen =
            sources.screen_id.is_some() || sources.window_id.is_some() || sources.test_pattern;
        let vertical = matches!(
            layout.layout_preset,
            LayoutPreset::VerticalCameraTop
                | LayoutPreset::VerticalCameraBottom
                | LayoutPreset::VerticalSplit
                | LayoutPreset::VerticalScreenCamera
        );
        let both = vertical
            || matches!(
                layout.layout_preset,
                LayoutPreset::ScreenCamera | LayoutPreset::SideBySide
            );
        if both && has_screen != has_camera {
            let one = if has_screen {
                "Screen only"
            } else {
                "Camera only"
            };
            return Some(if vertical {
                format!("Vertical · {one}")
            } else {
                one.to_string()
            });
        }
    }
    Some(
        match layout.layout_preset {
            crate::protocol::LayoutPreset::ScreenCamera => "Screen + Camera",
            crate::protocol::LayoutPreset::ScreenOnly => "Screen only",
            crate::protocol::LayoutPreset::CameraOnly => "Camera only",
            crate::protocol::LayoutPreset::SideBySide => "Side by side",
            crate::protocol::LayoutPreset::VerticalCameraTop => "Vertical · Camera top",
            crate::protocol::LayoutPreset::VerticalCameraBottom => "Vertical · Camera bottom",
            crate::protocol::LayoutPreset::VerticalSplit => "Vertical · Split",
            crate::protocol::LayoutPreset::VerticalScreenCamera => "Vertical · Screen + Camera",
            crate::protocol::LayoutPreset::VerticalScreenOnly => "Vertical · Screen only",
            crate::protocol::LayoutPreset::VerticalCameraOnly => "Vertical · Camera only",
            crate::protocol::LayoutPreset::DualSplit => "Dual split",
            crate::protocol::LayoutPreset::CameraPip => "Picture in picture",
            crate::protocol::LayoutPreset::VerticalDualSplit => "Vertical · Dual split",
            crate::protocol::LayoutPreset::VerticalCameraPip => "Vertical · Picture in picture",
        }
        .to_string(),
    )
}

/// A stored container the session protocol does not recognise must degrade to
/// "no container" for that one row — never fail the whole list. One malformed
/// row once took recording down for every client (2026-08-17): the renderer's
/// protocol validation rejects the full sessions.list response on any single
/// bad value. Validated against the real protocol enum so the accepted set can
/// never drift from what clients enforce.
fn normalized_session_container(value: Option<String>) -> Option<String> {
    value.filter(|container| {
        let recognised = serde_json::from_value::<crate::protocol::RecordingContainer>(
            serde_json::Value::String(container.clone()),
        )
        .is_ok();
        if !recognised {
            tracing::warn!(
                container,
                "session row carries a container the protocol does not know; listing it without one"
            );
        }
        recognised
    })
}

/// The `processing_kind` values a listed session row may carry to clients.
/// Keep it equal to the renderer's closed `processingKind` schema
/// (`apps/desktop/src/shared/backend-rpc-contract.ts`). `performance-check`
/// is deliberately absent: its rows are always `library_hidden` and never
/// listed, and clients would reject it if one ever were.
const LISTED_PROCESSING_KINDS: [&str; 1] = ["noise-cleanup"];

/// The `processing_kind` twin of `normalized_session_container` (plan 119
/// decision 12): a stored kind clients do not know degrades to "no kind" for
/// that one row, never a dead list. The renderer validates the field as a
/// closed literal, so one row written by a newer app into the shared profile
/// would otherwise reject the whole sessions.list response. This makes reads
/// tolerant only; writers must still never store a new kind.
fn normalized_processing_kind(value: Option<String>) -> Option<String> {
    value.filter(|processing_kind| {
        let listed = LISTED_PROCESSING_KINDS.contains(&processing_kind.as_str());
        if !listed {
            tracing::warn!(
                processing_kind,
                "session row carries a processing kind clients do not know; listing it without one"
            );
        }
        listed
    })
}

fn clip_mark_source_label(source: crate::protocol::ClipMarkSource) -> &'static str {
    match source {
        crate::protocol::ClipMarkSource::Voice => "voice",
        crate::protocol::ClipMarkSource::Manual => "manual",
    }
}

/// Plan 209 S2: the activity list keeps 1,000 rows or 30 days, whichever
/// is smaller.
pub(crate) const AGENT_ACTIVITY_MAX_ROWS: usize = 1_000;
pub(crate) const AGENT_ACTIVITY_MAX_DAYS: i64 = 30;

/// How an agent action ended. The wire word is the Settings list's word.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AgentActivityOutcome {
    Ok,
    Refused,
    Failed,
    Timeout,
}

impl AgentActivityOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Refused => "refused",
            Self::Failed => "failed",
            Self::Timeout => "timeout",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "ok" => Self::Ok,
            "refused" => Self::Refused,
            "timeout" => Self::Timeout,
            _ => Self::Failed,
        }
    }
}

/// One row of the agents' Activity list (plan 209 S2): who did what, when,
/// and how it ended. `summary` is a short rendering of the arguments, never
/// a secret (tool arguments carry none by design).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentActivityEntry {
    pub id: String,
    pub at: String,
    pub agent_id: String,
    pub agent_name: String,
    pub tool: String,
    pub summary: String,
    pub outcome: AgentActivityOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

fn prune_agent_activity_locked(conn: &Connection, now: chrono::DateTime<Utc>) -> Result<()> {
    let cutoff = (now - chrono::Duration::days(AGENT_ACTIVITY_MAX_DAYS)).to_rfc3339();
    conn.execute("DELETE FROM agent_activity WHERE at < ?1", params![cutoff])?;
    conn.execute(
        "DELETE FROM agent_activity WHERE id NOT IN (
            SELECT id FROM agent_activity ORDER BY at DESC, id DESC LIMIT ?1
        )",
        params![i64::try_from(AGENT_ACTIVITY_MAX_ROWS).unwrap_or(1_000)],
    )?;
    Ok(())
}

/// Notes without a session that are kept. Nothing in the app lists them;
/// they are there for reading a database by hand after a problem.
const SESSIONLESS_HEALTH_EVENTS_MAX_ROWS: usize = 500;
/// The most one new note removes. An older version kept them all, and
/// removing 100,000 at once holds the only database lock for half a second.
const SESSIONLESS_HEALTH_EVENTS_PRUNE_ROWS: usize = 1_000;

/// Never touches a note that has a session.
fn prune_sessionless_health_events_locked(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM health_events WHERE id IN (
            SELECT id FROM health_events WHERE session_id IS NULL
            ORDER BY created_at DESC, id DESC LIMIT ?1 OFFSET ?2
        )",
        params![
            i64::try_from(SESSIONLESS_HEALTH_EVENTS_PRUNE_ROWS).unwrap_or(1_000),
            i64::try_from(SESSIONLESS_HEALTH_EVENTS_MAX_ROWS).unwrap_or(500),
        ],
    )?;
    Ok(())
}

fn ensure_column(conn: &Connection, table: &str, column: &str, definition: &str) -> Result<()> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;

    for existing in columns {
        if existing? == column {
            return Ok(());
        }
    }

    conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {definition}"), [])?;
    Ok(())
}

#[allow(dead_code)]
fn normalized_scopes(scopes: Vec<String>) -> Vec<String> {
    let mut scopes = scopes
        .into_iter()
        .map(|scope| scope.trim().to_string())
        .filter(|scope| !scope.is_empty())
        .collect::<Vec<_>>();
    scopes.sort();
    scopes.dedup();
    scopes
}

pub fn default_database_path() -> PathBuf {
    // Smokes and probes run alongside the owner's real instance; an isolated
    // database (secrets and preview dirs derive from its parent) keeps their
    // assertions away from real accounts and keys.
    if let Some(custom) = std::env::var_os("VIDEORC_DATABASE_PATH") {
        return PathBuf::from(custom);
    }
    platform_default_database_path()
}

/// The un-isolated profile's database, whatever `VIDEORC_DATABASE_PATH`
/// says. Only machine-wide facts may be read from beside it (the Linux VAAPI
/// quarantine); an isolated run never writes there.
pub fn platform_default_database_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home_dir()
            .join("Library")
            .join("Application Support")
            .join("Videorc")
            .join("videorc.sqlite3")
    }
    #[cfg(target_os = "windows")]
    {
        // %APPDATA% (roaming) is the conventional per-user app data root.
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join("AppData").join("Roaming"))
            .join("Videorc")
            .join("videorc.sqlite3")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        home_dir().join(".videorc").join("videorc.sqlite3")
    }
}

fn home_dir() -> PathBuf {
    let var = if cfg!(target_os = "windows") {
        "USERPROFILE"
    } else {
        "HOME"
    };
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn default_preview_dir() -> PathBuf {
    default_database_path()
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Previews")
}

pub fn default_artifacts_dir() -> PathBuf {
    default_database_path()
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Artifacts")
}

fn validate_screen_image_source(path: &Path) -> Result<()> {
    if !path.exists() {
        anyhow::bail!("Screen image does not exist: {}", path.display());
    }
    if !path.is_file() {
        anyhow::bail!("Screen image is not a file: {}", path.display());
    }

    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_lowercase)
        .unwrap_or_default();
    if !matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "webp") {
        anyhow::bail!("Screen image must be PNG, JPEG, or WebP.");
    }

    Ok(())
}

fn optimize_screen_image(
    source_path: &Path,
    destination_path: &Path,
    ffmpeg_path: &str,
) -> Result<()> {
    let filter = concat!(
        "[0:v]scale=3840:2160:force_original_aspect_ratio=increase,",
        "crop=3840:2160,gblur=sigma=30,format=rgba,colorchannelmixer=aa=1[bg];",
        "[0:v]scale=3840:2160:force_original_aspect_ratio=decrease[fg];",
        "[bg][fg]overlay=(W-w)/2:(H-h)/2:format=auto,format=rgb24[out]"
    );
    let mut command = Command::new(ffmpeg_path);
    command
        .arg("-hide_banner")
        .arg("-nostdin")
        .arg("-loglevel")
        .arg("error")
        .arg("-y")
        .args([
            "-threads",
            "1",
            "-filter_threads",
            "1",
            "-filter_complex_threads",
            "1",
        ])
        .arg("-i")
        .arg(crate::ffmpeg::ffmpeg_path_arg(source_path))
        .arg("-filter_complex")
        .arg(filter)
        .arg("-map")
        .arg("[out]")
        .arg("-frames:v")
        .arg("1")
        .args(["-threads", "1"])
        .arg(crate::ffmpeg::ffmpeg_path_arg(destination_path));
    let output = output_owned_std_with_timeout(&mut command, SCREEN_IMAGE_OPTIMIZER_TIMEOUT)
        .with_context(|| {
            format!(
                "Could not finish {ffmpeg_path} Screen image import within {} seconds",
                SCREEN_IMAGE_OPTIMIZER_TIMEOUT.as_secs()
            )
        })?;

    if output.status.success() {
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    anyhow::bail!(
        "Could not optimize Screen image{}",
        if stderr.is_empty() {
            ".".to_string()
        } else {
            format!(": {stderr}")
        }
    );
}

fn screen_name_from_path(image_path: &str) -> String {
    let stem = Path::new(image_path)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("Screen");
    let words = stem
        .replace(['-', '_'], " ")
        .split_whitespace()
        .map(title_case_word)
        .collect::<Vec<_>>();
    if words.is_empty() {
        "Screen".to_string()
    } else {
        words.join(" ")
    }
}

fn title_case_word(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str().to_lowercase()),
        None => String::new(),
    }
}

impl Database {
    pub fn scheduled_events(&self) -> Result<Vec<crate::scheduled_streams::ScheduledStreamEvent>> {
        let conn = self.lock()?;
        let mut statement =
            conn.prepare("SELECT payload FROM scheduled_stream_events ORDER BY start_utc, id")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }

    pub fn scheduled_event(
        &self,
        id: &str,
    ) -> Result<crate::scheduled_streams::ScheduledStreamEvent> {
        let payload: String = self
            .lock()?
            .query_row(
                "SELECT payload FROM scheduled_stream_events WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .context("Scheduled event was not found.")?;
        Ok(serde_json::from_str(&payload)?)
    }

    pub fn scheduled_operation(
        &self,
        id: &str,
    ) -> Result<Option<crate::scheduled_streams::ScheduleOperation>> {
        let payload: Option<String> = self
            .lock()?
            .query_row(
                "SELECT payload FROM scheduled_stream_operations WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        payload
            .map(|json| Ok(serde_json::from_str(&json)?))
            .transpose()
    }

    /// Reserve an intent atomically before provider I/O. The operation UUID also
    /// deduplicates requests after a renderer timeout or process restart.
    pub fn begin_scheduled_operation(
        &self,
        mut event: crate::scheduled_streams::ScheduledStreamEvent,
        mutation: &crate::scheduled_streams::Mutation,
        action: &str,
    ) -> Result<(
        crate::scheduled_streams::ScheduledStreamEvent,
        crate::scheduled_streams::ScheduleOperation,
        bool,
    )> {
        use crate::scheduled_streams::ScheduleOperation;
        Uuid::parse_str(&mutation.operation_id).context("Invalid operation UUID.")?;
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let prior: Option<String> = tx
            .query_row(
                "SELECT payload FROM scheduled_stream_operations WHERE id=?1",
                [&mutation.operation_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(prior) = prior {
            let operation: ScheduleOperation = serde_json::from_str(&prior)?;
            if operation.event_id != event.id
                || operation.action != action
                || operation.fingerprint
                    != crate::scheduled_streams::mutation_fingerprint(mutation)?
            {
                bail!("Operation UUID belongs to another intent.");
            }
            let current: String = tx.query_row(
                "SELECT payload FROM scheduled_stream_events WHERE id=?1",
                [&event.id],
                |r| r.get(0),
            )?;
            return Ok((serde_json::from_str(&current)?, operation, false));
        }
        let current: Option<(u64, Option<String>, String)> = tx
            .query_row(
                "SELECT revision, lease, payload FROM scheduled_stream_events WHERE id=?1",
                [&event.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        match current {
            Some((revision, lease, payload)) => {
                if revision != mutation.expected_revision {
                    bail!("Event changed. Reload before editing.");
                }
                if lease.is_some() {
                    bail!("Another operation owns this event. Refresh its progress.");
                }
                let old: crate::scheduled_streams::ScheduledStreamEvent =
                    serde_json::from_str(&payload)?;
                if old.account_id != event.account_id {
                    bail!("An event cannot move to another channel.");
                }
                if old.schema_version != 1 {
                    bail!("This event uses a newer schema. Update Videorc.");
                }
            }
            None if mutation.expected_revision == 0 && action == "saveDraft" => (),
            None => bail!("Scheduled event was not found."),
        }
        event.revision = mutation.expected_revision + 1;
        event.updated_at = Utc::now().to_rfc3339();
        event.operation_state = "pending".into();
        event.error = None;
        let operation = ScheduleOperation {
            id: mutation.operation_id.clone(),
            event_id: event.id.clone(),
            action: action.into(),
            fingerprint: crate::scheduled_streams::mutation_fingerprint(mutation)?,
            state: "pending".into(),
            stage: "reserved".into(),
            result: None,
            error: None,
            created_at: event.updated_at.clone(),
        };
        tx.execute("INSERT INTO scheduled_stream_events(id,provider,account_id,provider_event_id,start_utc,revision,lifecycle,lease,payload) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(id) DO UPDATE SET provider_event_id=excluded.provider_event_id,start_utc=excluded.start_utc,revision=excluded.revision,lifecycle=excluded.lifecycle,lease=excluded.lease,payload=excluded.payload",
            params![event.id,event.provider,event.account_id,event.provider_event_id,event.start_utc,event.revision,event.lifecycle,operation.id,serde_json::to_string(&event)?])?;
        tx.execute("INSERT INTO scheduled_stream_operations(id,event_id,state,payload) VALUES(?1,?2,?3,?4)", params![operation.id,operation.event_id,operation.state,serde_json::to_string(&operation)?])?;
        tx.commit()?;
        Ok((event, operation, true))
    }

    /// Checkpoint each provider resource ID before the next request. A journal
    /// lease is never a mutex held over network I/O.
    pub fn checkpoint_scheduled_operation(
        &self,
        event: &crate::scheduled_streams::ScheduledStreamEvent,
        operation: &crate::scheduled_streams::ScheduleOperation,
        done: bool,
    ) -> Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let changed = tx.execute("UPDATE scheduled_stream_events SET provider_event_id=?1,start_utc=?2,revision=?3,lifecycle=?4,lease=?5,payload=?6 WHERE id=?7 AND lease=?8",
            params![event.provider_event_id,event.start_utc,event.revision,event.lifecycle,if done {None} else {Some(&operation.id)},serde_json::to_string(event)?,event.id,operation.id])?;
        if changed != 1 {
            bail!("Event operation no longer owns its lease.");
        }
        tx.execute(
            "UPDATE scheduled_stream_operations SET state=?1,payload=?2 WHERE id=?3",
            params![
                operation.state,
                serde_json::to_string(operation)?,
                operation.id
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Called once during startup. Lost responses require reconciliation; never
    /// replay a create just because the renderer disconnected.
    pub fn recover_scheduled_operations_after_restart(&self) -> Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let pending: Vec<(String, String, String)> = {
            let mut statement = tx.prepare("SELECT e.payload,o.payload,o.id FROM scheduled_stream_events e JOIN scheduled_stream_operations o ON e.lease=o.id")?;
            statement
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<std::result::Result<_, _>>()?
        };
        for (payload, journal, id) in pending {
            let mut event: crate::scheduled_streams::ScheduledStreamEvent =
                serde_json::from_str(&payload)?;
            let mut operation: crate::scheduled_streams::ScheduleOperation =
                serde_json::from_str(&journal)?;
            event.operation_state = "needs-reconciliation".into();
            operation.state = "needs-reconciliation".into();
            tx.execute(
                "UPDATE scheduled_stream_events SET lease=NULL,payload=?1 WHERE id=?2",
                params![serde_json::to_string(&event)?, event.id],
            )?;
            tx.execute(
                "UPDATE scheduled_stream_operations SET state=?1,payload=?2 WHERE id=?3",
                params![operation.state, serde_json::to_string(&operation)?, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Remember a canonical output directory with its filesystem object identity
    /// so renderers can keep an opaque handle instead of a raw path (plan 260 S1.5).
    pub(crate) fn remember_output_directory(
        &self,
        raw_path: &str,
    ) -> Result<PersistentDirectoryHandle> {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() || !Path::new(trimmed).is_absolute() {
            bail!("Directory path must be an absolute path.");
        }
        let canonical = crate::resource_authority::canonicalize_resource_path(
            trimmed,
            crate::resource_authority::ResourceCapabilityKind::OutputDirectory,
        )?;
        let Some(identity) = capture_session_directory_object_identity(&canonical)? else {
            bail!("Selected directory is not available.");
        };
        let canonical_str = canonical.to_string_lossy().into_owned();
        let display_name = canonical
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or(&canonical_str)
            .to_string();
        let identity_json = serde_json::to_string(&identity)?;
        let now_ms = chrono::Utc::now().timestamp_millis();

        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let existing_id: Option<String> = tx
            .query_row(
                "SELECT id FROM persistent_output_directories
                 WHERE canonical_path = ?1 AND identity_json = ?2
                 LIMIT 1",
                params![&canonical_str, &identity_json],
                |row| row.get(0),
            )
            .optional()?;
        let id = existing_id.unwrap_or_else(|| format!("backend-directory:{}", Uuid::new_v4()));
        tx.execute(
            "INSERT INTO persistent_output_directories
                (id, canonical_path, display_name, identity_json, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
                canonical_path = excluded.canonical_path,
                display_name = excluded.display_name,
                identity_json = excluded.identity_json,
                updated_at_ms = excluded.updated_at_ms",
            params![&id, &canonical_str, &display_name, &identity_json, now_ms],
        )?;
        tx.execute(
            "DELETE FROM persistent_output_directories
             WHERE id NOT IN (
                 SELECT id FROM persistent_output_directories
                 ORDER BY updated_at_ms DESC, id DESC
                 LIMIT 32
             )",
            [],
        )?;
        tx.commit()?;
        Ok(PersistentDirectoryHandle {
            directory_handle_id: id,
            display_name,
        })
    }

    /// Resolve a backend-issued persistent output directory handle after checking
    /// that the directory still exists with the same canonical path and object identity.
    pub(crate) fn resolve_output_directory(
        &self,
        handle_id: &str,
    ) -> std::result::Result<ResolvedOutputDirectory, OutputDirectoryResolveError> {
        let Some(raw_uuid) = handle_id.strip_prefix("backend-directory:") else {
            return Err(OutputDirectoryResolveError::Invalid(
                "Directory handle is invalid.".to_string(),
            ));
        };
        if Uuid::parse_str(raw_uuid).is_err() {
            return Err(OutputDirectoryResolveError::Invalid(
                "Directory handle is invalid.".to_string(),
            ));
        }

        let row: Option<(String, String, String)> = {
            let conn = self.lock().map_err(|error| {
                OutputDirectoryResolveError::Invalid(format!(
                    "Directory authority is unavailable: {error}"
                ))
            })?;
            conn.query_row(
                "SELECT canonical_path, display_name, identity_json
                 FROM persistent_output_directories
                 WHERE id = ?1",
                params![handle_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|error| {
                OutputDirectoryResolveError::Invalid(format!(
                    "Directory authority read failed: {error}"
                ))
            })?
        };
        let Some((canonical_path, display_name, identity_json)) = row else {
            return Err(OutputDirectoryResolveError::Unknown(
                "Directory handle is unknown. Choose the folder again.".to_string(),
            ));
        };
        let stored_identity: SessionFileObjectIdentity = serde_json::from_str(&identity_json)
            .map_err(|_| {
                OutputDirectoryResolveError::Invalid(
                    "Directory authority entry is corrupted. Choose the folder again.".to_string(),
                )
            })?;

        let current_canonical = match crate::resource_authority::canonicalize_resource_path(
            &canonical_path,
            crate::resource_authority::ResourceCapabilityKind::OutputDirectory,
        ) {
            Ok(path) => path,
            Err(_) => {
                let exists = std::fs::metadata(&canonical_path).is_ok();
                if exists {
                    return Err(OutputDirectoryResolveError::IdentityChanged(
                        "Directory identity changed. Choose the folder again.".to_string(),
                    ));
                }
                return Err(OutputDirectoryResolveError::Unavailable { display_name });
            }
        };
        let current_identity = match capture_session_directory_object_identity(&current_canonical) {
            Ok(Some(identity)) => identity,
            Ok(None) => return Err(OutputDirectoryResolveError::Unavailable { display_name }),
            Err(_) => return Err(OutputDirectoryResolveError::Unavailable { display_name }),
        };
        if current_canonical.to_string_lossy() != canonical_path
            || current_identity != stored_identity
        {
            return Err(OutputDirectoryResolveError::IdentityChanged(
                "Directory identity changed. Choose the folder again.".to_string(),
            ));
        }
        Ok(ResolvedOutputDirectory {
            path: canonical_path,
            display_name,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PersistentDirectoryHandle {
    pub directory_handle_id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedOutputDirectory {
    pub path: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OutputDirectoryResolveError {
    Invalid(String),
    Unknown(String),
    Unavailable { display_name: String },
    IdentityChanged(String),
}

impl std::fmt::Display for OutputDirectoryResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(msg) | Self::Unknown(msg) | Self::IdentityChanged(msg) => {
                f.write_str(msg)
            }
            Self::Unavailable { display_name } => write!(
                f,
                "Videorc can’t find your recordings folder “{display_name}”. If it’s on a drive, reconnect the drive. Otherwise choose a folder in Output → Where recordings go."
            ),
        }
    }
}

#[cfg(test)]
mod persistent_output_directory_tests {
    use super::*;
    use std::fs;

    #[test]
    fn remembers_resolves_deduplicates_and_detects_missing_or_replaced_directories() {
        let database = Database::open_in_memory_for_tests();
        let root = std::env::temp_dir().join(format!("videorc-dir-auth-{}", Uuid::new_v4()));
        let folder = root.join("Recordings");
        fs::create_dir_all(&folder).unwrap();

        let first = database
            .remember_output_directory(folder.to_str().unwrap())
            .unwrap();
        assert!(first.directory_handle_id.starts_with("backend-directory:"));
        assert_eq!(first.display_name, "Recordings");

        let again = database
            .remember_output_directory(folder.to_str().unwrap())
            .unwrap();
        assert_eq!(again.directory_handle_id, first.directory_handle_id);

        let resolved = database
            .resolve_output_directory(&first.directory_handle_id)
            .unwrap();
        let expected_canonical = crate::resource_authority::canonicalize_resource_path(
            folder.to_str().unwrap(),
            crate::resource_authority::ResourceCapabilityKind::OutputDirectory,
        )
        .unwrap();
        assert_eq!(resolved.path, expected_canonical.to_string_lossy());
        assert_eq!(resolved.display_name, "Recordings");

        assert!(matches!(
            database.resolve_output_directory("not-a-handle"),
            Err(OutputDirectoryResolveError::Invalid(_))
        ));
        assert!(matches!(
            database
                .resolve_output_directory("backend-directory:00000000-0000-4000-8000-000000000000"),
            Err(OutputDirectoryResolveError::Unknown(_))
        ));

        fs::remove_dir_all(&folder).unwrap();
        assert!(matches!(
            database.resolve_output_directory(&first.directory_handle_id),
            Err(OutputDirectoryResolveError::Unavailable { display_name })
                if display_name == "Recordings"
        ));

        fs::create_dir_all(&folder).unwrap();
        assert!(matches!(
            database.resolve_output_directory(&first.directory_handle_id),
            Err(OutputDirectoryResolveError::IdentityChanged(_))
        ));

        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod tests {
    use super::session_scene_label;

    #[test]
    fn audio_loss_expectation_survives_repair_job_database_resume() {
        let database = test_database();
        let expected = crate::repair::QualityExpectations {
            pipeline_reported_audio_loss: true,
            ..Default::default()
        };
        let job = RepairJob::pending(
            "audio-loss".into(),
            "/recording.mp4".into(),
            &expected,
            "t0".into(),
        );
        database.upsert_repair_job(&job).unwrap();
        let restored = database.incomplete_repair_jobs().unwrap();
        assert_eq!(restored.len(), 1);
        assert!(restored[0].expectations().pipeline_reported_audio_loss);
    }

    #[test]
    fn b7_freeze_evidence_survives_the_database_for_resume_and_manual_check() {
        let database = test_database();
        let evidence = crate::repair::StillSourceEvidence {
            camera_in_scene: false,
            screen_held_frames: 640,
            longest_screen_hold_frames: 0,
            still_opening_ms: None,
        };
        let expected = crate::repair::QualityExpectations {
            still_source: Some(evidence),
            ..Default::default()
        };
        let job = RepairJob::pending("b7".into(), "/take.mp4".into(), &expected, "t0".into());
        database.upsert_repair_job(&job).unwrap();

        let restored = database.incomplete_repair_jobs().unwrap();
        assert_eq!(restored[0].expectations().still_source, Some(evidence));
        assert!(!restored[0].expectations().pipeline_reported_freezes);
        assert_eq!(
            database
                .session_freeze_evidence_for_path("/take.mp4")
                .unwrap(),
            Some((false, Some(evidence)))
        );

        // A later recording at the same path whose job stored no evidence
        // (a resumed finalization) never reads the earlier recording's.
        let later = RepairJob::pending(
            "later".into(),
            "/take.mp4".into(),
            &crate::repair::QualityExpectations::default(),
            "t1".into(),
        );
        database.upsert_repair_job(&later).unwrap();
        assert_eq!(
            database
                .session_freeze_evidence_for_path("/take.mp4")
                .unwrap(),
            None
        );

        // The session's own freeze report is kept too.
        let frozen = crate::repair::QualityExpectations {
            pipeline_reported_freezes: true,
            ..Default::default()
        };
        let job = RepairJob::pending("frozen".into(), "/frozen.mp4".into(), &frozen, "t2".into());
        database.upsert_repair_job(&job).unwrap();
        assert_eq!(
            database
                .session_freeze_evidence_for_path("/frozen.mp4")
                .unwrap(),
            Some((true, None))
        );

        // A file no session recorded.
        assert_eq!(
            database
                .session_freeze_evidence_for_path("/imported.mp4")
                .unwrap(),
            None
        );
    }

    #[test]
    fn unknown_container_degrades_to_one_row_not_a_dead_list() {
        // The class of the 2026-08-17 outage: any single stored container the
        // protocol enum rejects used to fail sessions.list validation in every
        // client, which blocked recording entirely. A bad row must list as
        // container-less; the rest of the library must be untouched.
        use super::*;
        let database = Database {
            conn: Arc::new(Mutex::new(Connection::open_in_memory().unwrap())),
            path: PathBuf::from(":memory:"),
            busy: Arc::default(),
        };
        database.migrate().unwrap();
        {
            let conn = database.lock().unwrap();
            for (id, container) in [
                ("healthy", Some("mkv")),
                ("poisoned", Some("mp42-from-the-future")),
                ("importish", None),
            ] {
                conn.execute(
                    "INSERT INTO sessions
                        (id, title, started_at, status, mode, container,
                         sources_json, layout_json, output_json)
                     VALUES (?1, ?1, '2026-08-17T00:00:00Z', 'completed', 'record', ?2,
                             '{}', ?3, '{}')",
                    params![
                        id,
                        container,
                        serde_json::to_string(&crate::protocol::default_layout_settings()).unwrap(),
                    ],
                )
                .unwrap();
            }
        }

        let sessions = database.list_sessions(10).unwrap();
        assert_eq!(sessions.len(), 3, "no row may be dropped");
        let by_id = |id: &str| {
            sessions
                .iter()
                .find(|session| session.id == id)
                .unwrap_or_else(|| panic!("{id} must list"))
        };
        assert_eq!(by_id("healthy").container.as_deref(), Some("mkv"));
        assert_eq!(
            by_id("poisoned").container,
            None,
            "an unrecognised container must degrade to none, not poison the list"
        );
        assert_eq!(by_id("importish").container, None);
        // Every listed container must round-trip through the protocol enum —
        // the exact invariant the renderer's validator enforces on clients.
        for session in &sessions {
            if let Some(container) = &session.container {
                serde_json::from_value::<crate::protocol::RecordingContainer>(
                    serde_json::Value::String(container.clone()),
                )
                .unwrap_or_else(|_| {
                    panic!("listed container {container:?} must satisfy the protocol enum")
                });
            }
        }
    }

    #[test]
    fn unknown_processing_kind_degrades_to_one_row_not_a_dead_list() {
        // Plan 119 decision 12, the container outage's twin: the renderer
        // validates `processingKind` as a closed literal, so a kind a newer
        // app wrote into the shared profile must list as kind-less instead of
        // rejecting every client's Library. A hidden internal kind that
        // somehow became visible degrades the same way.
        use super::*;
        let database = Database {
            conn: Arc::new(Mutex::new(Connection::open_in_memory().unwrap())),
            path: PathBuf::from(":memory:"),
            busy: Arc::default(),
        };
        database.migrate().unwrap();
        {
            let conn = database.lock().unwrap();
            for (id, processing_kind) in [
                ("cleaned", Some("noise-cleanup")),
                ("from-a-newer-app", Some("clean-cut")),
                ("leaked-internal", Some("performance-check")),
                ("plain", None),
            ] {
                conn.execute(
                    "INSERT INTO sessions
                        (id, title, started_at, status, mode, processing_kind,
                         sources_json, layout_json, output_json)
                     VALUES (?1, ?1, '2026-10-04T00:00:00Z', 'completed', 'record', ?2,
                             '{}', ?3, '{}')",
                    params![
                        id,
                        processing_kind,
                        serde_json::to_string(&crate::protocol::default_layout_settings()).unwrap(),
                    ],
                )
                .unwrap();
            }
        }
        let expected = |id: &str| (id == "cleaned").then_some("noise-cleanup");

        let summaries = database.list_sessions(10).unwrap();
        assert_eq!(summaries.len(), 4, "no row may be dropped");
        for session in &summaries {
            assert_eq!(
                session.processing_kind.as_deref(),
                expected(session.id.as_str()),
                "{} must list only a kind clients know",
                session.id
            );
        }

        let page = database.list_session_items_page(None, 10).unwrap();
        assert_eq!(page.items.len(), 4, "no row may be dropped");
        for item in &page.items {
            assert_eq!(
                item.processing_kind.as_deref(),
                expected(item.id.as_str()),
                "{} must list only a kind clients know",
                item.id
            );
        }
    }

    /// W137: what the engine really lists for a voice take. The Electron
    /// contract test reads the same page from the shared file.
    #[test]
    fn a_voice_take_lists_as_the_shared_page() {
        let database = Database::open_in_memory_for_tests();
        let mut take = sample_session("voice-take");
        take.title = "Voice take".to_string();
        take.started_at = "2026-12-24T09:00:00Z".to_string();
        take.output_path = None;
        take.sources.screen_id = None;
        database.create_session(&take).unwrap();

        let page = database.list_session_items_page(None, 10).unwrap();
        let shared: serde_json::Value =
            serde_json::from_str(include_str!("../../../protocol-fixtures/session-list.json"))
                .unwrap();
        assert_eq!(
            serde_json::to_value(&page).unwrap(),
            shared["voiceTakePage"]
        );

        // A role a newer app wrote into the shared profile.
        let role = |value: &str| {
            database
                .set_session_take_role("voice-take", "voice-take", value)
                .unwrap();
            let page = database.list_session_items_page(None, 10).unwrap();
            page.items[0].recording_role.clone()
        };
        assert_eq!(role("camera").as_deref(), Some("camera"));
        assert_eq!(role("from-a-newer-app"), None);
    }

    #[test]
    fn clean_cut_derivative_inserts_then_updates_in_place_and_lists_the_join_fields() {
        // Plan 119 S13 and decision 12: the derived row carries
        // `derived_from_session_id` and NO `processing_kind`; the Library
        // learns it is a Clean cut from the join on
        // `clean_cut_jobs.output_session_id`. A later render of the same
        // source and mode replaces the same file and row.
        use super::*;
        use crate::protocol::{CleanCutJobState, CleanCutMode};
        let database = test_database();
        let dir =
            std::env::temp_dir().join(format!("videorc-clean-cut-storage-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let source_mp4 = dir.join("Talk.mp4");
        std::fs::write(&source_mp4, b"source").unwrap();
        let mut source = sample_session("source");
        source.title = "Talk".to_string();
        database
            .create_completed_session(
                &source,
                "2026-10-04T10:00:00Z",
                Some(source_mp4.to_str().unwrap()),
                Some(60_000),
                Some(6),
            )
            .unwrap();

        let CleanCutJobCreation::Created(mut job) = database
            .create_clean_cut_job("source", CleanCutMode::Clean)
            .unwrap()
        else {
            panic!("expected a new job");
        };
        let output_mp4 = dir.join("Talk (Clean cut).mp4");
        std::fs::write(&output_mp4, b"cut").unwrap();
        assert!(
            database
                .complete_clean_cut_derivative(
                    &job.job.id,
                    "source",
                    "out-1",
                    "Talk (Clean cut)",
                    "Talk",
                    output_mp4.to_str().unwrap(),
                    Some(31_000),
                    3,
                )
                .is_err(),
            "a job that is not rendering cannot publish"
        );
        job.job.state = CleanCutJobState::Rendering;
        job.render_json = Some(r#"{"version":1}"#.to_string());
        database.save_clean_cut_job(&job).unwrap();
        assert!(
            database
                .complete_clean_cut_derivative(
                    &job.job.id,
                    "source",
                    "out-1",
                    "Talk (Clean cut)",
                    "Talk",
                    output_mp4.to_str().unwrap(),
                    Some(31_000),
                    3,
                )
                .unwrap()
        );
        let completed = database.clean_cut_job(&job.job.id).unwrap().unwrap();
        assert_eq!(completed.job.state, CleanCutJobState::Completed);
        assert_eq!(completed.job.output_session_id.as_deref(), Some("out-1"));
        assert_eq!(completed.job.progress, 1.0);
        assert!(completed.job.step.is_none());
        assert!(
            completed.render_json.is_none(),
            "the render record retires with the commit"
        );

        let summaries = database.list_sessions(10).unwrap();
        let output = summaries
            .iter()
            .find(|session| session.id == "out-1")
            .expect("the derived row lists");
        assert_eq!(output.title, "Talk (Clean cut)");
        assert_eq!(output.derived_from_session_id.as_deref(), Some("source"));
        assert_eq!(output.source_title.as_deref(), Some("Talk"));
        assert_eq!(
            output.processing_kind, None,
            "decision 12: never a new processing kind"
        );
        assert_eq!(output.clean_cut_of_session_id.as_deref(), Some("source"));
        assert_eq!(output.clean_cut_mode.as_deref(), Some("clean"));
        assert_eq!(output.mp4_path.as_deref(), output_mp4.to_str());
        assert!(output.output_path.is_none() && output.container.is_none());
        assert_eq!(output.duration_ms, Some(31_000));
        assert_eq!(output.mode, "record", "copied from the source");
        let source_row = summaries
            .iter()
            .find(|session| session.id == "source")
            .unwrap();
        assert_eq!(source_row.clean_cut_of_session_id, None);
        assert_eq!(source_row.clean_cut_mode, None);
        let output_json = serde_json::to_value(output).unwrap();
        assert!(output_json.get("processingKind").is_none());
        assert_eq!(
            output_json["cleanCutOfSessionId"],
            serde_json::json!("source")
        );
        assert_eq!(output_json["cleanCutMode"], serde_json::json!("clean"));
        let source_json = serde_json::to_value(source_row).unwrap();
        assert!(
            source_json.get("cleanCutOfSessionId").is_none()
                && source_json.get("cleanCutMode").is_none(),
            "absent, never null"
        );
        let page = database.list_session_items_page(None, 10).unwrap();
        let item = page.items.iter().find(|item| item.id == "out-1").unwrap();
        assert_eq!(item.clean_cut_of_session_id.as_deref(), Some("source"));
        assert_eq!(item.clean_cut_mode.as_deref(), Some("clean"));
        assert_eq!(item.processing_kind, None);
        assert!(
            page.items
                .iter()
                .find(|item| item.id == "source")
                .unwrap()
                .clean_cut_of_session_id
                .is_none()
        );

        // A later job for the same source and mode adopts the row and file.
        assert_eq!(
            database
                .clean_cut_adoptable_output("source", CleanCutMode::Clean)
                .unwrap(),
            Some(("out-1".to_string(), Some(output_mp4.display().to_string())))
        );
        assert_eq!(
            database
                .clean_cut_adoptable_output("source", CleanCutMode::Condensed)
                .unwrap(),
            None
        );
        let CleanCutJobCreation::Created(mut second) = database
            .create_clean_cut_job("source", CleanCutMode::Clean)
            .unwrap()
        else {
            panic!("a completed job is history; a new start makes a new row");
        };
        second.job.state = CleanCutJobState::Validating;
        database.save_clean_cut_job(&second).unwrap();
        std::fs::write(&output_mp4, b"cut again").unwrap();
        assert!(
            database
                .complete_clean_cut_derivative(
                    &second.job.id,
                    "source",
                    "out-1",
                    "Talk (Clean cut)",
                    "Talk",
                    output_mp4.to_str().unwrap(),
                    Some(30_000),
                    9,
                )
                .unwrap()
        );
        let summaries = database.list_sessions(10).unwrap();
        assert_eq!(
            summaries.len(),
            2,
            "updated in place: no second derived row"
        );
        let output = summaries
            .iter()
            .find(|session| session.id == "out-1")
            .unwrap();
        assert_eq!(output.duration_ms, Some(30_000));
        assert_eq!(output.file_size_bytes, Some(9));
        assert_eq!(
            output.clean_cut_of_session_id.as_deref(),
            Some("source"),
            "two jobs name the row; it lists once"
        );
        assert_eq!(
            database
                .list_session_items_page(None, 10)
                .unwrap()
                .items
                .len(),
            2
        );

        // The source vanished: nothing is inserted and the job stays as it was.
        let CleanCutJobCreation::Created(mut orphan) = database
            .create_clean_cut_job("source", CleanCutMode::Condensed)
            .unwrap()
        else {
            panic!("expected a new job");
        };
        orphan.job.state = CleanCutJobState::Rendering;
        database.save_clean_cut_job(&orphan).unwrap();
        assert!(
            !database
                .complete_clean_cut_derivative(
                    &orphan.job.id,
                    "missing-source",
                    "out-2",
                    "x",
                    "x",
                    "/rec/x.mp4",
                    None,
                    1,
                )
                .unwrap()
        );
        assert_eq!(
            database
                .clean_cut_job(&orphan.job.id)
                .unwrap()
                .unwrap()
                .job
                .state,
            CleanCutJobState::Rendering
        );

        // A Noise Cleanup derivative keeps its kind and gains no Clean cut fields.
        {
            let conn = database.lock().unwrap();
            conn.execute(
                "INSERT INTO sessions
                    (id, title, started_at, status, mode, processing_kind,
                     derived_from_session_id, sources_json, layout_json, output_json)
                 VALUES ('cleaned', 'Talk - Noise Cleaned', '2026-10-04T11:00:00Z', 'completed',
                         'record', 'noise-cleanup', 'source', '{}', ?1, '{}')",
                params![
                    serde_json::to_string(&crate::protocol::default_layout_settings()).unwrap()
                ],
            )
            .unwrap();
        }
        let cleaned = database
            .list_sessions(10)
            .unwrap()
            .into_iter()
            .find(|session| session.id == "cleaned")
            .unwrap();
        assert_eq!(cleaned.processing_kind.as_deref(), Some("noise-cleanup"));
        assert_eq!(cleaned.clean_cut_of_session_id, None);
        assert_eq!(cleaned.clean_cut_mode, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clean_cut_stays_out_of_the_shared_journal_whose_reconcile_would_delete_a_derived_row() {
        // Decision 12 asked for proof before using the shared file-operation
        // journal with a new kind. The proof: `reconcile_session_file_operations`
        // never reads `kind`, and an entry without a bound identity deletes the
        // `sessions` row it names. A Clean cut re-render publishes over an
        // existing derived session, so an older backend meeting such an entry
        // after a crash would delete that session. Clean cut therefore keeps
        // its render paths on `clean_cut_jobs.render_json` instead.
        use super::*;
        let database = test_database();
        let dir =
            std::env::temp_dir().join(format!("videorc-clean-cut-journal-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let staging = dir.join(".Talk (Clean cut).job.videorc-partial.mp4");
        let output = dir.join("Talk (Clean cut).mp4");
        assert!(
            database
                .begin_session_file_operation("clean-cut", "out-1", &staging, &output)
                .is_err(),
            "this backend refuses the kind outright"
        );

        database
            .create_completed_session(
                &sample_session("source"),
                "2026-10-04T10:00:00Z",
                None,
                Some(60_000),
                None,
            )
            .unwrap();
        std::fs::write(&output, b"published earlier").unwrap();
        {
            let conn = database.lock().unwrap();
            conn.execute(
                "INSERT INTO sessions
                    (id, title, started_at, status, mode, derived_from_session_id, mp4_path,
                     sources_json, layout_json, output_json)
                 VALUES ('out-1', 'Talk (Clean cut)', '2026-10-04T10:00:00Z', 'completed',
                         'record', 'source', ?1, '{}', ?2, '{}')",
                params![
                    output.to_str().unwrap(),
                    serde_json::to_string(&crate::protocol::default_layout_settings()).unwrap()
                ],
            )
            .unwrap();
            // What a crash mid re-render would have left, had Clean cut used
            // the journal: the entry, no bound identity, the old file in place.
            conn.execute(
                "INSERT INTO session_file_operations
                    (id, kind, session_id, staging_path, final_path, created_at)
                 VALUES ('op-1', 'clean-cut', 'out-1', ?1, ?2, '2026-10-04T10:05:00Z')",
                params![staging.to_str().unwrap(), output.to_str().unwrap()],
            )
            .unwrap();
        }
        let summary = database.reconcile_session_file_operations().unwrap();
        assert_eq!(summary.discarded, 1, "{summary:?}");
        assert!(
            database
                .list_sessions(10)
                .unwrap()
                .iter()
                .all(|session| session.id != "out-1"),
            "the derived session is gone: the shared journal is not safe for a replace-in-place publish"
        );
        assert!(
            output.exists(),
            "the file is orphaned, the row that owned it is not"
        );

        // Clean cut's own commit leaves the journal untouched.
        let CleanCutJobCreation::Created(mut job) = database
            .create_clean_cut_job("source", crate::protocol::CleanCutMode::Clean)
            .unwrap()
        else {
            panic!("expected a new job");
        };
        job.job.state = crate::protocol::CleanCutJobState::Validating;
        database.save_clean_cut_job(&job).unwrap();
        assert!(
            database
                .complete_clean_cut_derivative(
                    &job.job.id,
                    "source",
                    "out-2",
                    "Talk (Clean cut)",
                    "Talk",
                    output.to_str().unwrap(),
                    Some(30_000),
                    17,
                )
                .unwrap()
        );
        assert!(
            database
                .pending_session_file_operations()
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clean_cut_render_column_is_added_to_an_older_table_and_invisible_to_older_readers() {
        // The S12 backend created `clean_cut_jobs` without `render_json`; the
        // migration adds it, and a reader that names its columns (as every
        // Videorc backend does) never sees it: downgrade-safe by construction.
        use super::*;
        let database = test_database();
        {
            let conn = database.lock().unwrap();
            conn.execute("ALTER TABLE clean_cut_jobs DROP COLUMN render_json", [])
                .unwrap();
        }
        database.migrate().unwrap();
        {
            let conn = database.lock().unwrap();
            let mut statement = conn.prepare("PRAGMA table_info(clean_cut_jobs)").unwrap();
            let columns: Vec<String> = statement
                .query_map([], |row| row.get::<_, String>(1))
                .unwrap()
                .collect::<std::result::Result<_, _>>()
                .unwrap();
            assert!(columns.iter().any(|column| column == "render_json"));
        }
        database
            .create_completed_session(
                &sample_session("source"),
                "2026-10-04T10:00:00Z",
                None,
                Some(60_000),
                None,
            )
            .unwrap();
        let CleanCutJobCreation::Created(mut job) = database
            .create_clean_cut_job("source", crate::protocol::CleanCutMode::Clean)
            .unwrap()
        else {
            panic!("expected a new job");
        };
        assert!(job.render_json.is_none());
        job.render_json =
            Some(r#"{"version":1,"stagingPath":"a","finalPath":"b","revision":0}"#.to_string());
        database.save_clean_cut_job(&job).unwrap();
        let with_record = database.clean_cut_jobs_with_render_record().unwrap();
        assert_eq!(with_record.len(), 1);
        assert_eq!(with_record[0].render_json, job.render_json);
        // The S12 reader, column for column.
        let conn = database.lock().unwrap();
        let (state, revision): (String, i64) = conn
            .query_row(
                "SELECT id, source_session_id, mode, state, step, progress, source_identity_json,
                        transcript_path, analysis_json, edl_json, edl_revision, output_session_id,
                        error_code, error_message, created_at, updated_at
                 FROM clean_cut_jobs WHERE id = ?1",
                params![job.job.id],
                |row| Ok((row.get(3)?, row.get(10)?)),
            )
            .unwrap();
        assert_eq!((state.as_str(), revision), ("queued", 0));
    }

    #[test]
    fn quality_gate_blocking_follows_fresh_pending_and_running_rows_only() {
        // Plan 119 S15: a clean cut waits while the post-recording quality
        // gate for its source is queued or running, never for a gate that was
        // deferred by a capture (those resume only at the next launch).
        use super::*;
        let database = test_database();
        let path = "/rec/talk.mp4";
        assert!(!database.quality_gate_blocking_for_path(path).unwrap());
        let mut job = RepairJob::pending(
            "gate".into(),
            path.into(),
            &crate::repair::QualityExpectations::default(),
            "t0".into(),
        );
        database.upsert_repair_job(&job).unwrap();
        assert!(
            database.quality_gate_blocking_for_path(path).unwrap(),
            "queued for its idle delay"
        );
        assert!(
            !database
                .quality_gate_blocking_for_path("/rec/other.mp4")
                .unwrap()
        );
        job.mark_running("t1".into());
        database.upsert_repair_job(&job).unwrap();
        assert!(
            database.quality_gate_blocking_for_path(path).unwrap(),
            "at work"
        );
        job.defer(
            "quality check deferred because capture started".into(),
            "t2".into(),
        );
        database.upsert_repair_job(&job).unwrap();
        assert!(
            !database.quality_gate_blocking_for_path(path).unwrap(),
            "a deferred gate must not hold a clean cut for 30 minutes"
        );
        job.fail("done".into(), "t3".into());
        database.upsert_repair_job(&job).unwrap();
        assert!(!database.quality_gate_blocking_for_path(path).unwrap());
    }

    #[test]
    fn startup_requeues_ready_clean_cut_jobs_and_a_reset_bumps_the_revision() {
        use super::*;
        use crate::protocol::{CleanCutJobState, CleanCutMode};
        let database = test_database();
        database
            .create_completed_session(
                &sample_session("source"),
                "2026-10-04T10:00:00Z",
                None,
                Some(60_000),
                None,
            )
            .unwrap();
        let CleanCutJobCreation::Created(mut ready) = database
            .create_clean_cut_job("source", CleanCutMode::Clean)
            .unwrap()
        else {
            panic!("expected a new job");
        };
        ready.job.state = CleanCutJobState::Ready;
        ready.edl_json = Some(r#"{"version":1}"#.to_string());
        database.save_clean_cut_job(&ready).unwrap();
        let CleanCutJobCreation::Created(mut rendering) = database
            .create_clean_cut_job("source", CleanCutMode::Condensed)
            .unwrap()
        else {
            panic!("expected a new job");
        };
        rendering.job.state = CleanCutJobState::Rendering;
        database.save_clean_cut_job(&rendering).unwrap();

        let resumed = database.reconcile_interrupted_clean_cut_jobs().unwrap();
        let mut ids: Vec<&str> = resumed.iter().map(|job| job.id.as_str()).collect();
        ids.sort_unstable();
        let mut expected = vec![ready.job.id.as_str(), rendering.job.id.as_str()];
        expected.sort_unstable();
        assert_eq!(
            ids, expected,
            "ready jobs render by themselves after a restart"
        );
        assert_eq!(
            database
                .clean_cut_job(&ready.job.id)
                .unwrap()
                .unwrap()
                .job
                .state,
            CleanCutJobState::Ready,
            "a ready job keeps its state while it waits"
        );
        assert_eq!(
            database
                .clean_cut_job(&rendering.job.id)
                .unwrap()
                .unwrap()
                .job
                .state,
            CleanCutJobState::Queued
        );

        let reset = database
            .reset_clean_cut_edl(&ready.job.id)
            .unwrap()
            .unwrap();
        assert!(reset.edl_json.is_none() && reset.job.edl_summary.is_none());
        assert_eq!(
            reset.job.edl_revision, 1,
            "a stale updateEdl against the old list is refused"
        );
        assert!(database.reset_clean_cut_edl("nope").unwrap().is_none());
    }

    #[test]
    fn scene_labels_map_presets_and_stream_presets() {
        let mut layout = crate::protocol::default_layout_settings();
        layout.layout_preset = crate::protocol::LayoutPreset::ScreenCamera;
        assert_eq!(
            session_scene_label(&layout, None, None, "recording").as_deref(),
            Some("Screen + Camera")
        );
        layout.layout_preset = crate::protocol::LayoutPreset::SideBySide;
        assert_eq!(
            session_scene_label(&layout, None, None, "recording").as_deref(),
            Some("Side by side")
        );
        // Stream-only sessions prefer the stream preset name.
        assert_eq!(
            session_scene_label(&layout, None, Some("1080p60"), "streaming").as_deref(),
            Some("1080p60")
        );
        // Blank stream presets fall through to the layout label.
        assert_eq!(
            session_scene_label(&layout, None, Some("  "), "streaming").as_deref(),
            Some("Side by side")
        );
    }

    #[test]
    fn scene_labels_say_what_was_recorded_when_a_source_was_off() {
        use crate::protocol::{LayoutPreset, SourceSelection};
        let sources = |screen: bool, window: bool, camera: bool| SourceSelection {
            cameras: Vec::new(),
            screen_id: screen.then(|| "screen:portal:monitor".to_string()),
            window_id: window.then(|| "window:portal:window".to_string()),
            camera_id: camera.then(|| "camera:1".to_string()),
            microphone_id: None,
            test_pattern: false,
        };
        let mut layout = crate::protocol::default_layout_settings();
        layout.layout_preset = LayoutPreset::ScreenCamera;
        let label = |layout: &LayoutSettings, recorded: &SourceSelection| {
            session_scene_label(layout, Some(recorded), None, "recording")
        };
        // ogre: Window source, camera Off, "Screen + Camera" chosen.
        assert_eq!(
            label(&layout, &sources(false, true, false)).as_deref(),
            Some("Screen only")
        );
        assert_eq!(
            label(&layout, &sources(false, false, true)).as_deref(),
            Some("Camera only")
        );
        assert_eq!(
            label(&layout, &sources(true, false, true)).as_deref(),
            Some("Screen + Camera")
        );
        layout.layout_preset = LayoutPreset::SideBySide;
        assert_eq!(
            label(&layout, &sources(true, false, false)).as_deref(),
            Some("Screen only")
        );
        layout.layout_preset = LayoutPreset::VerticalScreenCamera;
        assert_eq!(
            label(&layout, &sources(true, false, false)).as_deref(),
            Some("Vertical · Screen only")
        );
        // Nothing recorded either way: the chosen layout stands.
        layout.layout_preset = LayoutPreset::ScreenCamera;
        assert_eq!(
            label(&layout, &sources(false, false, false)).as_deref(),
            Some("Screen + Camera")
        );
    }

    /// W50 review: a camera and a screen that join a voice take one after the
    /// other, each on its own layout, are both named, in either order.
    #[test]
    fn w50_a_voice_take_joined_by_a_camera_then_a_screen_names_both() {
        use crate::protocol::{LayoutPreset, SourceSelection};
        let voice = SourceSelection {
            cameras: Vec::new(),
            screen_id: None,
            window_id: None,
            camera_id: None,
            microphone_id: Some("microphone:1".to_string()),
            test_pattern: false,
        };
        let camera = SourceSelection {
            camera_id: Some("camera:1".to_string()),
            microphone_id: None,
            ..voice.clone()
        };
        let screen = SourceSelection {
            screen_id: Some("screen:1".to_string()),
            microphone_id: None,
            ..voice.clone()
        };
        let camera_only = (&camera, LayoutPreset::CameraOnly, "Camera only");
        let screen_only = (&screen, LayoutPreset::ScreenOnly, "Screen only");
        let vertical_camera = (
            &camera,
            LayoutPreset::VerticalCameraOnly,
            "Vertical · Camera only",
        );
        let vertical_screen = (&screen, LayoutPreset::VerticalScreenOnly, "");
        for (first, second, both) in [
            (camera_only.clone(), screen_only.clone(), "Screen + Camera"),
            (screen_only.clone(), camera_only.clone(), "Screen + Camera"),
            (
                vertical_camera,
                vertical_screen,
                "Vertical · Screen + Camera",
            ),
            (
                screen_only,
                (&camera, LayoutPreset::DualSplit, ""),
                "Screen + Camera",
            ),
            (
                camera_only,
                (&screen, LayoutPreset::SideBySide, ""),
                "Side by side",
            ),
        ] {
            let database = Database::open_in_memory_for_tests();
            let mut session = sample_session("take");
            session.mode = "record".to_string();
            session.sources = voice.clone();
            database.create_session(&session).unwrap();
            assert_eq!(database.session_joined_at_ms("take").unwrap(), None);
            let join = |(sources, preset, _): (&SourceSelection, LayoutPreset, &str),
                        joined_at_ms| {
                let mut layout = crate::protocol::default_layout_settings();
                layout.layout_preset = preset;
                database
                    .add_joined_session_sources("take", sources, &layout, joined_at_ms)
                    .unwrap();
                let page = database.list_session_items_page(None, 5).unwrap();
                page.items[0].scene_label.clone()
            };
            let named = first.2;
            assert_eq!(join(first, 5_000).as_deref(), Some(named));
            assert_eq!(join(second, 9_000).as_deref(), Some(both));
            assert_eq!(
                database.session_joined_at_ms("take").unwrap(),
                Some(5_000),
                "the first join"
            );
        }
    }

    #[test]
    fn w50_a_take_with_no_camera_and_no_screen_is_a_voice_take() {
        use crate::protocol::{LayoutPreset, SourceSelection};
        let voice = SourceSelection {
            cameras: Vec::new(),
            screen_id: None,
            window_id: None,
            camera_id: None,
            microphone_id: Some("microphone:1".to_string()),
            test_pattern: false,
        };
        let mut layout = crate::protocol::default_layout_settings();
        for preset in [
            LayoutPreset::ScreenCamera,
            LayoutPreset::CameraOnly,
            LayoutPreset::ScreenOnly,
        ] {
            layout.layout_preset = preset;
            assert_eq!(
                session_scene_label(&layout, Some(&voice), None, "record").as_deref(),
                Some(VOICE_ONLY_SCENE_LABEL)
            );
        }
        assert!(session_is_voice_take(Some(&voice), "record"));
        // A stream, a camera, a screen or the test pattern is not one.
        assert!(!session_is_voice_take(Some(&voice), "record+stream"));
        assert!(!session_is_voice_take(None, "record"));
        for other in [
            SourceSelection {
                camera_id: Some("camera:1".to_string()),
                ..voice.clone()
            },
            SourceSelection {
                screen_id: Some("screen:1".to_string()),
                ..voice.clone()
            },
            SourceSelection {
                window_id: Some("window:1".to_string()),
                ..voice.clone()
            },
            SourceSelection {
                test_pattern: true,
                ..voice.clone()
            },
        ] {
            assert!(!session_is_voice_take(Some(&other), "record"), "{other:?}");
        }
    }

    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::compact::Compacted;
    use crate::test_temp_dir::TestTempDir;

    use crate::live_chat::{
        CommentsSendOperation, CommentsSendOperationPhase, DestinationDelivery,
        DestinationDeliveryPhase, LiveChatEventType, LiveChatMessage, LiveChatMessageFragment,
        live_chat_message_id,
    };
    use crate::protocol::{
        CameraCorner, CameraFit, CameraShape, CameraSize, CameraTransformMode, LayoutPreset,
        OutputSettings, PermissionPane, RtmpPreset, RtmpSettings, SideBySideCameraSide,
        SideBySideSplit, VideoPreset, VideoSettings,
    };
    use crate::streaming::{
        PlatformAccountStatus, StreamPlatform, StreamPrivacy, UpsertPlatformAccount,
        default_stream_metadata_draft,
    };
    use rusqlite::trace::{TraceEvent, TraceEventCodes};

    static SESSION_LIST_TRACED_STATEMENTS: AtomicUsize = AtomicUsize::new(0);
    static SESSION_SIZE_WRITEBACK_STATEMENTS: AtomicUsize = AtomicUsize::new(0);

    fn count_session_list_statement(event: TraceEvent<'_>) {
        if let TraceEvent::Stmt(statement, _) = event
            && statement.sql().contains("page_sessions AS")
        {
            SESSION_LIST_TRACED_STATEMENTS.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn count_session_size_writeback_statement(event: TraceEvent<'_>) {
        if let TraceEvent::Stmt(statement, _) = event
            && statement.sql().contains("live_session_sizes")
        {
            SESSION_SIZE_WRITEBACK_STATEMENTS.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn test_database() -> Database {
        let database = Database {
            conn: Arc::new(Mutex::new(Connection::open_in_memory().unwrap())),
            path: PathBuf::from(":memory:"),
            busy: Arc::default(),
        };
        database.migrate().unwrap();
        database
    }

    fn sampled_identity_collision_bytes(middle: u8) -> Vec<u8> {
        let mut bytes = vec![0x31; 192 * 1024];
        bytes[64 * 1024..128 * 1024].fill(middle);
        bytes
    }

    #[test]
    fn object_bound_identity_accepts_only_timestamp_drift_for_the_same_sampled_bytes() {
        let expected_content = SessionFileIdentity {
            len: 42,
            modified_unix_nanos: Some(100),
            sample_sha256: "sample-a".to_string(),
        };
        let expected_object = SessionFileObjectIdentity {
            volume_id: 7,
            file_id: 11,
            created_unix_nanos: Some(300),
        };
        let timestamp_drift = SessionFileBoundIdentity {
            content_identity: SessionFileIdentity {
                modified_unix_nanos: Some(200),
                ..expected_content.clone()
            },
            object_identity: expected_object.clone(),
        };

        assert!(session_file_bound_identity_matches(
            &timestamp_drift,
            &expected_content,
            Some(&expected_object),
        ));
        assert!(!session_file_bound_identity_matches(
            &timestamp_drift,
            &expected_content,
            None,
        ));

        let different_object = SessionFileBoundIdentity {
            object_identity: SessionFileObjectIdentity {
                volume_id: 7,
                file_id: 12,
                created_unix_nanos: Some(300),
            },
            ..timestamp_drift.clone()
        };
        assert!(!session_file_bound_identity_matches(
            &different_object,
            &expected_content,
            Some(&expected_object),
        ));

        let different_sample = SessionFileBoundIdentity {
            content_identity: SessionFileIdentity {
                sample_sha256: "sample-b".to_string(),
                ..timestamp_drift.content_identity
            },
            object_identity: expected_object.clone(),
        };
        assert!(!session_file_bound_identity_matches(
            &different_sample,
            &expected_content,
            Some(&expected_object),
        ));
    }

    fn oauth_account(account_id: &str, token_ref: &str) -> UpsertPlatformAccount {
        UpsertPlatformAccount {
            platform: StreamPlatform::X,
            account_id: account_id.to_string(),
            account_label: account_id.to_string(),
            account_handle: Some(format!("@{account_id}")),
            avatar_url: None,
            scopes: vec!["users.read".to_string()],
            token_secret_ref: Some(token_ref.to_string()),
            refresh_token_secret_ref: Some(format!("{token_ref}:refresh")),
            stream_key_secret_ref: None,
            expires_at: None,
            status: PlatformAccountStatus::Connected,
        }
    }

    /// The guard comes first so it drops after the database (Windows cannot
    /// remove a folder holding an open SQLite file).
    fn file_database() -> (TestTempDir, Database, PathBuf) {
        let directory = TestTempDir::new("storage-test");
        let path = directory.join("videorc.sqlite3");
        // The app's open path, WAL journaling included (plan 191).
        let database = Database::open_file_for_tests(&path);
        (directory, database, path)
    }

    fn create_owned_mp4_staging_directory(
        parent: &Path,
        label: &str,
        bytes: Option<&[u8]>,
    ) -> (PathBuf, PathBuf, PathBuf, SessionFileObjectIdentity) {
        let directory = parent.join(format!(".{label}.partial"));
        let output = directory.join("export.mp4");
        let cleanup = parent.join(format!(".{label}.cleanup"));
        std::fs::create_dir(&directory).unwrap();
        let directory_identity = capture_session_directory_object_identity(&directory)
            .unwrap()
            .unwrap();
        if let Some(bytes) = bytes {
            std::fs::write(&output, bytes).unwrap();
        }
        (directory, output, cleanup, directory_identity)
    }

    struct CommittedMp4RecoveryFixture {
        output: PathBuf,
        mp4: PathBuf,
        recovery: PathBuf,
    }

    fn create_committed_mp4_recovery_fixture(
        database: &Database,
        directory: &Path,
        session_id: &str,
    ) -> CommittedMp4RecoveryFixture {
        let output = directory.join(format!("{session_id}.mkv"));
        let staging = directory.join(format!(".{session_id}.partial.mp4"));
        let mp4 = directory.join(format!("{session_id}.mp4"));
        std::fs::write(&output, b"authoritative mkv").unwrap();
        std::fs::write(&mp4, b"owned mp4").unwrap();
        let output_ownership = capture_session_file_bound_identity(&output)
            .unwrap()
            .unwrap();
        let mut session = sample_session(session_id);
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        database
            .finish_session(
                session_id,
                "completed",
                Some("2026-07-12T12:00:00Z".to_string()),
                Some(mp4.display().to_string()),
                Some(9_876),
            )
            .unwrap();
        let diagnostics = crate::diagnostics::starting_diagnostics(session_id, 30, "record");
        let intent = SessionFinalization::new(
            session_id,
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            Some(output_ownership.content_identity),
            Some(staging.display().to_string()),
            capture_session_file_identity(&mp4).unwrap(),
            true,
        )
        .with_output_file_object_identity(output_ownership.object_identity);
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();
        CommittedMp4RecoveryFixture {
            output,
            mp4,
            recovery,
        }
    }

    fn assert_file_object_identity_survives_write_and_rename() {
        let directory = std::env::temp_dir().join(format!("videorc-object-id-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let staging = directory.join("staging.partial");
        let published = directory.join("published.mp4");
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&staging)
            .unwrap();
        let before = capture_session_file_object_identity_from_file(&file, &staging).unwrap();
        file.write_all(b"content written after identity binding")
            .unwrap();
        file.sync_all().unwrap();
        drop(file);
        crate::session_ops::rename_session_file_no_replace(&staging, &published).unwrap();

        assert_eq!(
            capture_session_file_object_identity(&published).unwrap(),
            Some(before)
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unix_file_object_identity_survives_write_and_rename() {
        assert_file_object_identity_survives_write_and_rename();
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_file_object_identity_survives_write_and_rename() {
        assert_file_object_identity_survives_write_and_rename();
    }

    fn temp_screen_image(name: &str) -> (TestTempDir, PathBuf) {
        let dir = TestTempDir::new("test");
        let path = dir.join(name);
        std::fs::write(&path, b"not a real image").unwrap();
        (dir, path)
    }

    fn import_stub_screen(database: &Database, name: &str) -> StreamScreen {
        let (_dir, path) = temp_screen_image(name);
        database
            .import_screen_image_with_optimizer(path.to_str().unwrap(), |_, destination| {
                std::fs::write(destination, b"optimized").unwrap();
                Ok(())
            })
            .unwrap()
    }

    #[test]
    fn a_poisoned_connection_lock_recovers_instead_of_failing_forever() {
        let database = Database::open_in_memory_for_tests();
        let poisoner = database.clone();
        let panicked = std::thread::spawn(move || {
            let _guard = poisoner.lock().expect("fresh lock");
            panic!("a panic while holding the SQLite connection");
        })
        .join();
        assert!(panicked.is_err());

        // The next caller gets the connection back; chat persistence and the
        // session rows must not stay broken for the rest of the process.
        let guard = database.lock().expect("the lock recovers after a panic");
        let one: i64 = guard.query_row("SELECT 1", [], |row| row.get(0)).unwrap();
        assert_eq!(one, 1);
        drop(guard);
        // Recovered once: later callers neither see the poison nor warn again.
        assert!(!database.conn.is_poisoned());
        database
            .create_session(&sample_session("after-panic"))
            .unwrap();
    }

    #[test]
    fn performance_check_sessions_are_hidden_then_taken_without_touching_captures() {
        let database = Database::open_in_memory_for_tests();
        database.create_session(&sample_session("capture")).unwrap();
        database
            .create_session(&sample_session("benchmark"))
            .unwrap();
        database
            .mark_session_performance_check("benchmark")
            .unwrap();
        database
            .add_session_log("benchmark", HealthLevel::Info, "code", "message", None)
            .unwrap();

        let page = database.list_session_items_page(None, 20).unwrap();
        let ids: Vec<_> = page.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["capture"]);

        let paths = database.take_performance_check_sessions().unwrap();
        assert_eq!(paths, vec!["/tmp/videorc-test.mkv".to_string()]);
        assert!(
            database
                .take_performance_check_sessions()
                .unwrap()
                .is_empty()
        );
        let page = database.list_session_items_page(None, 20).unwrap();
        assert_eq!(page.items.len(), 1, "the user's capture must survive");
    }

    fn sample_cohost_report(
        session_id: &str,
        started_at: &str,
        ended_at: &str,
    ) -> CohostSessionReport {
        use crate::protocol::{
            COHOST_SESSION_REPORT_VERSION, CohostReportQuestion, CohostReportQuestionOutcome,
        };
        CohostSessionReport {
            version: COHOST_SESSION_REPORT_VERSION,
            session_id: session_id.to_string(),
            started_at: started_at.to_string(),
            ended_at: ended_at.to_string(),
            segments: 1,
            posts: Vec::new(),
            said: Vec::new(),
            community: None,
            stream_title: Some("Rust night".to_string()),
            messages_seen: 10,
            shown_on_stream: 1,
            questions: crate::protocol::CohostReportQuestions {
                total: 2,
                marked_answered: 1,
                items: vec![
                    CohostReportQuestion {
                        id: "q_1".to_string(),
                        text: "What keyboard is that?".to_string(),
                        askers: vec!["Viewer 0".to_string()],
                        platforms: vec![StreamPlatform::Twitch],
                        priority: crate::cohost::CohostPriority::High,
                        first_seen_at: started_at.to_string(),
                        outcome: CohostReportQuestionOutcome::Open,
                    },
                    CohostReportQuestion {
                        id: "q_2".to_string(),
                        text: "Which editor?".to_string(),
                        askers: Vec::new(),
                        platforms: Vec::new(),
                        priority: crate::cohost::CohostPriority::Normal,
                        first_seen_at: started_at.to_string(),
                        outcome: CohostReportQuestionOutcome::MarkedAnswered,
                    },
                ],
                ..crate::protocol::CohostReportQuestions::default()
            },
            flags: crate::protocol::CohostReportFlags::default(),
            promises: crate::protocol::CohostReportPromises {
                heard: 1,
                open: vec![crate::protocol::CohostReportOpenPromise {
                    text: "Giveaway at 100 viewers".to_string(),
                    first_seen_at: started_at.to_string(),
                }],
                ..crate::protocol::CohostReportPromises::default()
            },
            greetings: crate::protocol::CohostReportGreetings {
                first_timers: 3,
                manual: 1,
                ..crate::protocol::CohostReportGreetings::default()
            },
            alerts: Vec::new(),
            recap: crate::protocol::CohostReportRecap::default(),
            commands: None,
        }
    }

    #[test]
    fn cohost_reports_merge_on_the_same_session_and_follow_deletes() {
        use crate::protocol::CohostReportQuestionOutcome;
        let database = test_database();
        database.create_session(&sample_session("s-1")).unwrap();
        database.create_session(&sample_session("s-2")).unwrap();
        assert_eq!(database.get_cohost_report("s-1").unwrap(), None);

        let first = sample_cohost_report("s-1", "2026-10-04T10:00:00Z", "2026-10-04T10:30:00Z");
        assert!(database.upsert_cohost_report(&first).unwrap());
        assert_eq!(
            database.get_cohost_report("s-1").unwrap(),
            Some(first.clone())
        );
        assert_eq!(database.get_cohost_report("s-2").unwrap(), None);

        // Buddy came back mid-stream: the second report folds into the first.
        let mut second =
            sample_cohost_report("s-1", "2026-10-04T10:31:00Z", "2026-10-04T11:00:00Z");
        second.questions.total = 1;
        second.questions.marked_answered = 0;
        second.questions.replied = 1;
        second.questions.items.truncate(1);
        second.questions.items[0].outcome = CohostReportQuestionOutcome::Replied;
        second.promises.open = vec![crate::protocol::CohostReportOpenPromise {
            text: "Raid someone after".to_string(),
            first_seen_at: "2026-10-04T10:40:00Z".to_string(),
        }];
        second.flags.raised = 1;
        second.flags.by_kind = vec![crate::protocol::CohostReportFlagKindCount {
            kind: crate::cohost::CohostFlagKind::Spam,
            count: 1,
        }];
        assert!(database.upsert_cohost_report(&second).unwrap());

        let merged = database.get_cohost_report("s-1").unwrap().unwrap();
        assert_eq!(merged.version, 1);
        assert_eq!(merged.segments, 2);
        assert_eq!(merged.started_at, "2026-10-04T10:00:00Z");
        assert_eq!(merged.ended_at, "2026-10-04T11:00:00Z");
        assert_eq!(merged.messages_seen, 20);
        assert_eq!(merged.questions.total, 3);
        assert_eq!(merged.questions.marked_answered, 1);
        assert_eq!(merged.questions.replied, 1);
        assert_eq!(merged.questions.items.len(), 2);
        assert_eq!(
            merged.questions.items[0].outcome,
            CohostReportQuestionOutcome::Replied,
            "the later outcome wins"
        );
        assert_eq!(
            merged.questions.items[1].outcome,
            CohostReportQuestionOutcome::MarkedAnswered
        );
        assert_eq!(merged.promises.heard, 2);
        assert_eq!(merged.promises.open.len(), 2);
        assert_eq!(merged.flags.raised, 1);
        assert_eq!(merged.flags.by_kind.len(), 1);
        assert_eq!(merged.greetings.first_timers, 6);

        // Deleting the session takes its report with it.
        database
            .lock()
            .unwrap()
            .execute("DELETE FROM sessions WHERE id = 's-1'", [])
            .unwrap();
        assert_eq!(database.get_cohost_report("s-1").unwrap(), None);
        let rows: i64 = database
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM cohost_reports", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }

    /// Plan 192 D7: skip counts fold into the session's report as they
    /// happen, add up, and survive the stop-time report's merge.
    #[test]
    fn greeting_skips_fold_into_the_session_report_as_they_happen() {
        use crate::protocol::CohostReportGreetingsSkipped;
        let database = test_database();
        database.create_session(&sample_session("s-1")).unwrap();
        let at = "2026-10-04T10:00:00Z";
        assert!(
            database
                .append_cohost_report_greeting_skips(
                    "s-1",
                    CohostReportGreetingsSkipped {
                        held: 2,
                        ..CohostReportGreetingsSkipped::default()
                    },
                    at,
                )
                .unwrap()
        );
        assert!(
            database
                .append_cohost_report_greeting_skips(
                    "s-1",
                    CohostReportGreetingsSkipped {
                        held: 1,
                        no_line: 1,
                        ..CohostReportGreetingsSkipped::default()
                    },
                    at,
                )
                .unwrap()
        );
        let report = database.get_cohost_report("s-1").unwrap().unwrap();
        let expected = CohostReportGreetingsSkipped {
            held: 3,
            no_line: 1,
            ..CohostReportGreetingsSkipped::default()
        };
        assert_eq!(report.greetings.skipped, Some(expected));
        assert_eq!(report.segments, 0);
        // The stop-time report folds in without clobbering them.
        let stop = sample_cohost_report("s-1", "2026-10-04T10:00:00Z", "2026-10-04T10:30:00Z");
        assert!(database.upsert_cohost_report(&stop).unwrap());
        let merged = database.get_cohost_report("s-1").unwrap().unwrap();
        assert_eq!(merged.greetings.skipped, Some(expected));
        assert_eq!(merged.greetings.first_timers, 3);
        assert_eq!(merged.segments, 1);
        // Empty counts write nothing, and a missing session is skipped.
        assert!(
            database
                .append_cohost_report_greeting_skips(
                    "nope",
                    CohostReportGreetingsSkipped::default(),
                    at
                )
                .unwrap()
        );
        assert_eq!(database.get_cohost_report("nope").unwrap(), None);
        assert!(
            !database
                .append_cohost_report_greeting_skips("nope", expected, at)
                .unwrap()
        );
    }

    /// Plan 211 D11: lines Buddy said in its bubble fold into the session's
    /// report as they show, oldest first, capped at 200 (the oldest go),
    /// kept once per id, survive the stop-time merge, and a report saved
    /// without `said` reads and writes unchanged.
    #[test]
    fn said_lines_fold_into_the_session_report_as_they_show_and_cap_at_two_hundred() {
        use crate::protocol::{COHOST_REPORT_SAID_CAP, CohostReportPostSource, CohostReportSaid};
        let database = test_database();
        database.create_session(&sample_session("s-1")).unwrap();
        let said = |n: usize| CohostReportSaid {
            id: format!("utt-{n}"),
            at: format!("2026-10-04T10:{:02}:{:02}Z", n / 60, n % 60),
            trigger: crate::cohost::CohostUtteranceTriggerKind::Greeting,
            text: format!("Welcome, Fan{n}!"),
            source: n.is_multiple_of(2).then_some(CohostReportPostSource::Line),
        };
        for n in 0..=COHOST_REPORT_SAID_CAP {
            assert!(database.append_cohost_report_said("s-1", said(n)).unwrap());
        }
        let report = database.get_cohost_report("s-1").unwrap().unwrap();
        assert_eq!(report.said.len(), COHOST_REPORT_SAID_CAP);
        assert_eq!(report.said[0].id, "utt-1", "the oldest went");
        assert_eq!(
            report.said.last().unwrap().id,
            format!("utt-{COHOST_REPORT_SAID_CAP}")
        );
        assert_eq!(report.said[1].source, Some(CohostReportPostSource::Line));
        assert_eq!(report.segments, 0);
        assert!(report.posts.is_empty(), "a said line is not a post");
        // The same line twice is kept once.
        assert!(
            database
                .append_cohost_report_said("s-1", said(COHOST_REPORT_SAID_CAP))
                .unwrap()
        );
        assert_eq!(
            database
                .get_cohost_report("s-1")
                .unwrap()
                .unwrap()
                .said
                .len(),
            COHOST_REPORT_SAID_CAP
        );
        // The stop-time report folds in without clobbering them.
        let stop = sample_cohost_report("s-1", "2026-10-04T10:00:00Z", "2026-10-04T10:30:00Z");
        assert!(database.upsert_cohost_report(&stop).unwrap());
        let merged = database.get_cohost_report("s-1").unwrap().unwrap();
        assert_eq!(merged.said.len(), COHOST_REPORT_SAID_CAP);
        assert_eq!(merged.said[0].id, "utt-1");
        assert_eq!(merged.segments, 1);
        // A report saved before `said` reads unchanged and writes no `said`.
        let stored = serde_json::to_value(&stop).unwrap();
        assert!(stored.get("said").is_none(), "empty is omitted");
        let read = CohostSessionReport::from_stored_json(&stored.to_string()).unwrap();
        assert!(read.said.is_empty());
        assert_eq!(serde_json::to_value(&read).unwrap(), stored);
        // A missing session is skipped, not an error.
        assert!(!database.append_cohost_report_said("nope", said(1)).unwrap());
        assert_eq!(database.get_cohost_report("nope").unwrap(), None);
    }

    #[test]
    fn cohost_report_for_a_missing_session_is_skipped_not_an_error() {
        let database = test_database();
        let report = sample_cohost_report("nope", "2026-10-04T10:00:00Z", "2026-10-04T10:30:00Z");
        assert!(!database.upsert_cohost_report(&report).unwrap());
        assert_eq!(database.get_cohost_report("nope").unwrap(), None);
        assert_eq!(database.latest_cohost_report_session_id().unwrap(), None);
    }

    #[test]
    fn cohost_report_in_an_unknown_version_reads_as_unavailable_and_is_replaced() {
        let database = test_database();
        database.create_session(&sample_session("s-1")).unwrap();
        database
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO cohost_reports (session_id, version, report_json, updated_at)
                 VALUES ('s-1', 99, '{\"version\":99,\"sessionId\":\"s-1\",\"startedAt\":\"t\",\"endedAt\":\"t\"}', 't')",
                [],
            )
            .unwrap();
        assert_eq!(database.get_cohost_report("s-1").unwrap(), None);
        // The newest-report lookup still finds the row; the reader says None.
        assert_eq!(
            database.latest_cohost_report_session_id().unwrap(),
            Some("s-1".to_string())
        );

        let report = sample_cohost_report("s-1", "2026-10-04T10:00:00Z", "2026-10-04T10:30:00Z");
        assert!(database.upsert_cohost_report(&report).unwrap());
        let read = database.get_cohost_report("s-1").unwrap().unwrap();
        assert_eq!(
            read.segments, 1,
            "an unreadable report is replaced, not merged"
        );
        assert_eq!(read, report);
    }

    #[test]
    fn latest_cohost_report_prefers_a_report_then_the_newest_streamed_session() {
        let database = test_database();
        for (id, mode, started_at) in [
            ("old-stream", "record+stream", "2026-01-01T00:00:00Z"),
            ("mid-stream", "stream", "2026-02-01T00:00:00Z"),
            ("new-record", "record", "2026-03-01T00:00:00Z"),
        ] {
            database
                .create_session(&NewSession {
                    mode: mode.to_string(),
                    started_at: started_at.to_string(),
                    ..sample_session(id)
                })
                .unwrap();
        }
        assert_eq!(database.latest_cohost_report_session_id().unwrap(), None);
        assert_eq!(
            database.latest_streamed_session_id().unwrap(),
            Some("mid-stream".to_string()),
            "a recording that never streamed is not the newest stream"
        );

        let report =
            sample_cohost_report("old-stream", "2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z");
        assert!(database.upsert_cohost_report(&report).unwrap());
        assert_eq!(
            database.latest_cohost_report_session_id().unwrap(),
            Some("old-stream".to_string())
        );
        assert_eq!(
            database.session_timing("mid-stream").unwrap(),
            Some(SessionTiming {
                started_at: "2026-02-01T00:00:00Z".to_string(),
                duration_ms: None,
            })
        );
        assert_eq!(database.session_timing("missing").unwrap(), None);
    }

    #[test]
    fn live_chat_message_counts_by_platform_group_every_kept_row() {
        let database = test_database();
        database.create_session(&sample_session("s-1")).unwrap();
        assert!(
            database
                .live_chat_message_counts_by_platform("s-1")
                .unwrap()
                .is_empty()
        );
        database
            .save_live_chat_message(&sample_live_chat_message("s-1", 1))
            .unwrap();
        database
            .save_live_chat_message(&sample_live_chat_message("s-1", 2))
            .unwrap();
        let mut twitch = sample_live_chat_message("s-1", 3);
        twitch.platform = StreamPlatform::Twitch;
        twitch.target_id = Some("target-twitch".to_string());
        twitch.id = live_chat_message_id(
            "s-1",
            StreamPlatform::Twitch,
            Some("target-twitch"),
            &twitch.provider_message_id,
        );
        database.save_live_chat_message(&twitch).unwrap();

        assert_eq!(
            database
                .live_chat_message_counts_by_platform("s-1")
                .unwrap(),
            vec![
                CohostReportChatPlatformCount {
                    platform: StreamPlatform::Youtube,
                    messages: 2,
                },
                CohostReportChatPlatformCount {
                    platform: StreamPlatform::Twitch,
                    messages: 1,
                },
            ]
        );
    }

    #[test]
    fn clip_marks_persist_per_session_in_file_time_order_and_follow_deletes() {
        use crate::protocol::{ClipMark, ClipMarkSource};
        let database = test_database();
        database.create_session(&sample_session("s-1")).unwrap();
        database.create_session(&sample_session("s-2")).unwrap();
        let mark = |id: &str, session_id: &str, at_seconds: f64, source: ClipMarkSource| ClipMark {
            id: id.to_string(),
            session_id: session_id.to_string(),
            at_seconds,
            source,
            phrase: (source == ClipMarkSource::Voice).then(|| "clip that".to_string()),
            created_at: "2026-09-27T10:00:00Z".to_string(),
            lookback_seconds: None,
        };
        database
            .insert_clip_mark(&mark("m-2", "s-1", 754.2, ClipMarkSource::Manual))
            .unwrap();
        database
            .insert_clip_mark(&mark("m-1", "s-1", 61.5, ClipMarkSource::Voice))
            .unwrap();
        database
            .insert_clip_mark(&mark("m-3", "s-2", 5.0, ClipMarkSource::Voice))
            .unwrap();
        // Plan 199 D8: a 1-min press keeps its length.
        database
            .insert_clip_mark(&ClipMark {
                lookback_seconds: Some(60),
                ..mark("m-5", "s-1", 900.0, ClipMarkSource::Manual)
            })
            .unwrap();

        let marks = database.list_clip_marks("s-1").unwrap();
        assert_eq!(
            marks
                .iter()
                .map(|mark| mark.id.as_str())
                .collect::<Vec<_>>(),
            vec!["m-1", "m-2", "m-5"]
        );
        assert_eq!(marks[0].source, ClipMarkSource::Voice);
        assert_eq!(marks[0].phrase.as_deref(), Some("clip that"));
        assert_eq!(marks[1].source, ClipMarkSource::Manual);
        assert_eq!(marks[1].phrase, None);
        // A NULL length (every mark made before plan 199) reads as None.
        assert_eq!(marks[0].lookback_seconds, None);
        assert_eq!(marks[1].lookback_seconds, None);
        assert_eq!(marks[2].lookback_seconds, Some(60));
        assert!(database.list_clip_marks("missing").unwrap().is_empty());

        // A mark needs its session row; deleting the session takes its marks.
        assert!(
            database
                .insert_clip_mark(&mark("m-4", "nope", 1.0, ClipMarkSource::Manual))
                .is_err()
        );
        database
            .lock()
            .unwrap()
            .execute("DELETE FROM sessions WHERE id = 's-2'", [])
            .unwrap();
        assert!(database.list_clip_marks("s-2").unwrap().is_empty());
    }

    fn reserved(
        slug: &str,
        path: impl AsRef<std::path::Path>,
    ) -> crate::source_iso::SourceIsoReservation {
        use crate::source_iso::RecordingRole;
        let role = match slug {
            "screen" => RecordingRole::Screen,
            _ => RecordingRole::Camera,
        };
        crate::source_iso::SourceIsoReservation {
            file: role.into(),
            label: None,
            path: path.as_ref().to_path_buf(),
        }
    }

    #[test]
    fn source_iso_sibling_rows_copy_the_take_and_list_their_role() {
        // Plan 157: the ISO rows are born beside the Combined row, inherit its
        // sources/layout/output, and the page query surfaces take + role so
        // the Library can group the three files.
        let database = test_database();
        database.create_session(&sample_session("take-1")).unwrap();
        database
            .set_session_take_role("take-1", "take-1", "combined")
            .unwrap();
        database
            .create_source_iso_session(
                "take-1",
                "take-1-screen",
                "screen",
                "Screen",
                "/tmp/videorc-test-screen.mkv",
                "2026-05-31T00:10:00Z",
                Some(600_000),
                "completed",
                "finalizing",
                None,
            )
            .unwrap();
        database
            .create_source_iso_session(
                "take-1",
                "take-1-camera",
                "camera",
                "Camera",
                "/tmp/videorc-test-camera.mkv",
                "2026-05-31T00:10:00Z",
                Some(600_000),
                "failed",
                "failed",
                Some("muxer exited 1"),
            )
            .unwrap();
        assert!(
            database
                .create_source_iso_session(
                    "missing",
                    "missing-screen",
                    "screen",
                    "Screen",
                    "/tmp/none.mkv",
                    "2026-05-31T00:10:00Z",
                    None,
                    "completed",
                    "finalizing",
                    None,
                )
                .is_err(),
            "an ISO row without its Combined row is a bug, not a silent orphan"
        );

        let page = database.list_session_items_page(None, 10).unwrap();
        assert_eq!(page.items.len(), 3);
        let by_id = |id: &str| {
            page.items
                .iter()
                .find(|item| item.id == id)
                .unwrap_or_else(|| panic!("{id} must list"))
        };
        let combined = by_id("take-1");
        assert_eq!(combined.take_id.as_deref(), Some("take-1"));
        assert_eq!(combined.recording_role.as_deref(), Some("combined"));
        let screen = by_id("take-1-screen");
        assert_eq!(screen.take_id.as_deref(), Some("take-1"));
        assert_eq!(screen.recording_role.as_deref(), Some("screen"));
        assert_eq!(screen.title, "Test session: Screen");
        assert_eq!(screen.mode, combined.mode);
        assert_eq!(screen.started_at, combined.started_at);
        assert_eq!(screen.ended_at.as_deref(), Some("2026-05-31T00:10:00Z"));
        assert_eq!(screen.duration_ms, Some(600_000));
        assert_eq!(
            screen.output_path.as_deref(),
            Some("/tmp/videorc-test-screen.mkv")
        );
        assert_eq!(screen.container.as_deref(), Some("mkv"));
        assert_eq!(screen.status, "completed");
        let camera = by_id("take-1-camera");
        assert_eq!(camera.recording_role.as_deref(), Some("camera"));
        assert_eq!(camera.status, "failed");
        assert_eq!(camera.finalization_error.as_deref(), Some("muxer exited 1"));
        assert!(
            database
                .session_chat_totals("take-1-screen")
                .unwrap()
                .is_some(),
            "every row owns a chat-totals record"
        );
    }

    /// Plan 279 M7: two Camera files of one take, told apart by their label.
    #[test]
    fn every_camera_file_of_a_take_is_listed_recovered_and_cleaned_up() {
        use crate::source_iso::SourceIsoPlan;
        let database = Database::open_in_memory_for_tests();
        let folder = std::env::temp_dir().join(format!("videorc-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        let combined = folder.join("show.mkv");
        let rows = |database: &Database| {
            let mut rows: Vec<_> = database
                .list_session_items_page(None, 10)
                .unwrap()
                .items
                .into_iter()
                .map(|row| (row.id, row.title, row.recording_role, row.source_label))
                .collect();
            rows.sort();
            rows
        };
        let files = SourceIsoPlan::of_cameras(true, &["Face", "Desk"]).reservations(&combined);
        database.create_session(&sample_session("take")).unwrap();
        database
            .reserve_source_iso_sessions("take", &files)
            .unwrap();
        let row = |id: &str, title: &str, role: &str, label: Option<&str>| {
            let own = |text: &str| text.to_string();
            (own(id), own(title), Some(own(role)), label.map(own))
        };
        assert_eq!(
            rows(&database),
            [
                row("take", "Test session", "combined", None),
                row("take-camera", "Test session: Face", "camera", Some("Face")),
                row(
                    "take-camera-2",
                    "Test session: Desk",
                    "camera",
                    Some("Desk")
                ),
                row("take-screen", "Test session: Screen", "screen", None),
            ]
        );
        // One without an encoder leaves; the others stay.
        database
            .drop_refused_source_iso_session("take-camera-2")
            .unwrap();
        assert_eq!(rows(&database).len(), 3);
        // A start that fails takes every reservation along.
        database
            .fail_uncommitted_source_iso_sessions("take")
            .unwrap();
        assert_eq!(rows(&database).len(), 1);

        // A crash in the middle of a take keeps what each camera recorded.
        database.create_session(&sample_session("lost")).unwrap();
        database
            .reserve_source_iso_sessions("lost", &files)
            .unwrap();
        for file in &files {
            let id = file.file.session_id("lost");
            let capture = folder.join(format!("{id}.mkv"));
            std::fs::write(&capture, id.as_bytes()).unwrap();
            database.set_source_iso_capture_path(&id, &capture).unwrap();
            database.bind_source_iso_capture(&id, &capture).unwrap();
        }
        database
            .fail_uncommitted_source_iso_sessions("lost")
            .unwrap();
        for file in &files {
            let id = file.file.session_id("lost");
            let owned = database.source_iso_recovery_ownership(&id).unwrap();
            assert!(owned.flatten().is_some(), "{id}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_take_refused_before_any_iso_media_leaves_one_ordinary_failed_row() {
        // Release test 146, plan 0003: a Separate source take refused before
        // its writers opened listed three failed rows ("combined take" plus
        // two red "MP4 failed" with no file). Role reservations that never
        // bound a capture go away; the Combined row is an ordinary refused
        // start again.
        let database = Database::open_in_memory_for_tests();
        database
            .create_session(&sample_session("take-refused"))
            .unwrap();
        database
            .reserve_source_iso_sessions(
                "take-refused",
                &[
                    reserved("screen", "/tmp/take-refused-screen.mkv"),
                    reserved("camera", "/tmp/take-refused-camera.mkv"),
                ],
            )
            .unwrap();
        database
            .fail_uncommitted_source_iso_sessions("take-refused")
            .unwrap();
        let page = database.list_session_items_page(None, 10).unwrap();
        assert_eq!(
            page.items
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec!["take-refused"]
        );
        assert_eq!(page.items[0].take_id, None);
        assert_eq!(page.items[0].recording_role, None);
        assert!(
            database
                .session_chat_totals("take-refused-screen")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_take_failed_after_an_iso_capture_opened_keeps_that_row_for_recovery() {
        let dir = std::env::temp_dir().join(format!("videorc-iso-bound-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let database = Database::open_file_for_tests(&dir.join("take.sqlite3"));
        database
            .create_session(&sample_session("take-bound"))
            .unwrap();
        database
            .reserve_source_iso_sessions(
                "take-bound",
                &[
                    reserved("screen", dir.join("screen.mkv")),
                    reserved("camera", dir.join("camera.mkv")),
                ],
            )
            .unwrap();
        let capture = dir.join("screen.mkv");
        std::fs::write(&capture, b"partial").unwrap();
        database
            .set_source_iso_capture_path("take-bound-screen", &capture)
            .unwrap();
        database
            .fail_uncommitted_source_iso_sessions("take-bound")
            .unwrap();
        let page = database.list_session_items_page(None, 10).unwrap();
        let mut ids = page
            .items
            .iter()
            .map(|row| row.id.clone())
            .collect::<Vec<_>>();
        ids.sort();
        assert_eq!(ids, vec!["take-bound", "take-bound-screen"]);
        let screen = page
            .items
            .iter()
            .find(|row| row.id == "take-bound-screen")
            .unwrap();
        assert_eq!(screen.status, "failed");
        assert_eq!(screen.take_id.as_deref(), Some("take-bound"));
        let combined = page
            .items
            .iter()
            .find(|row| row.id == "take-bound")
            .unwrap();
        assert_eq!(combined.recording_role.as_deref(), Some("combined"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn source_iso_reservations_survive_restart_and_reconcile_once() {
        let dir = TestTempDir::new("iso-restart");
        let path = dir.join("take.sqlite3");
        {
            let database = Database::open_file_for_tests(&path);
            database
                .create_session(&sample_session("take-restart"))
                .unwrap();
            database
                .reserve_source_iso_sessions(
                    "take-restart",
                    &[
                        reserved("screen", dir.join("screen.mkv")),
                        reserved("camera", dir.join("camera.mkv")),
                    ],
                )
                .unwrap();
            assert_eq!(
                database
                    .list_session_items_page(None, 10)
                    .unwrap()
                    .items
                    .len(),
                3
            );
        }
        let database = Database::open_file_for_tests(&path);
        assert_eq!(database.reconcile_orphaned_sessions().unwrap(), 3);
        assert_eq!(database.reconcile_orphaned_sessions().unwrap(), 0);
        let page = database.list_session_items_page(None, 10).unwrap();
        for row in &page.items {
            assert_eq!(row.take_id.as_deref(), Some("take-restart"));
            if row.recording_role.as_deref() != Some("combined") {
                assert_eq!(
                    row.finalization_state,
                    Some(crate::protocol::RecordingFinalizationState::Failed)
                );
                assert!(
                    row.finalization_error
                        .as_deref()
                        .unwrap()
                        .contains("interrupted")
                );
            }
        }
        assert!(
            database.sessions_pending_finalization().unwrap().is_empty(),
            "interrupted captures must not silently export as success"
        );
    }

    #[test]
    fn source_iso_publication_recovery_preserves_identity_and_refuses_replacements() {
        for (after_publish, already_failed) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let dir = std::env::temp_dir().join(format!("videorc-iso-publish-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let private = dir.join(".videorc-iso-owned");
            std::fs::create_dir(&private).unwrap();
            let capture = private.join("screen.mkv");
            let public = dir.join("screen.mkv");
            let database = Database::open_file_for_tests(&dir.join("test.sqlite"));
            database
                .create_session(&sample_session("take-publish"))
                .unwrap();
            database
                .reserve_source_iso_sessions("take-publish", &[reserved("screen", &public)])
                .unwrap();
            assert!(
                database
                    .session_recording_path("take-publish-screen")
                    .unwrap()
                    .is_none()
            );
            database
                .set_source_iso_capture_path("take-publish-screen", &capture)
                .unwrap();
            std::fs::write(&capture, b"owned growing capture").unwrap();
            if after_publish {
                database
                    .bind_source_iso_capture("take-publish-screen", &capture)
                    .unwrap();
                let identity = capture_session_file_bound_identity(&capture)
                    .unwrap()
                    .unwrap();
                crate::session_ops::publish_identity_bound_session_file(
                    &capture, &public, &identity,
                )
                .unwrap();
                // Crash immediately after rename, before the row's path update.
                if already_failed {
                    database.lock().unwrap().execute_batch("CREATE TRIGGER reject_iso_path BEFORE UPDATE OF output_path ON sessions BEGIN SELECT RAISE(ABORT, 'injected post-publication write failure'); END;").unwrap();
                    assert!(
                        database
                            .set_source_iso_capture_path("take-publish-screen", &public)
                            .is_err()
                    );
                    database
                        .lock()
                        .unwrap()
                        .execute_batch("DROP TRIGGER reject_iso_path;")
                        .unwrap();
                }
            }
            if already_failed {
                database
                    .fail_uncommitted_source_iso_sessions("take-publish")
                    .unwrap();
            }
            drop(database);
            let database = Database::open_file_for_tests(&dir.join("test.sqlite"));
            database.reconcile_orphaned_sessions().unwrap();
            assert_eq!(database.reconcile_orphaned_sessions().unwrap(), 0);
            let recovered = if after_publish { &public } else { &capture };
            assert_eq!(
                database
                    .session_recording_path("take-publish-screen")
                    .unwrap()
                    .as_deref(),
                Some(recovered.to_str().unwrap())
            );
            database
                .verify_source_iso_capture_ownership("take-publish-screen", recovered)
                .unwrap();
            if !already_failed {
                // Plan 200 C6: owned partial media is offered for Export MP4.
                let status: String = database
                    .lock()
                    .unwrap()
                    .query_row(
                        "SELECT status FROM sessions WHERE id = 'take-publish-screen'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(status, "completed");
            }
            std::fs::rename(recovered, dir.join("original.mkv")).unwrap();
            std::fs::write(recovered, b"foreign replacement").unwrap();
            assert!(
                database
                    .verify_source_iso_capture_ownership("take-publish-screen", recovered)
                    .is_err()
            );
            assert!(
                database
                    .prepare_session_deletions(&["take-publish-screen".into()])
                    .is_err()
            );
            database.reconcile_orphaned_sessions().unwrap();
            assert!(
                database
                    .verify_source_iso_capture_ownership("take-publish-screen", recovered)
                    .is_err()
            );
            assert_eq!(std::fs::read(recovered).unwrap(), b"foreign replacement");
            drop(database);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn source_iso_reservation_transaction_rolls_back_on_duplicate_role() {
        let database = test_database();
        database
            .create_session(&sample_session("take-rollback"))
            .unwrap();
        assert!(
            database
                .reserve_source_iso_sessions(
                    "take-rollback",
                    &[
                        reserved("screen", "/tmp/a.mkv"),
                        reserved("screen", "/tmp/b.mkv"),
                    ]
                )
                .is_err()
        );
        let page = database.list_session_items_page(None, 10).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].take_id, None);
    }

    /// Every credential shape a session's own request carries once the start
    /// has read the keys from the secret store: an OAuth key and a full-URL
    /// destination behind secret refs, a manual key typed but never saved,
    /// and the legacy `output.rtmp` server and key.
    const LEAKED_CREDENTIALS: [&str; 5] = [
        "test-oauth-key",
        "test-full-url-key",
        "test-typed-key",
        "test-rtmp-path-key",
        "test-legacy-key",
    ];

    fn capture_request_with_credentials() -> crate::protocol::StartSessionParams {
        use crate::streaming::{StreamAuthMode, StreamMode, StreamUrlMode, StreamingSettings};
        let session = sample_session("request");
        let mut output = session.output;
        output.stream_enabled = true;
        output.rtmp = RtmpSettings {
            preset: RtmpPreset::Custom,
            server_url: "rtmp://example.test/app/test-rtmp-path-key".to_string(),
            stream_key: "test-legacy-key".to_string(),
        };
        let mut targets = crate::streaming::default_stream_targets();
        for target in &mut targets {
            match target.platform {
                StreamPlatform::Youtube if target.id == "youtube" => {
                    target.enabled = true;
                    target.auth_mode = StreamAuthMode::Oauth;
                    target.stream_key = "test-oauth-key".to_string();
                    target.stream_key_secret_ref =
                        Some("platform:youtube:test-channel:stream-key".to_string());
                    target.stream_key_present = true;
                }
                StreamPlatform::Custom => {
                    target.enabled = true;
                    target.url_mode = Some(StreamUrlMode::FullUrl);
                    target.server_url = "rtmp://example.test/live/test-full-url-key".to_string();
                    target.stream_key_secret_ref =
                        Some("stream-target:custom:manual-stream-key".to_string());
                    target.stream_key_present = true;
                }
                StreamPlatform::Twitch => {
                    target.enabled = true;
                    target.stream_key = "test-typed-key".to_string();
                    target.stream_key_present = true;
                }
                _ => {}
            }
        }
        let enabled_target_ids = targets
            .iter()
            .filter(|target| target.enabled)
            .map(|target| target.id.clone())
            .collect();
        crate::protocol::StartSessionParams {
            sources: session.sources,
            layout: session.layout,
            scene: None,
            output,
            audio: Default::default(),
            streaming: Some(StreamingSettings {
                enabled: true,
                mode: StreamMode::Multi,
                targets,
                selected_target_id: None,
                default_output_preset: VideoPreset::Tutorial1080p30,
                default_bitrate_kbps: 6000,
                enabled_target_ids,
            }),
            captions: None,
            simulcast: None,
            requested_at_ms: None,
            replay: None,
            purpose: Default::default(),
        }
    }

    fn setting_text(database: &Database, key: &str) -> Option<String> {
        database
            .lock()
            .unwrap()
            .query_row(
                "SELECT value_json FROM app_settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .unwrap()
    }

    fn session_output_text(database: &Database, session_id: &str) -> String {
        database
            .lock()
            .unwrap()
            .query_row(
                "SELECT output_json FROM sessions WHERE id = ?1",
                params![session_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn assert_no_credentials(text: &str) {
        for credential in LEAKED_CREDENTIALS {
            assert!(!text.contains(credential), "{credential} in {text}");
        }
    }

    #[test]
    fn the_remembered_capture_and_library_row_are_saved_without_credentials() {
        let database = test_database();
        let request = capture_request_with_credentials();
        assert!(
            LEAKED_CREDENTIALS
                .iter()
                .all(|credential| serde_json::to_string(&request)
                    .unwrap()
                    .contains(credential)),
            "the fixture carries every shape"
        );

        database.save_last_capture_session(&request).unwrap();
        let mut session = sample_session("library-row");
        session.output = request.output.clone();
        database.create_session(&session).unwrap();

        let remembered = setting_text(&database, LAST_CAPTURE_SESSION_SETTING_KEY).unwrap();
        assert_no_credentials(&remembered);
        for secret_ref in [
            "platform:youtube:test-channel:stream-key",
            "stream-target:custom:manual-stream-key",
        ] {
            assert!(remembered.contains(secret_ref), "{remembered}");
        }
        let restored = database
            .load_setting::<crate::protocol::StartSessionParams>(LAST_CAPTURE_SESSION_SETTING_KEY)
            .unwrap()
            .unwrap();
        assert_eq!(restored.output.video, request.output.video);
        let youtube = restored
            .streaming
            .unwrap()
            .targets
            .into_iter()
            .find(|target| target.id == "youtube")
            .unwrap();
        assert_eq!(
            youtube.server_url, "rtmp://a.rtmp.youtube.com/live2",
            "a server-and-key destination keeps its server"
        );
        let library = session_output_text(&database, "library-row");
        assert_no_credentials(&library);
        assert!(library.contains("\"keepOriginalMkv\""), "{library}");
    }

    /// A database as the builds from 2026-10-23 left it: no purge has run.
    fn as_before_the_credentials_purge(database: &Database) {
        for key in [
            STORED_STREAM_CREDENTIALS_SCRUBBED_SETTING_KEY,
            STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY,
        ] {
            assert!(
                setting_text(database, key).is_some(),
                "a new database is born purged: {key}"
            );
            database.delete_setting(key).unwrap();
        }
    }

    /// Databases written from 2026-10-23 hold keys in the remembered capture
    /// (and raw legacy keys in Library rows). The first open after the fix
    /// clears them and records that it did; later opens leave the rows alone.
    #[test]
    fn credentials_older_builds_stored_are_scrubbed_once() {
        let database = test_database();
        let request = capture_request_with_credentials();
        as_before_the_credentials_purge(&database);
        // What a build from 2026-10-23 wrote.
        database
            .save_setting(LAST_CAPTURE_SESSION_SETTING_KEY, &request)
            .unwrap();
        database.create_session(&sample_session("old-row")).unwrap();
        database
            .create_session(&sample_session("never-streamed"))
            .unwrap();
        database
            .lock()
            .unwrap()
            .execute(
                "UPDATE sessions SET output_json = json_set(output_json,
                    '$.rtmp.serverUrl', 'rtmp://example.test/app/test-rtmp-path-key',
                    '$.rtmp.streamKey', 'test-legacy-key')
                  WHERE id = 'old-row'",
                [],
            )
            .unwrap();
        let untouched = session_output_text(&database, "never-streamed");
        let secure_delete = |database: &Database| -> i64 {
            database
                .lock()
                .unwrap()
                .pragma_query_value(None, "secure_delete", |row| row.get(0))
                .unwrap()
        };
        let secure_delete_before = secure_delete(&database);

        database.migrate().unwrap();

        assert_eq!(
            secure_delete(&database),
            secure_delete_before,
            "secure_delete is on for the scrub only"
        );

        let remembered = setting_text(&database, LAST_CAPTURE_SESSION_SETTING_KEY).unwrap();
        assert_no_credentials(&remembered);
        assert!(remembered.contains("stream-target:custom:manual-stream-key"));
        let restored = database
            .load_setting::<crate::protocol::StartSessionParams>(LAST_CAPTURE_SESSION_SETTING_KEY)
            .unwrap()
            .expect("the scrubbed row still reads back as a request");
        assert_eq!(restored.output.video, request.output.video);
        let old_row = session_output_text(&database, "old-row");
        assert_no_credentials(&old_row);
        assert!(old_row.contains("\"keepOriginalMkv\""), "{old_row}");
        assert_eq!(
            session_output_text(&database, "never-streamed"),
            untouched,
            "a row with no credential is not rewritten"
        );
        assert!(setting_text(&database, STORED_STREAM_CREDENTIALS_SCRUBBED_SETTING_KEY).is_some());
        assert!(setting_text(&database, STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY).is_some());

        // Once: a later open neither reads nor rewrites the row.
        database
            .save_setting(LAST_CAPTURE_SESSION_SETTING_KEY, &request)
            .unwrap();
        database.migrate().unwrap();
        assert!(
            setting_text(&database, LAST_CAPTURE_SESSION_SETTING_KEY)
                .unwrap()
                .contains("test-oauth-key")
        );
    }

    #[test]
    fn a_remembered_capture_that_is_not_json_is_dropped_by_the_scrub() {
        let database = test_database();
        as_before_the_credentials_purge(&database);
        database
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO app_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)",
                params![
                    LAST_CAPTURE_SESSION_SETTING_KEY,
                    "{\"streamKey\":\"test-typed-key\"",
                    "2026-11-14T00:00:00Z"
                ],
            )
            .unwrap();
        database
            .create_session(&sample_session("malformed"))
            .unwrap();
        database
            .lock()
            .unwrap()
            .execute(
                "UPDATE sessions SET output_json = '{\"rtmp\":' WHERE id = 'malformed'",
                [],
            )
            .unwrap();

        database
            .migrate()
            .expect("a malformed Library row never fails the open");

        assert_eq!(
            setting_text(&database, LAST_CAPTURE_SESSION_SETTING_KEY),
            None
        );
        assert_eq!(session_output_text(&database, "malformed"), "{\"rtmp\":");
        assert!(setting_text(&database, STORED_STREAM_CREDENTIALS_SCRUBBED_SETTING_KEY).is_some());
    }

    /// The database file and every file SQLite may keep beside it, as bytes:
    /// what anyone reading the profile on disk would see.
    fn database_file_bytes(path: &Path) -> Vec<u8> {
        let mut bytes = std::fs::read(path).unwrap();
        for side in ["-wal", "-shm", "-journal"] {
            let mut beside = path.as_os_str().to_owned();
            beside.push(side);
            // Windows doesn't let anybody read a locked `-shm`.
            if let Ok(more) = std::fs::read(PathBuf::from(beside)) {
                bytes.extend(more);
            }
        }
        bytes
    }

    /// What an open does for the stored credentials.
    fn scrub_and_compact(conn: &mut Connection) -> Compacted {
        scrub_stored_stream_credentials_once(conn).unwrap();
        rebuild(conn, u64::MAX, LONG)
    }

    fn rebuild(conn: &Connection, size_limit: u64, time_limit: Duration) -> Compacted {
        compact::compact(conn, Path::new(""), size_limit, time_limit, &mut |_| {}).unwrap()
    }

    const LONG: Duration = Duration::from_secs(60);

    fn contains_bytes(haystack: &[u8], needle: &str) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle.as_bytes())
    }

    /// Every start since 2026-10-23 rewrote the remembered capture without
    /// `secure_delete`, so older copies of a key sit in freed pages that a
    /// scrub of the live row never touches. The purge's VACUUM and
    /// checkpoint take them out of the file.
    #[test]
    fn the_purge_removes_old_copies_from_freed_pages() {
        let directory = TestTempDir::new("credentials-purge-freed-pages");
        let path = directory.join("videorc.sqlite3");
        let database = Database::open_file_for_tests(&path);
        as_before_the_credentials_purge(&database);
        let old_copy = "test-freed-page-key-0123456789";
        {
            let conn = database.lock().unwrap();
            conn.execute(
                "INSERT INTO app_settings (key, value_json, updated_at) VALUES ('old', ?1, 'now')",
                params![format!("{{\"streamKey\":\"{old_copy}\"}}")],
            )
            .unwrap();
            conn.execute("DELETE FROM app_settings WHERE key = 'old'", [])
                .unwrap();
            let _: i64 = conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
                .unwrap();
        }
        assert!(
            contains_bytes(&database_file_bytes(&path), old_copy),
            "the deleted copy stays in a freed page, as it did for older builds"
        );

        database.migrate().unwrap();

        assert!(setting_text(&database, STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY).is_some());
        assert!(
            !contains_bytes(&database_file_bytes(&path), old_copy),
            "the purge leaves no copy anywhere in the file or its log"
        );
    }

    /// `wal_checkpoint(TRUNCATE)` reports a reader in its way as `busy`
    /// instead of failing. Until a checkpoint completes, the log may hold old
    /// copies, so the purge stays pending and the next open retries it; once
    /// one completes the marker is written and later opens do nothing.
    #[test]
    fn a_busy_checkpoint_keeps_the_purge_pending_until_one_completes() {
        let directory = TestTempDir::new("credentials-purge-busy-checkpoint");
        let path = directory.join("videorc.sqlite3");
        let database = Database::open_file_for_tests(&path);
        as_before_the_credentials_purge(&database);
        database
            .save_setting(
                LAST_CAPTURE_SESSION_SETTING_KEY,
                &capture_request_with_credentials(),
            )
            .unwrap();
        // Another connection in a read transaction on an older snapshot.
        let reader = Connection::open(&path).unwrap();
        reader.execute_batch("BEGIN").unwrap();
        let _: i64 = reader
            .query_row("SELECT count(*) FROM app_settings", [], |row| row.get(0))
            .unwrap();

        {
            let mut conn = database.lock().unwrap();
            conn.busy_timeout(Duration::from_millis(20)).unwrap();
            assert_eq!(scrub_and_compact(&mut conn), Compacted::LogBusy);
        }
        assert_no_credentials(&setting_text(&database, LAST_CAPTURE_SESSION_SETTING_KEY).unwrap());
        assert!(setting_text(&database, STORED_STREAM_CREDENTIALS_SCRUBBED_SETTING_KEY).is_some());
        assert_eq!(
            setting_text(&database, STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY),
            None,
            "a busy checkpoint leaves the purge pending"
        );

        reader.execute_batch("COMMIT").unwrap();
        drop(reader);
        let mut conn = database.lock().unwrap();
        assert_eq!(scrub_and_compact(&mut conn), Compacted::Done);
        drop(conn);
        assert!(setting_text(&database, STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY).is_some());
        let mut conn = database.lock().unwrap();
        assert_eq!(
            scrub_and_compact(&mut conn),
            Compacted::NotNeeded,
            "the next open does nothing"
        );
    }

    /// Every row of both tables, every column but the text, and the texts.
    fn session_texts(database: &Database) -> (Vec<Vec<Value>>, Vec<String>) {
        let conn = database.lock().unwrap();
        let (mut others, mut texts) = (Vec::new(), Vec::new());
        for sql in [
            "SELECT message, rowid, id, session_id, level, code, permission_pane, created_at
             FROM health_events ORDER BY rowid",
            "SELECT message, rowid, id, session_id, level, code, source_id, permission_pane,
                    created_at
             FROM session_logs ORDER BY rowid",
        ] {
            let mut statement = conn.prepare(sql).unwrap();
            let columns = statement.column_count();
            let mut rows = statement.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                texts.push(row.get(0).unwrap());
                others.push((1..columns).map(|at| row.get(at).unwrap()).collect());
            }
        }
        (others, texts)
    }

    /// `texts` in both tables, as an older build wrote them.
    fn as_before_the_texts_were_tidied(database: &Database, texts: &[&str]) {
        database
            .create_session(&sample_session("session-1"))
            .unwrap();
        for key in [
            SESSION_TEXTS_TIDIED_SETTING_KEY,
            SESSION_TEXTS_COMPACTED_SETTING_KEY,
        ] {
            database.delete_setting(key).unwrap();
        }
        let mut conn = database.lock().unwrap();
        let transaction = conn.transaction().unwrap();
        for (index, text) in texts.iter().enumerate() {
            transaction
                .execute(
                    "INSERT INTO health_events (id, session_id, level, code, message, permission_pane, created_at)
                     VALUES (?1, 'session-1', '\"warn\"', 'ffmpeg-warning', ?2, NULL, ?1)",
                    params![format!("event-{index}"), text],
                )
                .unwrap();
            transaction
                .execute(
                    "INSERT INTO session_logs (id, session_id, level, code, message, source_id, permission_pane, created_at)
                     VALUES (?1, 'session-1', '\"warn\"', 'ffmpeg-warning', ?2, 'screen:1', NULL, ?1)",
                    params![format!("log-{index}"), text],
                )
                .unwrap();
        }
        transaction.commit().unwrap();
    }

    const OLDER_TEXTS: [(&str, &str); 9] = [
        ("a plain text", "a plain text"),
        (
            "see https://h.test/a?b=c and srt files",
            "see https://h.test/a?b=c and srt files",
        ),
        (
            "Error opening rtmp://h.test/live/canary: refused",
            "Error opening rtmp://h.test/live/••••: refused",
        ),
        (
            "to rtmps://h.test:443/live/canary/more x",
            "to rtmps://h.test:443/live/•••• x",
        ),
        (
            "to RTMP://h.test/app/canary?sign=a/b x",
            "to rtmp://h.test/app/••••?•••• x",
        ),
        (
            "to rtmp://h.test/live/canary?sign=a/•••• x",
            "to rtmp://h.test/live/••••?•••• x",
        ),
        (
            "to rtmp://h.test/live/canary/•••• x",
            "to rtmp://h.test/live/•••• x",
        ),
        ("to rtmp://h.test?canary x", "to rtmp://h.test?•••• x"),
        (
            "'[f=flv]srt://h.test:9000?streamid=canary' x",
            "'[f=flv]srt://h.test:9000?••••' x",
        ),
    ];

    #[test]
    fn older_session_texts_are_tidied_once() {
        let directory = TestTempDir::new("session-texts-tidied");
        let path = directory.join("videorc.sqlite3");
        let database = Database::open_file_for_tests(&path);
        as_before_the_texts_were_tidied(&database, &OLDER_TEXTS.map(|(text, _)| text));
        let (others, _) = session_texts(&database);
        assert_eq!(others.len(), 2 * OLDER_TEXTS.len());
        assert!(contains_bytes(&database_file_bytes(&path), "canary"));

        let secure_delete = |database: &Database| -> i64 {
            let conn = database.lock().unwrap();
            conn.pragma_query_value(None, "secure_delete", |row| row.get(0))
                .unwrap()
        };
        let before = secure_delete(&database);
        database.migrate().unwrap();

        let short = OLDER_TEXTS.map(|(_, short)| short);
        assert_eq!(
            session_texts(&database),
            (
                others.clone(),
                [short, short]
                    .concat()
                    .into_iter()
                    .map(str::to_string)
                    .collect()
            )
        );
        assert!(!contains_bytes(&database_file_bytes(&path), "canary"));
        assert_eq!(secure_delete(&database), before);
        assert!(setting_text(&database, SESSION_TEXTS_TIDIED_SETTING_KEY).is_some());

        // Once: the next open doesn't look at the rows again.
        database
            .lock()
            .unwrap()
            .execute(
                "UPDATE session_logs SET message = 'rtmp://h.test/live/later'",
                [],
            )
            .unwrap();
        let after = session_texts(&database);
        database.migrate().unwrap();
        assert_eq!(session_texts(&database), after);
    }

    #[test]
    fn a_tidy_that_fails_changes_nothing_and_runs_again() {
        let directory = TestTempDir::new("session-texts-tidy-fails");
        let database = Database::open_file_for_tests(&directory.join("videorc.sqlite3"));
        as_before_the_texts_were_tidied(&database, &OLDER_TEXTS.map(|(text, _)| text));
        let before = session_texts(&database);
        database
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER not_now BEFORE UPDATE ON session_logs
                 BEGIN SELECT RAISE(ABORT, 'not now'); END;",
            )
            .unwrap();

        database.migrate().unwrap();
        assert_eq!(session_texts(&database), before);
        assert_eq!(
            setting_text(&database, SESSION_TEXTS_TIDIED_SETTING_KEY),
            None
        );

        database
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER not_now;")
            .unwrap();
        database.migrate().unwrap();
        assert!(!session_texts(&database).1.concat().contains("canary"));
        assert!(setting_text(&database, SESSION_TEXTS_TIDIED_SETTING_KEY).is_some());
    }

    /// A library whose rows were tidied, with an older text left in the unused
    /// part of a page: what stood on a table's first page when the table grew
    /// past it.
    fn tidied_with_an_older_text_left(path: &Path) -> Database {
        let database = Database::open_file_for_tests(path);
        as_before_the_texts_were_tidied(
            &database,
            &["Error opening rtmp://h.test/live/canary/more: refused"; 2_000],
        );
        tidy_session_texts(&mut database.lock().unwrap()).unwrap();
        assert!(!session_texts(&database).1.concat().contains("canary"));
        assert!(setting_text(&database, SESSION_TEXTS_TIDIED_SETTING_KEY).is_some());
        assert!(
            contains_bytes(&database_file_bytes(path), "canary"),
            "the rows are short, the file is not"
        );
        database
    }

    fn library_tries(database: &Database) -> Option<String> {
        setting_text(database, "library_rebuild_tries")
    }

    fn is_compacted(database: &Database) -> bool {
        setting_text(database, SESSION_TEXTS_COMPACTED_SETTING_KEY).is_some()
    }

    /// Also for a library an earlier build only tidied.
    #[test]
    fn a_tidied_library_is_compacted_once() {
        let directory = TestTempDir::new("library-compacted");
        let path = directory.join("videorc.sqlite3");
        let database = tidied_with_an_older_text_left(&path);
        let texts = session_texts(&database);

        // Steps of their own for the start's stall limit; none without a rebuild.
        let mut steps = Vec::new();
        for _ in 0..2 {
            database
                .migrate_in_steps(&mut |step| steps.push(step))
                .unwrap();
        }
        assert_eq!(steps, ["library rows", "library file"]);

        assert!(is_compacted(&database));
        assert!(!contains_bytes(&database_file_bytes(&path), "canary"));
        assert_eq!(session_texts(&database), texts);
        assert_eq!(library_tries(&database), None);
        let conn = database.lock().unwrap();
        assert_eq!(rebuild(&conn, u64::MAX, LONG), Compacted::NotNeeded);
    }

    /// The start goes on, no row is lost, and the next one tries again.
    #[test]
    fn a_compaction_that_fails_runs_again_at_the_next_start() {
        let directory = TestTempDir::new("library-compaction-fails");
        let path = directory.join("videorc.sqlite3");
        let database = tidied_with_an_older_text_left(&path);
        let texts = session_texts(&database);
        let run = |sql: &str| database.lock().unwrap().execute_batch(sql).unwrap();
        run("CREATE TRIGGER not_now BEFORE INSERT ON app_settings
             WHEN NEW.key = 'session_texts_compacted'
             BEGIN SELECT RAISE(ABORT, 'not now'); END;");
        database.migrate().unwrap();
        assert!(!is_compacted(&database));
        assert_eq!(session_texts(&database), texts);
        run("DROP TRIGGER not_now;");

        // A reader in the way: the log may still hold older texts.
        let reader = Connection::open(&path).unwrap();
        reader.execute_batch("BEGIN").unwrap();
        let _: i64 = reader
            .query_row("SELECT count(*) FROM app_settings", [], |row| row.get(0))
            .unwrap();
        database
            .lock()
            .unwrap()
            .busy_timeout(Duration::from_millis(20))
            .unwrap();
        database.migrate().unwrap();
        assert!(!is_compacted(&database));
        drop(reader);

        database.migrate().unwrap();
        assert!(is_compacted(&database));
        assert!(!contains_bytes(&database_file_bytes(&path), "canary"));
        assert_eq!(session_texts(&database), texts);
    }

    #[test]
    fn two_starts_at_once_compact_one_library() {
        let directory = TestTempDir::new("library-two-starts");
        let path = directory.join("videorc.sqlite3");
        let database = tidied_with_an_older_text_left(&path);
        let texts = session_texts(&database);
        let second = Database {
            conn: Arc::new(Mutex::new(Connection::open(&path).unwrap())),
            path: path.clone(),
            busy: Arc::default(),
        };
        std::thread::scope(|scope| {
            scope.spawn(|| database.migrate().unwrap());
            scope.spawn(|| second.migrate().unwrap());
        });
        assert!(is_compacted(&database));
        assert!(!contains_bytes(&database_file_bytes(&path), "canary"));
        assert_eq!(session_texts(&second), texts);
    }

    #[test]
    fn a_library_above_the_size_limit_is_left_alone_and_counts_no_try() {
        let directory = TestTempDir::new("library-large");
        let path = directory.join("videorc.sqlite3");
        let database = tidied_with_an_older_text_left(&path);
        let done = rebuild(&database.lock().unwrap(), 4096, LONG);
        assert_eq!(done, Compacted::TooLarge);
        assert!(!is_compacted(&database));
        assert_eq!(library_tries(&database), None);
        // A later version may allow more.
        let done = rebuild(&database.lock().unwrap(), u64::MAX, LONG);
        assert_eq!(done, Compacted::Done);
    }

    #[test]
    fn a_compaction_that_takes_too_long_stops_and_the_next_start_finishes_it() {
        let directory = TestTempDir::new("library-stopped");
        let path = directory.join("videorc.sqlite3");
        let database = tidied_with_an_older_text_left(&path);
        let texts = session_texts(&database);
        {
            let mut conn = database.lock().unwrap();
            // Holds the VACUUM at its first step, past the limit.
            conn.trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(|event: TraceEvent<'_>| {
                    if let TraceEvent::Stmt(statement, _) = event
                        && statement.sql() == "VACUUM"
                    {
                        std::thread::sleep(Duration::from_millis(300));
                    }
                }),
            )
            .unwrap();
            let done = rebuild(&conn, u64::MAX, Duration::from_millis(1));
            assert_eq!(done, Compacted::Stopped);
        }
        assert!(!is_compacted(&database));
        assert_eq!(session_texts(&database), texts);
        let log = std::fs::metadata(directory.join("videorc.sqlite3-wal")).unwrap();
        assert!(log.len() < 64 * 1024, "nothing large is left in the log");

        database.migrate().unwrap();
        assert!(is_compacted(&database));
        assert!(!contains_bytes(&database_file_bytes(&path), "canary"));
        assert_eq!(session_texts(&database), texts);
    }

    /// Counted before it begins, so a start that is cut off in the middle
    /// counts too.
    #[test]
    fn three_starts_try_a_compaction_and_no_more() {
        let directory = TestTempDir::new("library-tries");
        let path = directory.join("videorc.sqlite3");
        let database = tidied_with_an_older_text_left(&path);
        let (sender, seen) = std::sync::mpsc::channel();
        {
            let mut conn = database.lock().unwrap();
            let path = path.clone();
            // What is in the file when the VACUUM begins.
            conn.trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(move |event: TraceEvent<'_>| {
                    if let TraceEvent::Stmt(statement, _) = event
                        && statement.sql() == "VACUUM"
                    {
                        let tries: Option<u32> = setting_json(
                            &Connection::open(&path).unwrap(),
                            "library_rebuild_tries",
                        )
                        .unwrap();
                        sender.send(tries).unwrap();
                        std::thread::sleep(Duration::from_millis(300));
                    }
                }),
            )
            .unwrap();
            for _ in 0..3 {
                let done = rebuild(&conn, u64::MAX, Duration::from_millis(1));
                assert_eq!(done, Compacted::Stopped);
            }
            assert_eq!(rebuild(&conn, u64::MAX, LONG), Compacted::GivenUp);
        }
        database.migrate().unwrap();
        assert_eq!(
            seen.try_iter().collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
        assert!(!is_compacted(&database));
    }

    /// The older clean-up is not held back by any limit of the newer one.
    #[test]
    fn the_credentials_rebuild_has_no_limits() {
        let directory = TestTempDir::new("library-older-rule");
        let path = directory.join("videorc.sqlite3");
        let database = tidied_with_an_older_text_left(&path);
        let conn = database.lock().unwrap();
        conn.execute_batch(
            "INSERT INTO app_settings (key, value_json, updated_at)
             VALUES ('library_rebuild_tries', '3', 'now');",
        )
        .unwrap();
        // Only the texts are due.
        assert_eq!(rebuild(&conn, u64::MAX, LONG), Compacted::GivenUp);
        assert_eq!(rebuild(&conn, 4096, LONG), Compacted::TooLarge);

        // The credentials' rows are clean, their rebuild is due.
        conn.execute(
            "DELETE FROM app_settings WHERE key = ?1",
            params![STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY],
        )
        .unwrap();
        assert_eq!(rebuild(&conn, 4096, Duration::ZERO), Compacted::Done);
        drop(conn);
        assert!(setting_text(&database, STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY).is_some());
        assert!(is_compacted(&database));
        assert!(!contains_bytes(&database_file_bytes(&path), "canary"));
    }

    /// Only the test file leaves the cache, not the machine's.
    #[cfg(target_os = "linux")]
    fn forget_cached(path: &Path) {
        use std::os::fd::AsRawFd;
        let file = File::open(path).unwrap();
        file.sync_all().unwrap();
        // SAFETY: the descriptor is open for the whole call.
        unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    }

    #[cfg(not(target_os = "linux"))]
    fn forget_cached(_: &Path) {}

    /// The start with a library of about 128 MB and one near the size limit,
    /// and how far a stopped rebuild can run past its limit. Prints the
    /// figures.
    #[test]
    #[ignore = "timing probe; run with --ignored --nocapture"]
    fn large_library_compaction_probe() {
        for target in [128_u64, 250] {
            let directory = TestTempDir::new("library-large-cost");
            let path = directory.join("videorc.sqlite3");
            let database = tidied_with_an_older_text_left(&path);
            let bytes = || std::fs::metadata(&path).unwrap().len();
            for batch in 0.. {
                if bytes() >= target * 1024 * 1024 {
                    break;
                }
                database
                    .lock()
                    .unwrap()
                    .execute_batch(&format!(
                        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 10000)
                         INSERT INTO session_logs (id, session_id, level, code, message, created_at)
                         SELECT printf('%d-%036d', {batch}, i), 'session-1', '\"info\"', 'ffmpeg',
                                'frame= 1200 fps= 60 q=23.0 size= 10240KiB time=00:00:20.00 speed=1x',
                                printf('2026-11-02T09:%08d', {batch} * 10000 + i)
                         FROM n;
                         PRAGMA wal_checkpoint(TRUNCATE);"
                    ))
                    .unwrap();
            }
            let size = bytes() / (1024 * 1024);
            let again = || {
                for key in [SESSION_TEXTS_COMPACTED_SETTING_KEY, "library_rebuild_tries"] {
                    database.delete_setting(key).unwrap();
                }
            };
            let mut whole = Duration::ZERO;
            for cache in ["cold", "warm"] {
                if cache == "cold" {
                    forget_cached(&path);
                }
                let started = std::time::Instant::now();
                database.migrate().unwrap();
                whole = started.elapsed();
                let done = is_compacted(&database);
                eprintln!(
                    "{size} MB, {cache}: the start {} ms, rebuilt: {done}",
                    whole.as_millis()
                );
                again();
            }
            let (mut stopped, mut past) = (0, Duration::ZERO);
            for step in 0..10 {
                let limit = whole * step / 10;
                let started = std::time::Instant::now();
                let done = rebuild(&database.lock().unwrap(), u64::MAX, limit);
                stopped += u32::from(done == Compacted::Stopped);
                past = past.max(started.elapsed().saturating_sub(limit));
                again();
            }
            eprintln!(
                "{size} MB: at most {} ms past the limit, {stopped} of 10 stopped",
                past.as_millis()
            );
        }
    }

    /// What the one open costs with many saved texts, one in ten of them with
    /// an address. Prints the figures.
    #[test]
    #[ignore = "timing probe; run with --ignored --nocapture"]
    fn session_texts_tidy_cost_probe() {
        let directory = TestTempDir::new("session-texts-tidy-cost");
        let database = Database::open_file_for_tests(&directory.join("videorc.sqlite3"));
        let texts: Vec<&str> = (0..50_000)
            .map(|index| match index % 10 {
                0 => "Error opening rtmp://h.test/live/canary/more: refused",
                _ => "frame= 1200 fps= 60 q=23.0 size= 10240KiB time=00:00:20.00",
            })
            .collect();
        as_before_the_texts_were_tidied(&database, &texts);
        for open in ["the first open", "the next one"] {
            let started = std::time::Instant::now();
            database.migrate().unwrap();
            eprintln!("{open}, 100,000 rows: {} ms", started.elapsed().as_millis());
        }
    }

    static PURGE_TRACED_STATEMENTS: AtomicUsize = AtomicUsize::new(0);

    fn count_purge_statement(event: TraceEvent<'_>) {
        if let TraceEvent::Stmt(statement, _) = event {
            let sql = statement.sql().to_ascii_lowercase();
            if sql.contains("vacuum")
                || sql.contains("wal_checkpoint")
                || sql.contains("secure_delete")
            {
                PURGE_TRACED_STATEMENTS.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// A database this open creates never held what older builds stored: it
    /// gets both markers and no scrub, VACUUM or checkpoint, so the hundreds
    /// of tests (and every new install) that open one pay nothing for the
    /// purge. A database that existed before still runs it.
    #[test]
    fn a_new_database_is_marked_purged_without_a_vacuum() {
        let database = Database {
            conn: Arc::new(Mutex::new(Connection::open_in_memory().unwrap())),
            path: PathBuf::from(":memory:"),
            busy: Arc::default(),
        };
        database
            .conn
            .lock()
            .unwrap()
            .trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(count_purge_statement),
            )
            .unwrap();
        PURGE_TRACED_STATEMENTS.store(0, Ordering::Relaxed);

        database.migrate().unwrap();

        assert_eq!(
            PURGE_TRACED_STATEMENTS.load(Ordering::Relaxed),
            0,
            "no scrub, VACUUM or checkpoint on a new database"
        );
        for key in [
            STORED_STREAM_CREDENTIALS_SCRUBBED_SETTING_KEY,
            STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY,
            SESSION_TEXTS_TIDIED_SETTING_KEY,
            SESSION_TEXTS_COMPACTED_SETTING_KEY,
        ] {
            assert!(setting_text(&database, key).is_some(), "{key}");
        }

        // The same database opened again as one an older build left: the
        // purge runs, so the trace above would have seen it.
        as_before_the_credentials_purge(&database);
        database.migrate().unwrap();
        assert!(PURGE_TRACED_STATEMENTS.load(Ordering::Relaxed) > 0);
        assert!(setting_text(&database, STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY).is_some());
    }

    /// What one fresh `Database` open costs, and what the purge added to each
    /// one before new databases skipped it (the same steps on a fresh
    /// database). Prints the figures.
    #[test]
    #[ignore = "timing probe; run with --ignored --nocapture"]
    fn fresh_database_open_cost_probe() {
        fn average_ms(total: Duration, runs: u32) -> f64 {
            total.as_secs_f64() * 1000.0 / f64::from(runs)
        }
        let runs = 200;
        let mut open = Duration::ZERO;
        let mut purge = Duration::ZERO;
        for _ in 0..runs {
            let started = std::time::Instant::now();
            let database = Database::open_in_memory_for_tests();
            open += started.elapsed();
            as_before_the_credentials_purge(&database);
            let mut conn = database.lock().unwrap();
            let started = std::time::Instant::now();
            assert_eq!(scrub_and_compact(&mut conn), Compacted::Done);
            purge += started.elapsed();
        }
        eprintln!(
            "in-memory: open {:.2} ms, the purge on that fresh database {:.2} ms ({runs} runs)",
            average_ms(open, runs),
            average_ms(purge, runs)
        );

        let directory = TestTempDir::new("fresh-open-cost");
        let runs = 50;
        let mut open = Duration::ZERO;
        let mut purge = Duration::ZERO;
        for run in 0..runs {
            let path = directory.join(format!("videorc-{run}.sqlite3"));
            let started = std::time::Instant::now();
            let database = Database::open_file_for_tests(&path);
            open += started.elapsed();
            as_before_the_credentials_purge(&database);
            let mut conn = database.lock().unwrap();
            let started = std::time::Instant::now();
            assert_eq!(scrub_and_compact(&mut conn), Compacted::Done);
            purge += started.elapsed();
        }
        eprintln!(
            "file (WAL, full sync): open {:.2} ms, the purge on that fresh database {:.2} ms ({runs} runs)",
            average_ms(open, runs),
            average_ms(purge, runs)
        );
    }

    fn sample_session(id: &str) -> NewSession {
        NewSession {
            id: id.to_string(),
            title: "Test session".to_string(),
            started_at: "2026-05-31T00:00:00Z".to_string(),
            mode: "record".to_string(),
            output_path: Some("/tmp/videorc-test.mkv".to_string()),
            container: Some("mkv".to_string()),
            stream_preset: None,
            sources: SourceSelection {
                cameras: Vec::new(),
                screen_id: Some("screen:avfoundation:1".to_string()),
                window_id: None,
                camera_id: None,
                microphone_id: None,
                test_pattern: false,
            },
            layout: LayoutSettings {
                camera_options: Default::default(),
                layout_preset: LayoutPreset::ScreenCamera,
                camera_transform_mode: CameraTransformMode::Preset,
                camera_transform: None,
                camera_corner: CameraCorner::BottomRight,
                camera_size: CameraSize::Medium,
                camera_shape: CameraShape::Rectangle,
                camera_corner_radius_pct: 12,
                camera_aspect: crate::protocol::CameraAspect::Source,
                camera_margin: 32,
                camera_fit: CameraFit::Fill,
                camera_mirror: false,
                camera_zoom: 100,
                camera_offset_x: 0,
                camera_offset_y: 0,
                side_by_side_split: SideBySideSplit::SeventyThirty,
                side_by_side_camera_side: SideBySideCameraSide::Right,
                vertical_screen_framing: crate::protocol::VerticalScreenFraming::Fill,
                vertical_camera_framing: crate::protocol::VerticalCameraFraming::Fill,
                horizontal_screen_framing: crate::protocol::HorizontalScreenFraming::Fit,
                arrangement_mode: crate::protocol::ArrangementMode::Preset,
                source_transform_overrides: std::collections::BTreeMap::new(),
                source_visibility: Default::default(),
                camera_look: Default::default(),
                camera_background: None,
                camera_close_up: None,
                camera_chroma_key_enabled: false,
                camera_chroma_key_color: "#00FF00".to_string(),
                camera_chroma_key_similarity_pct: 40,
                camera_chroma_key_smoothness_pct: 8,
                camera_chroma_key_spill_pct: 10,
                camera_chroma_key_edges: Default::default(),
            },
            output: OutputSettings {
                keep_original_mkv: false,
                separate_source_recordings: None,
                record_enabled: true,
                stream_enabled: false,
                output_directory: None,
                ffmpeg_path: None,
                video: VideoSettings {
                    preset: VideoPreset::Tutorial1440p30,
                    width: 2560,
                    height: 1440,
                    fps: 30,
                    bitrate_kbps: 8000,
                },
                rtmp: RtmpSettings {
                    preset: RtmpPreset::Custom,
                    server_url: String::new(),
                    stream_key: String::new(),
                },
            },
        }
    }

    fn sample_live_chat_message(session_id: &str, seq: u32) -> LiveChatMessage {
        let provider_message_id = format!("provider-{seq}");
        LiveChatMessage {
            id: live_chat_message_id(
                session_id,
                StreamPlatform::Youtube,
                Some("target-youtube"),
                &provider_message_id,
            ),
            provider_message_id,
            platform: StreamPlatform::Youtube,
            target_id: Some("target-youtube".to_string()),
            session_id: session_id.to_string(),
            author_id: Some(format!("author-{seq}")),
            author_name: format!("Viewer {seq}"),
            author_avatar_url: None,
            author_badges: vec!["member".to_string()],
            author_roles: Vec::new(),
            published_at: format!("2026-06-06T00:00:0{seq}Z"),
            received_at: format!("2026-06-06T00:00:1{seq}Z"),
            message_text: format!("hello {seq}"),
            fragments: vec![LiveChatMessageFragment {
                fragment_type: "text".to_string(),
                text: format!("hello {seq}"),
                image_url: None,
                zero_width: false,
            }],
            event_type: LiveChatEventType::Message,
            amount_text: None,
            is_deleted: false,
            raw_provider_type: Some("textMessageEvent".to_string()),
            details: None,
            reply: None,
            first_message: false,
            first_in_session: false,
            arrival: None,
            author_handle: None,
            author_affiliation: None,
            author_verified: None,
        }
    }

    #[test]
    fn boot_reconcile_fails_orphaned_running_sessions_and_leaves_finished_ones() {
        let database = Database::open_in_memory_for_tests();
        database.create_session(&sample_session("orphan")).unwrap();
        database.create_session(&sample_session("done")).unwrap();
        database
            .finish_session(
                "done",
                "completed",
                Some("2026-05-31T00:01:00Z".to_string()),
                None,
                Some(60_000),
            )
            .unwrap();

        let reconciled = database.reconcile_orphaned_sessions().unwrap();
        assert_eq!(reconciled, 1);

        let sessions = database.list_sessions(10).unwrap();
        let orphan = sessions.iter().find(|s| s.id == "orphan").unwrap();
        let done = sessions.iter().find(|s| s.id == "done").unwrap();
        assert_eq!(orphan.status, "failed");
        assert!(orphan.ended_at.is_some());
        assert_eq!(done.status, "completed");

        // Second boot is a no-op.
        assert_eq!(database.reconcile_orphaned_sessions().unwrap(), 0);
    }

    /// W135: the Library says why a separate file is short, and calls the
    /// main recording complete only when it is.
    #[test]
    fn a_shed_separate_file_says_so_and_calls_the_main_recording_complete_only_when_it_is() {
        use crate::repair::QualityExpectations;
        let database = Database::open_in_memory_for_tests();
        for id in ["take", "take-screen", "take-camera", "plain"] {
            let mut session = sample_session(id);
            session.output_path = Some(format!("/recordings/{id}.mkv"));
            database.create_session(&session).unwrap();
        }
        for (id, role) in [
            ("take", "combined"),
            ("take-screen", "screen"),
            ("take-camera", "camera"),
        ] {
            database.set_session_take_role(id, "take", role).unwrap();
        }
        let execute = |sql: &str| {
            database.lock().unwrap().execute_batch(sql).unwrap();
        };
        let ended_early = |id: &str| {
            database
                .list_session_items_page(None, 20)
                .unwrap()
                .items
                .into_iter()
                .find(|item| item.id == id)
                .unwrap()
                .ended_early
                .map(|ended| ended.main_recording_complete)
        };
        execute(
            "UPDATE sessions SET diagnostics_json = '{\"sourceIsoOutcome\":\"shed\"}'
             WHERE id = 'take-screen';
             UPDATE sessions SET diagnostics_json = '{\"sourceIsoOutcome\":\"source-removed\"}'
             WHERE id = 'take-camera';",
        );
        // Only the file that shed says so, and the take is still recording.
        assert_eq!(ended_early("take-screen"), Some(false));
        for id in ["take", "take-camera", "plain"] {
            assert_eq!(ended_early(id), None, "{id}");
        }

        let main = |status: &str, state: &str, recovery: &str| {
            execute(&format!(
                "UPDATE sessions SET status = '{status}', finalization_state = {state},
                        interruption_recovery = {recovery} WHERE id = 'take'"
            ));
            ended_early("take-screen")
        };
        for (status, state, recovery, complete) in [
            ("completed", "'finalizing'", "NULL", false),
            ("completed", "'failed'", "NULL", false),
            ("failed", "NULL", "NULL", false),
            ("completed", "'finalized'", "'recovered'", false),
            ("completed", "NULL", "NULL", true),
            ("completed", "'finalized'", "NULL", true),
        ] {
            assert_eq!(
                main(status, state, recovery),
                Some(complete),
                "{status} {state} {recovery}"
            );
        }

        // A check that found a stream missing in it.
        let expectations = QualityExpectations {
            intended_fps: Some(30.0),
            expect_audio: true,
            pipeline_reported_freezes: false,
            pipeline_reported_audio_loss: false,
            still_source: None,
        };
        let mut check = RepairJob::pending(
            "check".to_string(),
            "/recordings/take.mkv".to_string(),
            &expectations,
            "t0".to_string(),
        );
        let verdict = |needs_attention| GateStatus::NotHundredPercent {
            path: "/recordings/take.mkv".to_string(),
            reasons: vec!["reason".to_string()],
            needs_attention,
            sampled: false,
        };
        check.complete_with_gate(&verdict(false), "t1".to_string());
        database.upsert_repair_job(&check).unwrap();
        assert_eq!(ended_early("take-screen"), Some(true));
        check.complete_with_gate(&verdict(true), "t2".to_string());
        database.upsert_repair_job(&check).unwrap();
        assert_eq!(ended_early("take-screen"), Some(false));
        // A check that couldn't read it, and one that didn't finish.
        let unreadable = GateStatus::Failed {
            path: "/recordings/take.mkv".to_string(),
            reason: "reason".to_string(),
        };
        check.complete_with_gate(&unreadable, "t3".to_string());
        database.upsert_repair_job(&check).unwrap();
        assert_eq!(ended_early("take-screen"), Some(false));
        check.defer("reason".to_string(), "t4".to_string());
        database.upsert_repair_job(&check).unwrap();
        assert_eq!(ended_early("take-screen"), Some(true));
        check.fail("reason".to_string(), "t5".to_string());
        database.upsert_repair_job(&check).unwrap();
        assert_eq!(ended_early("take-screen"), Some(false));

        // A main row with no file at all.
        execute(
            "DELETE FROM repair_jobs;
             UPDATE sessions SET output_path = NULL, mp4_path = NULL WHERE id = 'take';",
        );
        assert_eq!(ended_early("take-screen"), Some(false));
        execute("UPDATE sessions SET output_path = '/recordings/take.mkv' WHERE id = 'take';");
        assert_eq!(ended_early("take-screen"), Some(true));

        // Deleted from the Library.
        execute("DELETE FROM repair_jobs; DELETE FROM sessions WHERE id = 'take';");
        assert_eq!(ended_early("take-screen"), Some(false));
    }

    #[test]
    fn interrupted_takes_with_media_are_claimed_once_and_settled() {
        let dir = std::env::temp_dir().join(format!("videorc-interrupted-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let database = Database::open_in_memory_for_tests();
        let row = |id: &str, file: Option<(&str, u64)>| {
            let mut session = sample_session(id);
            session.started_at = "2026-10-27T10:00:00+00:00".to_string();
            let path = dir.join(format!("{id}.mkv"));
            if let Some((_, len)) = file {
                std::fs::write(&path, vec![0u8; len as usize]).unwrap();
            }
            session.output_path = Some(path.display().to_string());
            database.create_session(&session).unwrap();
        };
        // Killed backend / power loss: still `running` until the boot reconcile.
        row("crashed", Some(("crashed", INTERRUPTED_TAKE_MIN_BYTES)));
        // The capture died mid-take; the row is already `failed`.
        row("died", Some(("died", 2 * INTERRUPTED_TAKE_MIN_BYTES)));
        database
            .finish_session("died", "failed", None, None, Some(89_599))
            .unwrap();
        // A start that failed before the first cluster: nothing to recover.
        row("empty", Some(("empty", 512)));
        row("missing", None);
        // Finished normally: never touched.
        row("done", Some(("done", INTERRUPTED_TAKE_MIN_BYTES)));
        database
            .finish_session("done", "completed", None, None, Some(1_000))
            .unwrap();
        // Outside the recovery window.
        let mut old = sample_session("old");
        let old_path = dir.join("old.mkv");
        std::fs::write(&old_path, vec![0u8; INTERRUPTED_TAKE_MIN_BYTES as usize]).unwrap();
        old.output_path = Some(old_path.display().to_string());
        old.started_at = "2026-01-01T00:00:00+00:00".to_string();
        database.create_session(&old).unwrap();
        // A separate Screen file keeps its own interrupted-capture flow.
        row(
            "take-screen",
            Some(("take-screen", INTERRUPTED_TAKE_MIN_BYTES)),
        );
        database
            .set_session_take_role("take-screen", "take", "screen")
            .unwrap();
        database.reconcile_orphaned_sessions().unwrap();

        let since = "2026-10-20T00:00:00+00:00";
        let mut claimed = database.claim_interrupted_takes(since, None).unwrap();
        claimed.sort();
        assert_eq!(claimed, vec!["crashed".to_string(), "died".to_string()]);
        // Claimed rows are what the startup finalization resume picks up.
        let mut pending = database
            .sessions_pending_finalization()
            .unwrap()
            .into_iter()
            .map(|row| (row.session_id, row.interrupted_take))
            .collect::<Vec<_>>();
        pending.sort();
        assert_eq!(
            pending,
            vec![("crashed".to_string(), true), ("died".to_string(), true)]
        );
        // A second scan (the next launch) claims nothing again.
        assert!(
            database
                .claim_interrupted_takes(since, None)
                .unwrap()
                .is_empty()
        );

        assert_eq!(
            database
                .settle_interruption_recovery("crashed", true)
                .unwrap(),
            Some("recovered")
        );
        assert_eq!(
            database
                .settle_interruption_recovery("died", false)
                .unwrap(),
            Some("failed")
        );
        // An ordinary finalization has nothing to settle.
        assert_eq!(
            database.settle_interruption_recovery("done", true).unwrap(),
            None
        );
        let page = database.list_session_items_page(None, 20).unwrap();
        let recovery = |id: &str| {
            page.items
                .iter()
                .find(|item| item.id == id)
                .unwrap()
                .interruption_recovery
                .clone()
        };
        assert_eq!(recovery("crashed").as_deref(), Some("recovered"));
        assert_eq!(recovery("died").as_deref(), Some("failed"));
        let status = |id: &str| {
            page.items
                .iter()
                .find(|item| item.id == id)
                .unwrap()
                .status
                .clone()
        };
        assert_eq!(status("died"), "failed", "a failed recovery stays failed");
        // `none` is bookkeeping, never shown.
        assert_eq!(recovery("empty"), None);
        assert_eq!(recovery("missing"), None);
        assert_eq!(recovery("done"), None);
        assert_eq!(recovery("old"), None);
        assert_eq!(recovery("take-screen"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn claiming_one_interrupted_take_leaves_the_others() {
        let dir = std::env::temp_dir().join(format!("videorc-interrupted-one-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let database = Database::open_in_memory_for_tests();
        for id in ["a", "b"] {
            let mut session = sample_session(id);
            session.started_at = "2026-10-27T10:00:00+00:00".to_string();
            let path = dir.join(format!("{id}.mkv"));
            std::fs::write(&path, vec![0u8; INTERRUPTED_TAKE_MIN_BYTES as usize]).unwrap();
            session.output_path = Some(path.display().to_string());
            database.create_session(&session).unwrap();
            database
                .finish_session(id, "failed", None, None, None)
                .unwrap();
        }
        let since = "2026-10-20T00:00:00+00:00";
        assert_eq!(
            database.claim_interrupted_takes(since, Some("b")).unwrap(),
            vec!["b".to_string()]
        );
        assert_eq!(
            database.claim_interrupted_takes(since, None).unwrap(),
            vec!["a".to_string()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_database_path_uses_the_platform_application_data_location() {
        let path = default_database_path();
        let rendered = path.display().to_string();

        assert!(rendered.ends_with("videorc.sqlite3"));
        #[cfg(target_os = "macos")]
        assert!(rendered.contains("Library/Application Support/Videorc"));
        #[cfg(target_os = "windows")]
        assert!(rendered.contains("Videorc"));
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        assert!(rendered.contains(".videorc"));
    }

    #[test]
    fn database_file_journals_in_wal_and_keeps_full_sync() {
        // Plan 191: faster commits, identical durability.
        let directory =
            std::env::temp_dir().join(format!("videorc-wal-mode-test-{}", uuid::Uuid::new_v4()));
        let database = Database::open_file_for_tests(&directory.join("videorc.sqlite3"));
        database
            .add_health_event(None, HealthLevel::Info, "wal-probe", "An autocommit write.")
            .unwrap();

        {
            let conn = database.lock().unwrap();
            let journal_mode: String = conn
                .pragma_query_value(None, "journal_mode", |row| row.get(0))
                .unwrap();
            assert_eq!(journal_mode, "wal");
            let synchronous: i64 = conn
                .pragma_query_value(None, "synchronous", |row| row.get(0))
                .unwrap();
            assert_eq!(synchronous, 2, "durability stays at synchronous=FULL");
        }
        assert!(
            directory.join("videorc.sqlite3-wal").exists(),
            "commits append to the -wal sidecar"
        );

        drop(database);
        let _ = std::fs::remove_dir_all(directory);
    }

    /// The commits in the write-ahead log beside `path`. Each one waited for
    /// the disk (`synchronous = FULL`). The file format is SQLite's own
    /// (<https://www.sqlite.org/fileformat2.html#walformat>).
    fn commits_in_wal(path: &Path) -> usize {
        // No log, or an empty one: nothing was committed since the open.
        let wal = std::fs::read(path.with_extension("sqlite3-wal")).unwrap_or_default();
        if wal.len() < 32 {
            return 0;
        }
        let number = |at: usize| u32::from_be_bytes(wal[at..at + 4].try_into().unwrap());
        let frame = 24 + number(8) as usize;
        (32..wal.len())
            .step_by(frame)
            .take_while(|at| at + frame <= wal.len())
            // Frames of this log, not leftovers from before a restart of it.
            .take_while(|at| wal[at + 8..at + 16] == wal[16..24])
            // Only a commit's last frame holds the database's size.
            .filter(|at| number(at + 4) != 0)
            .count()
    }

    /// W238: a first start on Windows spent a minute or more here, one wait
    /// for a busy disk per statement; past 90 s it was ended as hung.
    #[test]
    fn a_new_database_is_created_in_one_commit() {
        let directory = TestTempDir::new("schema-one-commit");
        let path = directory.join("videorc.sqlite3");
        let database = Database::open_file_for_tests(&path);
        assert_eq!(
            commits_in_wal(&path),
            1,
            "the whole schema and its markers are one wait for the disk"
        );
        let foreign_keys: bool = database
            .lock()
            .unwrap()
            .pragma_query_value(None, "foreign_keys", |row| row.get(0))
            .unwrap();
        assert!(foreign_keys, "switched on outside the transaction");
        // The count sees each single write.
        for code in ["one", "two"] {
            database
                .add_health_event(None, HealthLevel::Info, code, "An autocommit write.")
                .unwrap();
        }
        assert_eq!(commits_in_wal(&path), 3);
        drop(database);

        // A later start brings the schema up to date in one commit too.
        let database = Database::open_file_for_tests(&path);
        assert!(commits_in_wal(&path) <= 1);
        drop(database);
    }

    /// A start that is cut off or fails leaves no half-made schema behind.
    #[test]
    fn a_schema_that_cannot_be_finished_leaves_the_database_as_it_was() {
        let database = Database {
            conn: Arc::new(Mutex::new(Connection::open_in_memory().unwrap())),
            path: PathBuf::from(":memory:"),
            busy: Arc::default(),
        };
        let names = |database: &Database| -> Vec<String> {
            let conn = database.lock().unwrap();
            let mut query = conn.prepare("SELECT name FROM sqlite_master").unwrap();
            query
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        // One of the last steps puts an index on this name; a view takes none.
        database
            .lock()
            .unwrap()
            .execute_batch("CREATE VIEW agent_activity AS SELECT 1 AS at")
            .unwrap();
        assert!(database.migrate().is_err());
        assert_eq!(names(&database), ["agent_activity"]);

        database
            .lock()
            .unwrap()
            .execute_batch("DROP VIEW agent_activity")
            .unwrap();
        database.migrate().unwrap();
        assert!(names(&database).iter().any(|name| name == "sessions"));
        assert!(
            setting_text(&database, STORED_STREAM_CREDENTIALS_PURGED_SETTING_KEY).is_some(),
            "still a new database to the credential purge"
        );
    }

    #[test]
    fn wal_database_keeps_committed_rows_across_a_reopen() {
        let directory =
            std::env::temp_dir().join(format!("videorc-wal-reopen-test-{}", uuid::Uuid::new_v4()));
        let path = directory.join("videorc.sqlite3");
        let database = Database::open_file_for_tests(&path);
        database
            .create_session(&sample_session("session-wal-reopen"))
            .unwrap();
        let event = database
            .add_health_event(
                Some("session-wal-reopen"),
                HealthLevel::Warn,
                "wal-reopen",
                "Written before the reopen.",
            )
            .unwrap();
        drop(database);

        // WAL lives in the file header: a connection that never asks for it,
        // like an older app build, still opens this database in WAL.
        let raw = Connection::open(&path).unwrap();
        let journal_mode: String = raw
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(journal_mode, "wal");
        drop(raw);

        let reopened = Database::open_file_for_tests(&path);
        let sessions = reopened.list_sessions(10).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "session-wal-reopen");
        let events = reopened.list_health_events("session-wal-reopen").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, event.id);
        assert_eq!(events[0].message, "Written before the reopen.");

        drop(reopened);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn session_payload_round_trips_through_json() {
        let layout = LayoutSettings {
            camera_options: Default::default(),
            layout_preset: LayoutPreset::ScreenOnly,
            camera_transform_mode: CameraTransformMode::Preset,
            camera_transform: None,
            camera_corner: CameraCorner::BottomRight,
            camera_size: CameraSize::Medium,
            camera_shape: CameraShape::Circle,
            camera_corner_radius_pct: 12,
            camera_aspect: crate::protocol::CameraAspect::Source,
            camera_margin: 32,
            camera_fit: CameraFit::Fill,
            camera_mirror: true,
            camera_zoom: 125,
            camera_offset_x: 10,
            camera_offset_y: -5,
            side_by_side_split: SideBySideSplit::SixtyForty,
            side_by_side_camera_side: SideBySideCameraSide::Left,
            vertical_screen_framing: crate::protocol::VerticalScreenFraming::Fill,
            vertical_camera_framing: crate::protocol::VerticalCameraFraming::Fill,
            horizontal_screen_framing: crate::protocol::HorizontalScreenFraming::Fit,
            arrangement_mode: crate::protocol::ArrangementMode::Preset,
            source_transform_overrides: std::collections::BTreeMap::new(),
            source_visibility: Default::default(),
            camera_look: Default::default(),
            camera_background: None,
            camera_close_up: None,
            camera_chroma_key_enabled: false,
            camera_chroma_key_color: "#00FF00".to_string(),
            camera_chroma_key_similarity_pct: 40,
            camera_chroma_key_smoothness_pct: 8,
            camera_chroma_key_spill_pct: 10,
            camera_chroma_key_edges: Default::default(),
        };
        let sources = SourceSelection {
            cameras: Vec::new(),
            screen_id: Some("screen:avfoundation:1".to_string()),
            window_id: None,
            camera_id: Some("camera:avfoundation:0".to_string()),
            microphone_id: Some("microphone:avfoundation:0".to_string()),
            test_pattern: false,
        };
        let output = OutputSettings {
            keep_original_mkv: false,
            separate_source_recordings: None,
            record_enabled: true,
            stream_enabled: true,
            output_directory: None,
            ffmpeg_path: None,
            video: VideoSettings {
                preset: VideoPreset::Tutorial1440p30,
                width: 2560,
                height: 1440,
                fps: 30,
                bitrate_kbps: 8000,
            },
            rtmp: RtmpSettings {
                preset: RtmpPreset::YouTube,
                server_url: "rtmp://a.rtmp.youtube.com/live2".to_string(),
                stream_key: "abc".to_string(),
            },
        };

        assert!(
            serde_json::to_string(&layout)
                .unwrap()
                .contains("bottom-right")
        );
        assert!(serde_json::to_string(&sources).unwrap().contains("screen:"));
        assert!(serde_json::to_string(&output).unwrap().contains("youtube"));
    }

    #[test]
    fn session_logs_and_permission_actions_round_trip() {
        let database = test_database();
        database
            .create_session(&sample_session("session-1"))
            .unwrap();

        database
            .add_health_event(
                Some("session-1"),
                HealthLevel::Warn,
                "camera-source-unavailable",
                "Camera permission denied.",
            )
            .unwrap();
        database
            .add_session_log(
                "session-1",
                HealthLevel::Error,
                "screen-capture-fallback",
                "Screen recording permission denied.",
                Some("screen:avfoundation:1"),
            )
            .unwrap();

        let sessions = database.list_sessions(1).unwrap();
        let session = sessions.first().unwrap();

        assert_eq!(
            session.health_events[0].permission_pane,
            Some(PermissionPane::Camera)
        );
        assert_eq!(
            session.session_logs[0].permission_pane,
            Some(PermissionPane::ScreenRecording)
        );
        assert_eq!(
            session.session_logs[0].source_id.as_deref(),
            Some("screen:avfoundation:1")
        );
    }

    #[test]
    fn saved_texts_keep_short_addresses() {
        let database = test_database();
        database
            .create_session(&sample_session("session-1"))
            .unwrap();
        for (address, short) in [
            ("rtmp://h.test/live/canary/more", "rtmp://h.test/live/••••"),
            (
                "RTMP://h.test/live/canary?sign=a/b",
                "rtmp://h.test/live/••••?••••",
            ),
            ("rtmps://h.test?canary", "rtmps://h.test?••••"),
            (
                "srt://h.test:9000?streamid=canary",
                "srt://h.test:9000?••••",
            ),
        ] {
            let text = format!("Error opening {address}: refused");
            let short = format!("Error opening {short}: refused");
            let event = database
                .add_health_event(
                    Some("session-1"),
                    HealthLevel::Warn,
                    "ffmpeg-warning",
                    &text,
                )
                .unwrap();
            let entry = database
                .add_session_log(
                    "session-1",
                    HealthLevel::Warn,
                    "ffmpeg-warning",
                    &text,
                    None,
                )
                .unwrap();
            assert_eq!((&event.message, &entry.message), (&short, &short));
        }
        let saved = serde_json::to_string(&database.list_sessions(1).unwrap()).unwrap();
        assert!(saved.contains("rtmp://h.test/live/••••"));
        assert!(!saved.contains("canary"));
    }

    #[test]
    fn session_list_page_is_slim_and_uses_one_query_for_any_page_size() {
        let database = test_database();
        for index in 0..200 {
            let session_id = format!("session-{index:03}");
            let mut session = sample_session(&session_id);
            session.started_at = format!("2026-06-01T00:{:02}:{:02}Z", index / 60, index % 60);
            database.create_session(&session).unwrap();
            database
                .add_health_event(
                    Some(&session_id),
                    HealthLevel::Warn,
                    "fixture-health",
                    "Fixture health event.",
                )
                .unwrap();
            database
                .add_session_log(
                    &session_id,
                    HealthLevel::Info,
                    "fixture-log",
                    "Fixture session log.",
                    None,
                )
                .unwrap();
            database
                .save_ai_artifact(
                    &session_id,
                    AiArtifactKind::Transcript,
                    AiArtifactStatus::Ready,
                    serde_json::json!({ "text": "fixture" }),
                    None,
                )
                .unwrap();
        }

        database
            .conn
            .lock()
            .unwrap()
            .trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(count_session_list_statement),
            )
            .unwrap();
        for limit in [1, 20, 200] {
            SESSION_LIST_TRACED_STATEMENTS.store(0, Ordering::Relaxed);
            let started = std::time::Instant::now();
            let page = database.list_session_items_page(None, limit).unwrap();
            let query_count = SESSION_LIST_TRACED_STATEMENTS.load(Ordering::Relaxed);
            let encoded = serde_json::to_vec(&page).unwrap();
            eprintln!(
                "session-list rows={} queries={} bytes={} elapsed_us={}",
                limit,
                query_count,
                encoded.len(),
                started.elapsed().as_micros()
            );

            assert_eq!(page.items.len(), limit);
            assert_eq!(query_count, 1, "list query count must not grow with rows");
            assert!(encoded.len() < limit * 4_096 + 256);
            let first = serde_json::to_value(&page.items[0]).unwrap();
            assert!(first.get("healthEvents").is_none());
            assert!(first.get("sessionLogs").is_none());
            assert!(first.get("aiArtifacts").is_none());
            assert_eq!(first["healthEventCount"], 1);
            assert_eq!(first["sessionLogCount"], 1);
            assert_eq!(first["aiArtifactCount"], 1);
            assert_eq!(
                first["readyAiArtifactKinds"],
                serde_json::json!(["transcript"])
            );
        }

        let newest = database.list_session_items_page(None, 20).unwrap();
        let older = database
            .list_session_items_page(newest.next_cursor.as_deref(), 20)
            .unwrap();
        assert_eq!(newest.items.len(), 20);
        assert_eq!(older.items.len(), 20);
        assert!(
            newest
                .items
                .iter()
                .all(|item| !older.items.iter().any(|older| older.id == item.id))
        );
        assert!(
            database
                .list_session_items_page(Some("invalid"), 20)
                .unwrap_err()
                .to_string()
                .contains("cursor")
        );
        database
            .conn
            .lock()
            .unwrap()
            .trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                None::<fn(TraceEvent<'_>)>,
            )
            .unwrap();
    }

    #[test]
    fn session_list_page_searches_each_history_from_the_page_instead_of_scanning_it() {
        // Plan 191: every history the page counts is an index search driven
        // by the page's own rows. A scan reads the user's whole history on
        // every Library page.
        use crate::protocol::CleanCutMode;
        use crate::repair::{GateStatus, QualityExpectations};

        let database = test_database();
        let expectations = QualityExpectations {
            intended_fps: Some(30.0),
            expect_audio: true,
            pipeline_reported_freezes: false,
            pipeline_reported_audio_loss: false,
            still_source: None,
        };
        for index in 0..3 {
            let session_id = format!("session-{index}");
            let output_path = format!("/tmp/videorc-plan-191-{index}.mkv");
            let mut session = sample_session(&session_id);
            session.started_at = format!("2026-06-01T00:00:0{index}Z");
            session.output_path = Some(output_path.clone());
            database.create_session(&session).unwrap();
            database
                .add_health_event(
                    Some(&session_id),
                    HealthLevel::Warn,
                    "fixture-health",
                    "Fixture health event.",
                )
                .unwrap();
            database
                .add_session_log(
                    &session_id,
                    HealthLevel::Info,
                    "fixture-log",
                    "Fixture session log.",
                    None,
                )
                .unwrap();
            let mut repair = RepairJob::pending(
                format!("repair-{index}"),
                output_path.clone(),
                &expectations,
                "t0".to_string(),
            );
            repair.complete_with_gate(
                &GateStatus::Ready {
                    path: output_path,
                    sampled: false,
                },
                "t1".to_string(),
            );
            database.upsert_repair_job(&repair).unwrap();
        }
        assert!(matches!(
            database
                .create_clean_cut_job("session-0", CleanCutMode::Clean)
                .unwrap(),
            CleanCutJobCreation::Created(_)
        ));

        let page = database.list_session_items_page(None, 50).unwrap();
        assert_eq!(page.items.len(), 3);
        for item in &page.items {
            assert_eq!(item.health_event_count, 1);
            assert_eq!(item.session_log_count, 1);
            assert!(matches!(
                item.quality_status,
                Some(GateStatus::Ready { .. })
            ));
        }

        let conn = database.conn.lock().unwrap();
        let mut statement = conn
            .prepare(&format!(
                "EXPLAIN QUERY PLAN {}",
                Database::SESSION_LIST_PAGE_SQL
            ))
            .unwrap();
        let plan = statement
            .query_map(params![None::<&str>, None::<&str>, 51_i64], |row| {
                row.get::<_, String>(3)
            })
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        let plan_text = plan.join("\n");
        for table in [
            "health_events",
            "session_logs",
            "ai_artifacts",
            "live_chat_messages",
            "repair_jobs",
            "clean_cut_jobs",
        ] {
            let scan = format!("SCAN {table}");
            let search = format!("SEARCH {table} USING ");
            assert!(
                !plan.iter().any(|detail| detail.starts_with(&scan)),
                "a page must never scan all of {table}:\n{plan_text}"
            );
            // An automatic index is built by reading the whole table.
            assert!(
                plan.iter()
                    .any(|detail| detail.starts_with(&search) && !detail.contains("AUTOMATIC")),
                "{table} must be searched through a stored index:\n{plan_text}"
            );
        }
        for search in [
            "SEARCH repair_jobs USING INDEX idx_repair_jobs_file_path",
            "SEARCH clean_cut_jobs USING INDEX idx_clean_cut_jobs_output_session",
        ] {
            assert!(
                plan.iter().any(|detail| detail.starts_with(search)),
                "expected `{search}`:\n{plan_text}"
            );
        }
    }

    #[test]
    fn session_list_page_persists_live_sizes_in_one_batch_for_missing_file_fallback() {
        let database = test_database();
        let directory = std::env::temp_dir().join(format!(
            "videorc-session-list-size-writeback-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let fixtures = [
            (
                "session-size-a",
                "first.mkv",
                b"fresh first media".as_slice(),
            ),
            (
                "session-size-b",
                "second.mkv",
                b"fresh second media with more bytes".as_slice(),
            ),
        ];

        for (index, (session_id, file_name, live_bytes)) in fixtures.iter().enumerate() {
            let path = directory.join(file_name);
            std::fs::write(&path, live_bytes).unwrap();
            let mut session = sample_session(session_id);
            session.started_at = format!("2026-06-01T00:00:0{index}Z");
            session.output_path = Some(path.display().to_string());
            database
                .create_completed_session(
                    &session,
                    "2026-06-01T00:01:00Z",
                    None,
                    Some(60_000),
                    Some(1),
                )
                .unwrap();
        }

        SESSION_SIZE_WRITEBACK_STATEMENTS.store(0, Ordering::Relaxed);
        database
            .conn
            .lock()
            .unwrap()
            .trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(count_session_size_writeback_statement),
            )
            .unwrap();
        let page = database
            .list_session_items_page(None, fixtures.len())
            .unwrap();
        database
            .conn
            .lock()
            .unwrap()
            .trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                None::<fn(TraceEvent<'_>)>,
            )
            .unwrap();

        let expected_total = fixtures
            .iter()
            .map(|(_, _, bytes)| bytes.len() as i64)
            .sum::<i64>();
        assert_eq!(SESSION_SIZE_WRITEBACK_STATEMENTS.load(Ordering::Relaxed), 1);
        assert_eq!(
            page.items
                .iter()
                .map(|item| item.file_size_bytes.unwrap_or_default())
                .sum::<i64>(),
            expected_total
        );
        assert_eq!(
            database.session_storage_totals().unwrap().total_bytes,
            expected_total
        );

        for (_, file_name, _) in &fixtures {
            std::fs::remove_file(directory.join(file_name)).unwrap();
        }
        let missing_files_page = database
            .list_session_items_page(None, fixtures.len())
            .unwrap();
        assert_eq!(
            missing_files_page
                .items
                .iter()
                .map(|item| item.file_size_bytes.unwrap_or_default())
                .sum::<i64>(),
            expected_total
        );
        assert_eq!(
            database.session_storage_totals().unwrap().total_bytes,
            expected_total
        );

        std::fs::remove_dir_all(directory).unwrap();
    }

    /// How many notes there are without a session, the oldest one's code and
    /// the newest one's.
    fn sessionless_notes(database: &Database) -> (usize, String, String) {
        let conn = database.lock().unwrap();
        let codes: Vec<String> = conn
            .prepare(
                "SELECT code FROM health_events WHERE session_id IS NULL
                 ORDER BY created_at, id",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        (
            codes.len(),
            codes.first().cloned().unwrap_or_default(),
            codes.last().cloned().unwrap_or_default(),
        )
    }

    fn numbered_note(session_id: Option<&str>, number: usize) -> HealthEvent {
        let mut note = Database::new_health_event(
            session_id,
            HealthLevel::Info,
            &format!("note-{number}"),
            "Health fixture.",
        );
        note.created_at = (chrono::DateTime::UNIX_EPOCH
            + chrono::Duration::seconds(i64::try_from(number).unwrap()))
        .to_rfc3339();
        note
    }

    #[test]
    fn only_the_newest_notes_without_a_session_are_kept() {
        let database = test_database();
        database
            .create_session(&sample_session("session-beside-clips"))
            .unwrap();
        for number in 0..600 {
            for session_id in [None, Some("session-beside-clips")] {
                database
                    .insert_health_event(&numbered_note(session_id, number))
                    .unwrap();
            }
        }

        assert_eq!(
            sessionless_notes(&database),
            (500, "note-100".to_string(), "note-599".to_string())
        );
        let of_session = database.list_health_events("session-beside-clips").unwrap();
        assert_eq!(of_session.len(), 600, "a session keeps every note");
    }

    /// An older version kept every note. They go in steps, so that no single
    /// note holds the database for long.
    #[test]
    fn notes_an_older_version_kept_go_in_steps() {
        let database = test_database();
        {
            let mut conn = database.lock().unwrap();
            let transaction = conn.transaction().unwrap();
            for number in 0..2_700 {
                let note = numbered_note(None, number);
                transaction
                    .execute(
                        "INSERT INTO health_events (id, session_id, level, code, message, created_at)
                         VALUES (?1, NULL, '\"info\"', ?2, ?3, ?4)",
                        params![note.id, note.code, note.message, note.created_at],
                    )
                    .unwrap();
            }
            transaction.commit().unwrap();
        }

        let mut left = Vec::new();
        for number in 2_700..2_704 {
            database
                .insert_health_event(&numbered_note(None, number))
                .unwrap();
            left.push(sessionless_notes(&database).0);
        }
        assert_eq!(left, [1_701, 702, 500, 500]);
        assert_eq!(
            sessionless_notes(&database),
            (500, "note-2204".to_string(), "note-2703".to_string())
        );
    }

    #[test]
    fn health_event_pages_are_bounded_stable_and_non_overlapping() {
        let database = test_database();
        database
            .create_session(&sample_session("session-health-page"))
            .unwrap();
        for sequence in 0..5 {
            database
                .add_health_event(
                    Some("session-health-page"),
                    HealthLevel::Info,
                    &format!("health-{sequence}"),
                    "Health fixture.",
                )
                .unwrap();
        }

        let newest = database
            .list_health_events_page("session-health-page", None, 2)
            .unwrap();
        let older = database
            .list_health_events_page("session-health-page", newest.next_cursor.as_deref(), 2)
            .unwrap();
        assert_eq!(newest.events.len(), 2);
        assert_eq!(older.events.len(), 2);
        assert!(newest.next_cursor.is_some());
        assert!(
            newest
                .events
                .iter()
                .all(|event| !older.events.iter().any(|older| older.id == event.id))
        );

        let capped = database
            .list_health_events_page("session-health-page", None, usize::MAX)
            .unwrap();
        assert_eq!(capped.events.len(), 5);
        assert!(
            database
                .list_health_events_page("session-health-page", Some("invalid"), 2)
                .unwrap_err()
                .to_string()
                .contains("cursor")
        );
    }

    #[test]
    fn session_log_pages_are_bounded_stable_and_non_overlapping() {
        let database = test_database();
        database
            .create_session(&sample_session("session-log-page"))
            .unwrap();
        for sequence in 0..5 {
            database
                .add_session_log(
                    "session-log-page",
                    HealthLevel::Info,
                    &format!("log-{sequence}"),
                    "Log fixture.",
                    None,
                )
                .unwrap();
        }

        let newest = database
            .list_session_logs_page("session-log-page", None, 2)
            .unwrap();
        let older = database
            .list_session_logs_page("session-log-page", newest.next_cursor.as_deref(), 2)
            .unwrap();
        assert_eq!(newest.entries.len(), 2);
        assert_eq!(older.entries.len(), 2);
        assert!(
            newest
                .entries
                .iter()
                .all(|entry| !older.entries.iter().any(|older| older.id == entry.id))
        );
    }

    #[test]
    fn ai_artifact_pages_are_bounded_stable_and_non_overlapping() {
        let database = test_database();
        database
            .create_session(&sample_session("session-artifact-page"))
            .unwrap();
        for sequence in 0..5 {
            database
                .save_ai_artifact(
                    "session-artifact-page",
                    AiArtifactKind::Summary,
                    AiArtifactStatus::Ready,
                    serde_json::json!({ "sequence": sequence }),
                    None,
                )
                .unwrap();
        }

        let newest = database
            .list_ai_artifacts_page("session-artifact-page", None, 2)
            .unwrap();
        let older = database
            .list_ai_artifacts_page("session-artifact-page", newest.next_cursor.as_deref(), 2)
            .unwrap();
        assert_eq!(newest.artifacts.len(), 2);
        assert_eq!(older.artifacts.len(), 2);
        assert!(
            newest
                .artifacts
                .iter()
                .all(|artifact| !older.artifacts.iter().any(|older| older.id == artifact.id))
        );
    }

    #[test]
    fn stored_kick_rows_with_raw_emote_tokens_load_with_emote_fragments() {
        let database = test_database();
        database
            .create_session(&sample_session("session-1"))
            .unwrap();
        // Saved before plan 085: the raw token and no fragments.
        let raw = "hi [emote:1579033:emojiAstonished]";
        let mut kick = sample_live_chat_message("session-1", 1);
        kick.platform = StreamPlatform::Kick;
        kick.message_text = raw.to_string();
        kick.fragments = Vec::new();
        database.save_live_chat_message(&kick).unwrap();
        // The same text from another platform is not Kick's syntax.
        let mut twitch = sample_live_chat_message("session-1", 2);
        twitch.platform = StreamPlatform::Twitch;
        twitch.message_text = raw.to_string();
        twitch.fragments = Vec::new();
        database.save_live_chat_message(&twitch).unwrap();

        let messages = database.list_live_chat_messages("session-1").unwrap();
        let kick = messages
            .iter()
            .find(|message| message.platform == StreamPlatform::Kick)
            .unwrap();
        assert_eq!(kick.message_text, "hi emojiAstonished");
        assert_eq!(kick.fragments.len(), 2);
        assert_eq!(
            kick.fragments[1].image_url.as_deref(),
            Some("https://files.kick.com/emotes/1579033/fullsize")
        );
        let twitch = messages
            .iter()
            .find(|message| message.platform == StreamPlatform::Twitch)
            .unwrap();
        assert_eq!(twitch.message_text, raw);
        assert!(twitch.fragments.is_empty());
    }

    #[test]
    fn stored_twitch_gif_fragments_round_trip_with_their_url() {
        // Plan 155: History replays a GIF Keyboard row with its image; a row
        // stored before the plan (type `gif`, no URL) stays its title.
        let database = test_database();
        database
            .create_session(&sample_session("session-1"))
            .unwrap();
        let mut with_url = sample_live_chat_message("session-1", 1);
        with_url.platform = StreamPlatform::Twitch;
        with_url.message_text = "[Y A Y Yes GIF]".to_string();
        with_url.fragments = vec![LiveChatMessageFragment {
            fragment_type: "gif".to_string(),
            text: "[Y A Y Yes GIF]".to_string(),
            image_url: Some("https://media2.giphy.com/media/a/giphy.gif".to_string()),
            zero_width: false,
        }];
        database.save_live_chat_message(&with_url).unwrap();
        let mut without_url = sample_live_chat_message("session-1", 2);
        without_url.platform = StreamPlatform::Twitch;
        without_url.message_text = "[Clap GIF]".to_string();
        without_url.fragments = vec![LiveChatMessageFragment {
            fragment_type: "gif".to_string(),
            text: "[Clap GIF]".to_string(),
            image_url: None,
            zero_width: false,
        }];
        database.save_live_chat_message(&without_url).unwrap();

        let messages = database.list_live_chat_messages("session-1").unwrap();
        assert_eq!(messages[0].fragments, with_url.fragments);
        assert_eq!(messages[1].fragments, without_url.fragments);
        assert_eq!(messages[1].message_text, "[Clap GIF]");
    }

    #[test]
    fn live_chat_messages_round_trip_and_count_on_session_summary() {
        let database = test_database();
        database
            .create_session(&sample_session("session-1"))
            .unwrap();

        let error = database
            .save_live_chat_message(&sample_live_chat_message("missing-session", 9))
            .unwrap_err();
        assert!(error.to_string().contains("missing session"));
        database
            .save_live_chat_message(&sample_live_chat_message("session-1", 1))
            .unwrap();
        let mut updated = sample_live_chat_message("session-1", 1);
        updated.message_text = "edited/deleted text".to_string();
        updated.is_deleted = true;
        database.save_live_chat_message(&updated).unwrap();
        database
            .save_live_chat_message(&sample_live_chat_message("session-1", 2))
            .unwrap();

        let sessions = database.list_sessions(1).unwrap();
        assert_eq!(sessions[0].comment_count, 2);

        let messages = database.list_live_chat_messages("session-1").unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[0].id,
            "session-1:youtube:target-youtube:provider-1"
        );
        assert_eq!(messages[0].message_text, "edited/deleted text");
        assert!(messages[0].is_deleted);
        assert_eq!(messages[1].fragments[0].text, "hello 2");
    }

    #[test]
    fn live_chat_details_reply_and_first_message_round_trip() {
        let database = test_database();
        database
            .create_session(&sample_session("session-details"))
            .unwrap();
        let mut message = sample_live_chat_message("session-details", 1);
        message.details = Some(crate::live_chat::LiveChatEventDetails::Cheer { bits: 1500 });
        message.reply = Some(crate::live_chat::LiveChatReply {
            parent_message_id: "parent".to_string(),
            parent_author_name: "someone".to_string(),
            parent_text: "hi".to_string(),
        });
        message.first_message = true;
        message.author_affiliation = Some(crate::live_chat::LiveChatAuthorAffiliation {
            badge_url: "https://pbs.twimg.com/profile_images/2/neon_normal.jpg".to_string(),
            description: Some("Neon".to_string()),
            url: Some("https://x.com/neondatabase".to_string()),
        });
        database.save_live_chat_message(&message).unwrap();
        let plain = sample_live_chat_message("session-details", 2);
        database.save_live_chat_message(&plain).unwrap();

        let messages = database.list_live_chat_messages("session-details").unwrap();
        assert_eq!(messages[0], message);
        assert_eq!(messages[1].details, None);
        assert_eq!(messages[1].reply, None);
        assert!(!messages[1].first_message);
        assert_eq!(messages[1].author_affiliation, None);
    }

    /// Plan 167: X's verified check survives a reload, each kind and none.
    #[test]
    fn live_chat_author_verified_round_trips() {
        let database = test_database();
        database
            .create_session(&sample_session("session-verified"))
            .unwrap();
        let kinds = [
            Some(LiveChatAuthorVerified::Blue),
            Some(LiveChatAuthorVerified::Business),
            Some(LiveChatAuthorVerified::Government),
            None,
        ];
        for (index, kind) in kinds.iter().enumerate() {
            let mut message = sample_live_chat_message("session-verified", index as u32 + 1);
            message.author_verified = *kind;
            database.save_live_chat_message(&message).unwrap();
        }
        let messages = database
            .list_live_chat_messages("session-verified")
            .unwrap();
        let stored: Vec<_> = messages
            .iter()
            .map(|message| message.author_verified)
            .collect();
        assert_eq!(stored, kinds);
        let fetched = database
            .get_live_chat_message(&messages[1].id)
            .unwrap()
            .unwrap();
        assert_eq!(
            fetched.author_verified,
            Some(LiveChatAuthorVerified::Business)
        );

        // An unknown stored word degrades to no check, never a load failure.
        database
            .lock()
            .unwrap()
            .execute(
                "UPDATE live_chat_messages SET author_verified = 'gold' WHERE id = ?1",
                params![messages[0].id],
            )
            .unwrap();
        let messages = database
            .list_live_chat_messages("session-verified")
            .unwrap();
        assert_eq!(messages[0].author_verified, None);
    }

    #[test]
    fn power_ups_and_redemptions_round_trip_and_only_power_ups_count_as_bits() {
        use crate::live_chat::{PowerUpKind, RedemptionKind};
        let database = test_database();
        database
            .create_session(&sample_session("session-plan-162"))
            .unwrap();
        let mut power_up = sample_live_chat_message("session-plan-162", 1);
        power_up.event_type = LiveChatEventType::PowerUp;
        power_up.details = Some(LiveChatEventDetails::PowerUp {
            bits: 300,
            power_up: PowerUpKind::Celebration,
            emote_name: None,
            title: None,
        });
        let mut redemption = sample_live_chat_message("session-plan-162", 2);
        redemption.event_type = LiveChatEventType::Redemption;
        redemption.details = Some(LiveChatEventDetails::Redemption {
            reward: RedemptionKind::Custom,
            channel_points: 500,
            title: Some("Hydrate".to_string()),
            emote_name: None,
            points_name: None,
        });
        database.save_live_chat_message(&power_up).unwrap();
        database.save_live_chat_message(&redemption).unwrap();

        let messages = database
            .list_live_chat_messages("session-plan-162")
            .unwrap();
        assert_eq!(messages, vec![power_up, redemption]);
        let totals = chat_totals_value(&database, "session-plan-162");
        // Power-ups are bits; points are loyalty, never summed (plan 162, D3).
        assert_eq!(totals["bits"], 300);
        // Activity-only rows are not chat: neither counts as a chatter.
        assert_eq!(totals["chatters"], 0);
    }

    #[test]
    fn viewer_history_reads_back_a_finished_sessions_samples_in_order() {
        let database = test_database();
        database
            .create_session(&sample_session("finished"))
            .unwrap();
        database.create_session(&sample_session("other")).unwrap();
        for (session, total) in [("finished", 10), ("other", 99), ("finished", 25)] {
            let sample = serde_json::json!({
                "sessionId": session,
                "platforms": [{ "platform": "twitch", "count": total }],
                "total": total,
                "at": "2026-09-24T10:00:00Z",
            });
            database
                .add_session_log(
                    session,
                    HealthLevel::Info,
                    crate::viewer_stats::VIEWER_SAMPLE_LOG_CODE,
                    &sample.to_string(),
                    None,
                )
                .unwrap();
            // created_at has sub-second precision; keep the rows ordered.
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        database
            .add_session_log(
                "finished",
                HealthLevel::Info,
                crate::viewer_stats::VIEWER_SAMPLE_LOG_CODE,
                "not json",
                None,
            )
            .unwrap();
        database
            .add_session_log("finished", HealthLevel::Warn, "other-code", "{}", None)
            .unwrap();

        let history = crate::viewer_stats::session_viewer_history(&database, "finished").unwrap();
        let totals: Vec<u64> = history.iter().map(|sample| sample.total).collect();
        assert_eq!(totals, vec![10, 25]);
    }

    #[test]
    fn returning_authors_are_the_ones_seen_in_an_earlier_session() {
        let database = test_database();
        database.create_session(&sample_session("earlier")).unwrap();
        database.create_session(&sample_session("current")).unwrap();
        let mut earlier = sample_live_chat_message("earlier", 1);
        earlier.author_id = Some("regular".to_string());
        database.save_live_chat_message(&earlier).unwrap();
        let mut current = sample_live_chat_message("current", 2);
        current.author_id = Some("newcomer".to_string());
        database.save_live_chat_message(&current).unwrap();

        let platform = earlier.platform;
        let returning = database
            .live_chat_returning_authors(
                "current",
                &[
                    (platform, "regular".to_string()),
                    (platform, "newcomer".to_string()),
                    (platform, "stranger".to_string()),
                ],
            )
            .unwrap();
        let expected = format!("{}:regular", stream_platform_id(platform));
        assert_eq!(returning, HashSet::from([expected]));
    }

    #[test]
    fn live_chat_batch_persistence_and_cursor_pages_are_bounded_and_stable() {
        let database = test_database();
        database
            .create_session(&sample_session("session-page"))
            .unwrap();
        let messages = (1..=5)
            .map(|sequence| sample_live_chat_message("session-page", sequence))
            .collect::<Vec<_>>();
        database.save_live_chat_messages(&messages).unwrap();

        let newest = database
            .list_live_chat_messages_page("session-page", None, 2)
            .unwrap();
        assert_eq!(
            newest
                .messages
                .iter()
                .map(|message| message.provider_message_id.as_str())
                .collect::<Vec<_>>(),
            vec!["provider-4", "provider-5"]
        );
        let older = database
            .list_live_chat_messages_page("session-page", newest.next_cursor.as_deref(), 2)
            .unwrap();
        assert_eq!(
            older
                .messages
                .iter()
                .map(|message| message.provider_message_id.as_str())
                .collect::<Vec<_>>(),
            vec!["provider-2", "provider-3"]
        );
        let oldest = database
            .list_live_chat_messages_page("session-page", older.next_cursor.as_deref(), 200)
            .unwrap();
        assert_eq!(oldest.messages.len(), 1);
        assert_eq!(oldest.messages[0].provider_message_id, "provider-1");
        assert!(oldest.next_cursor.is_none());

        let error = database
            .list_live_chat_messages_page("session-page", Some("not-a-cursor"), 2)
            .unwrap_err();
        assert!(error.to_string().contains("cursor"));
    }

    #[test]
    fn chat_send_operations_round_trip_and_recover_without_retrying() {
        let database = test_database();
        database
            .create_session(&sample_session("session-1"))
            .unwrap();
        let operation = CommentsSendOperation {
            id: "5b0d17a0-8a49-4ef7-a187-6b115ec9cc48".to_string(),
            session_id: "session-1".to_string(),
            text: "hello all".to_string(),
            phase: CommentsSendOperationPhase::Sending,
            destinations: vec![DestinationDelivery {
                destination_id: "twitch".to_string(),
                platform: StreamPlatform::Twitch,
                phase: DestinationDeliveryPhase::Pending,
                provider_message_id: None,
                reason: None,
            }],
            created_at: "2026-07-10T00:00:00Z".to_string(),
            updated_at: "2026-07-10T00:00:00Z".to_string(),
        };
        database.save_chat_send_operation(&operation).unwrap();
        assert_eq!(
            database.get_chat_send_operation(&operation.id).unwrap(),
            Some(operation.clone())
        );

        assert_eq!(
            database.reconcile_orphaned_chat_send_operations().unwrap(),
            1
        );
        let recovered = database
            .get_chat_send_operation(&operation.id)
            .unwrap()
            .unwrap();
        assert_eq!(recovered.phase, CommentsSendOperationPhase::DeliveryUnknown);
        assert_eq!(
            recovered.destinations[0].phase,
            DestinationDeliveryPhase::TimedOutUnknown
        );
        assert_eq!(
            recovered.destinations[0].reason.as_deref(),
            Some("interrupted-before-confirmation")
        );
        assert_eq!(
            database.list_chat_send_operations("session-1").unwrap(),
            vec![recovered]
        );
    }

    #[test]
    fn latest_chat_send_operation_stays_single_row_with_high_cardinality_history() {
        let database = test_database();
        database
            .create_session(&sample_session("session-many-operations"))
            .unwrap();

        for index in 0..1_024 {
            let operation = CommentsSendOperation {
                id: format!("operation-{index:04}"),
                session_id: "session-many-operations".to_string(),
                text: format!("message {index}"),
                phase: CommentsSendOperationPhase::Sent,
                destinations: Vec::new(),
                created_at: "2026-07-18T00:00:00Z".to_string(),
                updated_at: "2026-07-18T00:00:00Z".to_string(),
            };
            database.save_chat_send_operation(&operation).unwrap();
        }

        let latest = database
            .latest_chat_send_operation("session-many-operations")
            .unwrap()
            .unwrap();
        assert_eq!(latest.id, "operation-1023");
        assert_eq!(latest.text, "message 1023");
        assert!(
            database
                .latest_chat_send_operation("missing-session")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn same_provider_message_id_is_distinct_across_sessions() {
        let database = test_database();
        for session_id in ["session-1", "session-2"] {
            database
                .create_session(&sample_session(session_id))
                .unwrap();
            database
                .save_live_chat_message(&sample_live_chat_message(session_id, 1))
                .unwrap();
        }
        let first = database.list_live_chat_messages("session-1").unwrap();
        let second = database.list_live_chat_messages("session-2").unwrap();
        assert_ne!(first[0].id, second[0].id);
        assert_eq!(first[0].provider_message_id, second[0].provider_message_id);
    }

    #[test]
    fn reused_global_chat_id_must_not_correct_another_session() {
        let database = test_database();
        for session_id in ["session-1", "session-2"] {
            database
                .create_session(&sample_session(session_id))
                .unwrap();
        }
        let mut first = sample_live_chat_message("session-1", 1);
        first.id = "youtube:legacy-provider-id".to_string();
        first.details = Some(crate::live_chat::LiveChatEventDetails::Cheer { bits: 100 });
        let mut second = sample_live_chat_message("session-2", 1);
        second.id = first.id.clone();
        second.details = Some(crate::live_chat::LiveChatEventDetails::Cheer { bits: 900 });
        database.save_live_chat_message(&first).unwrap();
        let error = database.save_live_chat_message(&second).unwrap_err();
        assert!(
            error
                .downcast_ref::<ConflictingLiveChatIdentity>()
                .is_some()
        );
        assert_eq!(
            database.list_live_chat_messages("session-1").unwrap(),
            vec![first]
        );
        assert!(
            database
                .list_live_chat_messages("session-2")
                .unwrap()
                .is_empty()
        );
    }

    fn chat_totals_value(database: &Database, session_id: &str) -> serde_json::Value {
        serde_json::to_value(database.session_chat_totals(session_id).unwrap().unwrap()).unwrap()
    }

    #[test]
    fn shared_high_risk_contract_fixture_matches_session_chat_totals() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../protocol-fixtures/high-risk-contracts.json"
        ))
        .unwrap();
        for field in ["available", "legacy"] {
            let wire = fixture["sessionChatTotals"][field].clone();
            let parsed: SessionChatTotals = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), wire);
        }
        let params: SessionChatTotalsParams =
            serde_json::from_value(fixture["sessionChatTotals"]["params"].clone()).unwrap();
        assert_eq!(params.session_id, "session-fixture");
        for invalid in [
            serde_json::json!({"sessionId":""}),
            serde_json::json!({"sessionId":"s","extra":true}),
        ] {
            assert!(serde_json::from_value::<SessionChatTotalsParams>(invalid).is_err());
        }
        for invalid in [
            serde_json::json!(null),
            serde_json::json!(-1),
            serde_json::json!(1.5),
            serde_json::json!(9_007_199_254_740_992_u64),
        ] {
            let mut wire = fixture["sessionChatTotals"]["available"].clone();
            wire["revision"] = invalid;
            assert!(serde_json::from_value::<SessionChatTotals>(wire).is_err());
        }
        let mut repeated = fixture["sessionChatTotals"]["available"].clone();
        repeated["platforms"] = serde_json::json!(["twitch", "twitch"]);
        assert!(serde_json::from_value::<SessionChatTotals>(repeated).is_err());
        let mut unknown = fixture["sessionChatTotals"]["available"].clone();
        unknown["messages"] = serde_json::json!([]);
        assert!(serde_json::from_value::<SessionChatTotals>(unknown).is_err());
    }

    fn support_message(
        session_id: &str,
        sequence: u32,
        kind: SubscriptionKind,
        group: Option<&str>,
        count: u32,
    ) -> LiveChatMessage {
        let mut row = sample_live_chat_message(session_id, sequence);
        row.platform = StreamPlatform::Twitch;
        row.id = live_chat_message_id(
            session_id,
            row.platform,
            row.target_id.as_deref(),
            &row.provider_message_id,
        );
        row.event_type = LiveChatEventType::Membership;
        row.details = Some(LiveChatEventDetails::Subscription {
            subscription: kind,
            tier: None,
            is_prime: false,
            months: None,
            streak_months: None,
            gift_count: Some(count),
            recipient_name: None,
            community_gift_id: group.map(str::to_string),
        });
        row
    }

    #[test]
    fn session_chat_totals_survive_more_than_five_thousand_rows_and_reopen() {
        let directory =
            std::env::temp_dir().join(format!("videorc-chat-totals-{}", Uuid::new_v4()));
        let path = directory.join("fixture.sqlite");
        let database = Database::open_file_for_tests(&path);
        database
            .create_session(&sample_session("whole-session"))
            .unwrap();
        assert_eq!(
            chat_totals_value(&database, "whole-session")["messageCount"],
            0
        );
        let sub = support_message("whole-session", 1, SubscriptionKind::Sub, None, 1);
        let mut tip = sample_live_chat_message("whole-session", 2);
        tip.author_id = Some("early-tipper".to_string());
        tip.event_type = LiveChatEventType::Paid;
        tip.details = Some(LiveChatEventDetails::SuperChat {
            amount_micros: 20_000_000,
            currency: "USD".to_string(),
            amount_display: "$20".to_string(),
            tier: None,
        });
        let mut bits = support_message("whole-session", 3, SubscriptionKind::Sub, None, 1);
        bits.event_type = LiveChatEventType::Paid;
        bits.details = Some(LiveChatEventDetails::Cheer { bits: 1500 });
        let mut rows = vec![sub, tip, bits];
        for sequence in 4..6004 {
            let mut row = sample_live_chat_message("whole-session", sequence);
            row.platform = StreamPlatform::X;
            row.id = live_chat_message_id(
                "whole-session",
                row.platform,
                row.target_id.as_deref(),
                &row.provider_message_id,
            );
            row.received_at = (chrono::DateTime::parse_from_rfc3339("2026-06-06T00:00:00Z")
                .unwrap()
                + chrono::Duration::seconds(i64::from(sequence)))
            .to_rfc3339();
            row.published_at = row.received_at.clone();
            rows.push(row);
        }
        database.save_live_chat_messages(&rows).unwrap();
        let totals = chat_totals_value(&database, "whole-session");
        assert_eq!(totals["messageCount"], 6003);
        assert_eq!(totals["chatters"], 6002);
        assert_eq!(totals["supporters"], 1);
        assert_eq!(totals["bits"], 1500);
        assert_eq!(
            totals["tips"],
            serde_json::json!([{ "currency": "USD", "amountMicros": 20_000_000 }])
        );
        assert_eq!(
            totals["platforms"],
            serde_json::json!(["twitch", "youtube", "x"])
        );
        assert_eq!(
            database
                .list_live_chat_messages_recent("whole-session", 5000)
                .unwrap()
                .len(),
            5000
        );
        database.save_live_chat_messages(&rows).unwrap();
        assert_eq!(
            chat_totals_value(&database, "whole-session"),
            totals,
            "persisted duplicate redelivery does not increase totals or revision"
        );
        drop(database);
        let reopened = Database::open_file_for_tests(&path);
        assert_eq!(chat_totals_value(&reopened, "whole-session"), totals);
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn session_chat_totals_correct_gifts_tips_and_chatter_references_transactionally() {
        let database = test_database();
        database
            .create_session(&sample_session("corrections"))
            .unwrap();
        let child = support_message(
            "corrections",
            1,
            SubscriptionKind::SubGift,
            Some("group"),
            1,
        );
        let mut parent = support_message(
            "corrections",
            2,
            SubscriptionKind::CommunitySubGift,
            Some("group"),
            5,
        );
        database.save_live_chat_message(&child).unwrap();
        assert_eq!(chat_totals_value(&database, "corrections")["supporters"], 1);
        database.save_live_chat_message(&parent).unwrap();
        assert_eq!(chat_totals_value(&database, "corrections")["supporters"], 5);
        parent.details = Some(LiveChatEventDetails::Subscription {
            subscription: SubscriptionKind::CommunitySubGift,
            tier: None,
            is_prime: false,
            months: None,
            streak_months: None,
            gift_count: Some(3),
            recipient_name: None,
            community_gift_id: Some("group".to_string()),
        });
        database.save_live_chat_message(&parent).unwrap();
        assert_eq!(chat_totals_value(&database, "corrections")["supporters"], 3);
        parent.is_deleted = true;
        parent.details = None;
        parent.fragments.clear();
        parent.message_text = "removed".to_string();
        database.save_live_chat_message(&parent).unwrap();
        let late_child = support_message(
            "corrections",
            3,
            SubscriptionKind::SubGift,
            Some("group"),
            1,
        );
        database.save_live_chat_message(&late_child).unwrap();
        assert_eq!(
            chat_totals_value(&database, "corrections")["supporters"],
            0,
            "known deleted parents keep suppressing late children"
        );
        let ledger: String = database
            .lock()
            .unwrap()
            .query_row(
                "SELECT contribution_json FROM live_chat_contributions WHERE message_id = ?1",
                params![parent.id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            !ledger.contains("removed")
                && !ledger.contains("recipient")
                && !ledger.contains("message_text")
        );
        let mut paid = sample_live_chat_message("corrections", 4);
        paid.event_type = LiveChatEventType::Paid;
        paid.details = Some(LiveChatEventDetails::SuperChat {
            amount_micros: 20_000_000,
            currency: "USD".to_string(),
            amount_display: "$20".to_string(),
            tier: None,
        });
        let mut ordinary = sample_live_chat_message("corrections", 5);
        ordinary.author_id = paid.author_id.clone();
        database
            .save_live_chat_messages(&[paid.clone(), ordinary.clone()])
            .unwrap();
        assert_eq!(chat_totals_value(&database, "corrections")["chatters"], 1);
        paid.details = Some(LiveChatEventDetails::SuperSticker {
            amount_micros: 5_000_000,
            currency: "EUR".to_string(),
            amount_display: "€5".to_string(),
            alt_text: None,
        });
        database.save_live_chat_message(&paid).unwrap();
        assert_eq!(
            chat_totals_value(&database, "corrections")["tips"],
            serde_json::json!([{ "currency": "EUR", "amountMicros": 5_000_000 }])
        );
        paid.is_deleted = true;
        paid.details = None;
        paid.fragments.clear();
        paid.message_text = "removed".to_string();
        database.save_live_chat_message(&paid).unwrap();
        assert_eq!(chat_totals_value(&database, "corrections")["chatters"], 1);
        ordinary.is_deleted = true;
        ordinary.details = None;
        database.save_live_chat_message(&ordinary).unwrap();
        assert_eq!(chat_totals_value(&database, "corrections")["chatters"], 0);
        assert_eq!(
            chat_totals_value(&database, "corrections")["tips"],
            serde_json::json!([])
        );
        assert_eq!(
            chat_totals_value(&database, "corrections")["messageCount"],
            5,
            "row counts include tombstones once"
        );
        let before = chat_totals_value(&database, "corrections");
        let mut replay = paid.clone();
        replay.is_deleted = false;
        let outcome = database.save_live_chat_messages(&[replay]).unwrap();
        assert_eq!(outcome, vec![paid]);
        assert_eq!(chat_totals_value(&database, "corrections"), before);
    }

    #[test]
    fn session_chat_totals_wire_bounds_match_typescript_utf16_units() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../protocol-fixtures/high-risk-contracts.json"
        ))
        .unwrap();
        let mut wire = fixture["sessionChatTotals"]["available"].clone();
        wire["sessionId"] = serde_json::json!("😀".repeat(2048));
        wire["tips"] = serde_json::json!([{ "currency": "😀".repeat(32), "amountMicros": 1 }]);
        assert!(serde_json::from_value::<SessionChatTotals>(wire.clone()).is_ok());
        assert!(
            serde_json::from_value::<SessionChatTotalsParams>(
                serde_json::json!({"sessionId": "😀".repeat(2048)})
            )
            .is_ok()
        );
        wire["sessionId"] = serde_json::json!("😀".repeat(2049));
        assert!(serde_json::from_value::<SessionChatTotals>(wire).is_err());
        let mut currency = fixture["sessionChatTotals"]["available"].clone();
        currency["tips"] = serde_json::json!([{ "currency": "😀".repeat(33), "amountMicros": 1 }]);
        assert!(serde_json::from_value::<SessionChatTotals>(currency).is_err());
    }

    #[test]
    fn session_chat_totals_do_not_group_empty_gift_ids() {
        let database = test_database();
        database
            .create_session(&sample_session("empty-group"))
            .unwrap();
        let parent = support_message(
            "empty-group",
            1,
            SubscriptionKind::CommunitySubGift,
            Some(""),
            5,
        );
        let child = support_message("empty-group", 2, SubscriptionKind::SubGift, Some(""), 1);
        database.save_live_chat_messages(&[parent, child]).unwrap();
        assert_eq!(
            chat_totals_value(&database, "empty-group")["supporters"],
            6,
            "empty group IDs do not suppress independently counted children"
        );
    }

    #[test]
    fn session_chat_totals_preserve_zero_tip_currency_until_last_active_reference_retires() {
        let database = test_database();
        database
            .create_session(&sample_session("zero-tip"))
            .unwrap();
        let mut zero = sample_live_chat_message("zero-tip", 1);
        zero.event_type = LiveChatEventType::Paid;
        zero.details = Some(LiveChatEventDetails::SuperChat {
            amount_micros: 0,
            currency: "USD".to_string(),
            amount_display: "$0".to_string(),
            tier: None,
        });
        database.save_live_chat_message(&zero).unwrap();
        assert_eq!(
            chat_totals_value(&database, "zero-tip")["tips"],
            serde_json::json!([{ "currency":"USD", "amountMicros":0 }])
        );
        let before = chat_totals_value(&database, "zero-tip");
        database.save_live_chat_message(&zero).unwrap();
        assert_eq!(chat_totals_value(&database, "zero-tip"), before);
        let mut positive = sample_live_chat_message("zero-tip", 2);
        positive.event_type = LiveChatEventType::Paid;
        positive.details = Some(LiveChatEventDetails::SuperSticker {
            amount_micros: 5_000_000,
            currency: "USD".to_string(),
            amount_display: "$5".to_string(),
            alt_text: None,
        });
        database.save_live_chat_message(&positive).unwrap();
        positive.is_deleted = true;
        positive.details = None;
        database.save_live_chat_message(&positive).unwrap();
        assert_eq!(
            chat_totals_value(&database, "zero-tip")["tips"],
            serde_json::json!([{ "currency":"USD", "amountMicros":0 }])
        );
        zero.details = Some(LiveChatEventDetails::SuperChat {
            amount_micros: 0,
            currency: "EUR".to_string(),
            amount_display: "€0".to_string(),
            tier: None,
        });
        database.save_live_chat_message(&zero).unwrap();
        assert_eq!(
            chat_totals_value(&database, "zero-tip")["tips"],
            serde_json::json!([{ "currency":"EUR", "amountMicros":0 }])
        );
        zero.is_deleted = true;
        zero.details = None;
        database.save_live_chat_message(&zero).unwrap();
        assert_eq!(
            chat_totals_value(&database, "zero-tip")["tips"],
            serde_json::json!([])
        );
        assert_eq!(chat_totals_value(&database, "zero-tip")["messageCount"], 2);
        let references: i64 = database
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM session_chat_currencies WHERE session_id = 'zero-tip'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(references, 0);
    }

    #[test]
    fn session_chat_totals_refuse_unsafe_sum_without_partial_rows_or_accounting() {
        let database = test_database();
        database
            .create_session(&sample_session("unsafe-sum"))
            .unwrap();
        let mut first = sample_live_chat_message("unsafe-sum", 1);
        first.details = Some(LiveChatEventDetails::Cheer {
            bits: MAX_CHAT_TOTAL,
        });
        database.save_live_chat_message(&first).unwrap();
        let before = chat_totals_value(&database, "unsafe-sum");
        let mut over = sample_live_chat_message("unsafe-sum", 3);
        over.details = Some(LiveChatEventDetails::Cheer { bits: 1 });
        let prefix = sample_live_chat_message("unsafe-sum", 2);
        assert!(database.save_live_chat_messages(&[prefix, over]).is_err());
        assert_eq!(chat_totals_value(&database, "unsafe-sum"), before);
        assert_eq!(
            database.list_live_chat_messages("unsafe-sum").unwrap(),
            vec![first]
        );
    }

    #[test]
    fn session_chat_totals_fail_closed_for_every_conflicting_identity_and_batch_prefix() {
        let database = test_database();
        database.create_session(&sample_session("owner")).unwrap();
        database.create_session(&sample_session("other")).unwrap();
        let original = sample_live_chat_message("owner", 1);
        database.save_live_chat_message(&original).unwrap();
        let before = chat_totals_value(&database, "owner");
        for field in ["session", "platform", "target", "provider"] {
            let mut conflict = original.clone();
            match field {
                "session" => conflict.session_id = "other".to_string(),
                "platform" => conflict.platform = StreamPlatform::Twitch,
                "target" => conflict.target_id = None,
                _ => conflict.provider_message_id = "different".to_string(),
            }
            let fresh = sample_live_chat_message("other", 2);
            assert!(
                database
                    .save_live_chat_messages(&[fresh, conflict])
                    .is_err()
            );
            assert_eq!(
                database.list_live_chat_messages("owner").unwrap(),
                vec![original.clone()]
            );
            assert!(
                database
                    .list_live_chat_messages("other")
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(chat_totals_value(&database, "owner"), before);
            assert_eq!(
                chat_totals_value(&database, "other"),
                serde_json::to_value(SessionChatTotals::empty("other")).unwrap()
            );
        }
    }

    #[test]
    fn session_chat_totals_leave_pre_ledger_history_unavailable_without_backfill() {
        let database = test_database();
        database.create_session(&sample_session("legacy")).unwrap();
        database
            .save_live_chat_message(&sample_live_chat_message("legacy", 1))
            .unwrap();
        database.lock().unwrap().execute_batch("DROP TABLE live_chat_contributions; DROP TABLE session_chat_authors; DROP TABLE session_chat_currencies; DROP TABLE session_chat_gifts; DROP TABLE session_chat_totals;").unwrap();
        database.migrate().unwrap();
        assert_eq!(
            database.session_chat_totals("legacy").unwrap(),
            Some(SessionChatTotals::LegacyUnavailable {
                session_id: "legacy".to_string()
            })
        );
        database.ensure_fake_live_chat_session("legacy").unwrap();
        database
            .save_live_chat_message(&sample_live_chat_message("legacy", 2))
            .unwrap();
        assert_eq!(
            chat_totals_value(&database, "legacy")["status"],
            "legacy-unavailable"
        );
        assert_eq!(database.list_live_chat_messages("legacy").unwrap().len(), 2);
        database
            .ensure_fake_live_chat_session("fresh-fake")
            .unwrap();
        assert_eq!(
            chat_totals_value(&database, "fresh-fake"),
            serde_json::to_value(SessionChatTotals::empty("fresh-fake")).unwrap()
        );
    }

    #[test]
    fn session_recording_path_stays_on_the_original_container() {
        let database = test_database();
        database
            .create_session(&sample_session("session-1"))
            .unwrap();

        assert_eq!(
            database
                .session_recording_path("session-1")
                .unwrap()
                .as_deref(),
            Some("/tmp/videorc-test.mkv")
        );

        database
            .finish_session(
                "session-1",
                "completed",
                None,
                Some("/tmp/videorc-test.mp4".to_string()),
                None,
            )
            .unwrap();

        assert_eq!(
            database
                .session_recording_path("session-1")
                .unwrap()
                .as_deref(),
            Some("/tmp/videorc-test.mkv")
        );
    }

    #[test]
    fn session_media_candidates_lists_all_paths_in_preference_order() {
        let database = test_database();
        database
            .create_session(&sample_session("session-1"))
            .unwrap();

        // Before the mp4 export exists: only the original container.
        assert_eq!(
            database.session_media_candidates("session-1").unwrap(),
            vec!["/tmp/videorc-test.mkv".to_string()]
        );

        database
            .finish_session(
                "session-1",
                "completed",
                None,
                Some("/tmp/videorc-test.mp4".to_string()),
                None,
            )
            .unwrap();

        // mp4 preferred, but the original stays available as a fallback for
        // callers that check disk existence (AI extraction).
        assert_eq!(
            database.session_media_candidates("session-1").unwrap(),
            vec![
                "/tmp/videorc-test.mp4".to_string(),
                "/tmp/videorc-test.mkv".to_string()
            ]
        );

        assert!(
            database
                .session_media_candidates("missing-session")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn session_summary_includes_saved_final_diagnostics() {
        let database = test_database();
        database
            .create_session(&sample_session("session-1"))
            .unwrap();

        let mut diagnostics = crate::diagnostics::starting_diagnostics("session-1", 30, "record");
        diagnostics.encoder_bridge_repeated_frames = 4;
        diagnostics.encoder_bridge_repeated_frame_bursts = 1;
        diagnostics.encoder_bridge_max_repeated_frame_run = 3;
        diagnostics.recording_at_risk = true;
        diagnostics
            .recording_risk_reasons
            .push("4 duplicate frame(s) re-fed to the encoder".to_string());
        database
            .save_session_diagnostics("session-1", &diagnostics)
            .unwrap();

        let sessions = database.list_sessions(1).unwrap();
        let final_diagnostics = sessions[0]
            .final_diagnostics
            .as_ref()
            .expect("final diagnostics");
        assert_eq!(final_diagnostics.session_id.as_deref(), Some("session-1"));
        assert_eq!(final_diagnostics.encoder_bridge_repeated_frames, 4);
        assert!(final_diagnostics.recording_at_risk);
        assert_eq!(
            final_diagnostics.recording_risk_reasons,
            vec!["4 duplicate frame(s) re-fed to the encoder".to_string()]
        );
    }

    #[test]
    fn terminal_session_writes_reject_a_missing_row() {
        let database = test_database();
        let diagnostics = crate::diagnostics::starting_diagnostics("missing", 30, "record");

        assert!(
            database
                .finish_session("missing", "completed", None, None, None)
                .unwrap_err()
                .to_string()
                .contains("row is missing")
        );
        assert!(
            database
                .save_session_diagnostics("missing", &diagnostics)
                .unwrap_err()
                .to_string()
                .contains("row is missing")
        );
    }

    #[test]
    fn finalization_commits_metadata_and_diagnostics_together() {
        let database = test_database();
        database
            .create_session(&sample_session("session-1"))
            .unwrap();
        let mut diagnostics = crate::diagnostics::starting_diagnostics("session-1", 30, "record");
        diagnostics.recording_at_risk = true;
        let finalization = SessionFinalization::new(
            "session-1",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some("/tmp/videorc-test.mp4".to_string()),
            Some(12_345),
            &diagnostics,
        )
        .unwrap();

        database
            .finalize_session_with_diagnostics(&finalization)
            .unwrap();

        let session = database.list_sessions(1).unwrap().remove(0);
        assert_eq!(session.status, "completed");
        assert_eq!(session.duration_ms, Some(12_345));
        assert_eq!(session.mp4_path.as_deref(), Some("/tmp/videorc-test.mp4"));
        assert!(session.final_diagnostics.unwrap().recording_at_risk);
    }

    #[test]
    fn startup_replays_a_persisted_finalization_recovery() {
        let (_dir, database, database_path) = file_database();
        database
            .create_session(&sample_session("session-recovery"))
            .unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-recovery", 30, "record");
        let finalization = SessionFinalization::new(
            "session-recovery",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some("/tmp/recovered.mp4".to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap();
        let recovery_path = database
            .persist_session_finalization_recovery(&finalization)
            .unwrap();
        drop(database);

        let reopened = Database {
            conn: Arc::new(Mutex::new(Connection::open(&database_path).unwrap())),
            path: database_path.clone(),
            busy: Arc::default(),
        };
        reopened.migrate().unwrap();
        let summary = reopened
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!recovery_path.exists());
        let session = reopened.list_sessions(1).unwrap().remove(0);
        assert_eq!(session.status, "completed");
        assert_eq!(session.duration_ms, Some(9_876));
        assert_eq!(session.mp4_path.as_deref(), Some("/tmp/recovered.mp4"));

        drop(reopened);
        std::fs::remove_dir_all(database_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn startup_replays_write_ahead_intent_before_mp4_export_as_owned_mkv() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let staging = directory.join(".recording.partial.mp4");
        let preferred_mp4 = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        let output_identity = capture_session_file_identity(&output).unwrap();
        let mut session = sample_session("session-before-export");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-before-export", 30, "record");
        let intent = SessionFinalization::new(
            "session-before-export",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(preferred_mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            output_identity,
            Some(staging.display().to_string()),
            None,
            false,
        );
        database
            .persist_session_finalization_recovery(&intent)
            .unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        let session = database.list_sessions(1).unwrap().remove(0);
        assert_eq!(session.status, "completed");
        assert_eq!(session.mp4_path, None);
        assert_eq!(std::fs::read(&output).unwrap(), b"authoritative mkv");
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_cleans_owned_mp4_directory_after_crash_before_ffmpeg_writes() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let preferred_mp4 = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        let (staging_directory, staging, cleanup_directory, directory_identity) =
            create_owned_mp4_staging_directory(directory, "before-write", None);
        assert!(!staging.exists(), "FFmpeg child must start absent for -n");

        let mut session = sample_session("session-before-ffmpeg-write");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-before-ffmpeg-write", 30, "record");
        let intent = SessionFinalization::new(
            "session-before-ffmpeg-write",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(preferred_mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            capture_session_file_identity(&output).unwrap(),
            Some(staging.display().to_string()),
            None,
            false,
        )
        .with_mp4_staging_directory_ownership(
            staging_directory.display().to_string(),
            directory_identity,
            cleanup_directory.display().to_string(),
        );
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!recovery.exists());
        assert!(!staging_directory.exists());
        assert!(!cleanup_directory.exists());
        assert_eq!(std::fs::read(&output).unwrap(), b"authoritative mkv");
        assert_eq!(database.list_sessions(1).unwrap()[0].mp4_path, None);
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_cleans_owned_mp4_directory_after_crash_during_ffmpeg_write() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let preferred_mp4 = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        let (staging_directory, staging, cleanup_directory, directory_identity) =
            create_owned_mp4_staging_directory(
                directory,
                "during-write",
                Some(b"interrupted ffmpeg bytes"),
            );

        let mut session = sample_session("session-during-ffmpeg-write");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-during-ffmpeg-write", 30, "record");
        let intent = SessionFinalization::new(
            "session-during-ffmpeg-write",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(preferred_mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            capture_session_file_identity(&output).unwrap(),
            Some(staging.display().to_string()),
            None,
            false,
        )
        .with_mp4_staging_directory_ownership(
            staging_directory.display().to_string(),
            directory_identity,
            cleanup_directory.display().to_string(),
        );
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!recovery.exists());
        assert!(!staging_directory.exists());
        assert!(!cleanup_directory.exists());
        assert_eq!(std::fs::read(&output).unwrap(), b"authoritative mkv");
        assert_eq!(database.list_sessions(1).unwrap()[0].mp4_path, None);
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_retires_journaled_mp4_candidate_collision_without_touching_candidate() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let candidate = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        std::fs::write(&candidate, b"unrelated existing candidate").unwrap();
        let (staging_directory, staging, cleanup_directory, directory_identity) =
            create_owned_mp4_staging_directory(
                directory,
                "candidate-collision",
                Some(b"completed staged mp4"),
            );
        let staging_identity = capture_session_file_identity(&staging).unwrap();
        let staging_object_identity = capture_session_file_object_identity(&staging)
            .unwrap()
            .unwrap();

        let mut session = sample_session("session-candidate-collision");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-candidate-collision", 30, "record");
        let intent = SessionFinalization::new(
            "session-candidate-collision",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(candidate.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            capture_session_file_identity(&output).unwrap(),
            Some(staging.display().to_string()),
            staging_identity,
            true,
        )
        .with_mp4_staging_file_object_identity(staging_object_identity)
        .with_mp4_staging_directory_ownership(
            staging_directory.display().to_string(),
            directory_identity,
            cleanup_directory.display().to_string(),
        );
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!recovery.exists(), "collision recovery must retire");
        assert_eq!(
            std::fs::read(&candidate).unwrap(),
            b"unrelated existing candidate"
        );
        assert!(!staging_directory.exists());
        assert!(!cleanup_directory.exists());
        assert_eq!(std::fs::read(&output).unwrap(), b"authoritative mkv");
        assert_eq!(database.list_sessions(1).unwrap()[0].mp4_path, None);
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_adopts_published_mp4_through_owned_directory_then_cleans_workspace() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let published = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        let output_ownership = capture_session_file_bound_identity(&output)
            .unwrap()
            .unwrap();
        let (staging_directory, staging, cleanup_directory, directory_identity) =
            create_owned_mp4_staging_directory(directory, "published-crash", None);
        std::fs::write(&published, b"completed published mp4").unwrap();
        let published_identity = capture_session_file_identity(&published).unwrap();
        let published_object_identity = capture_session_file_object_identity(&published)
            .unwrap()
            .unwrap();

        let mut session = sample_session("session-published-owned-directory");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics = crate::diagnostics::starting_diagnostics(
            "session-published-owned-directory",
            30,
            "record",
        );
        let intent = SessionFinalization::new(
            "session-published-owned-directory",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(published.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            Some(output_ownership.content_identity),
            Some(staging.display().to_string()),
            published_identity,
            true,
        )
        .with_output_file_object_identity(output_ownership.object_identity)
        .with_mp4_staging_file_object_identity(published_object_identity)
        .with_mp4_staging_directory_ownership(
            staging_directory.display().to_string(),
            directory_identity,
            cleanup_directory.display().to_string(),
        );
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!recovery.exists());
        assert_eq!(
            std::fs::read(&published).unwrap(),
            b"completed published mp4"
        );
        assert!(!output.exists());
        assert!(!staging_directory.exists());
        assert!(!cleanup_directory.exists());
        assert_eq!(
            database.list_sessions(1).unwrap()[0].mp4_path.as_deref(),
            published.to_str()
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_rehomes_and_adopts_identity_matched_mp4_when_original_workspace_is_missing() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let published = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        let output_ownership = capture_session_file_bound_identity(&output)
            .unwrap()
            .unwrap();
        let (staging_directory, staging, cleanup_directory, directory_identity) =
            create_owned_mp4_staging_directory(directory, "missing-published-workspace", None);
        std::fs::write(&published, b"completed published mp4").unwrap();
        let published_identity = capture_session_file_identity(&published).unwrap();
        let published_object_identity = capture_session_file_object_identity(&published)
            .unwrap()
            .unwrap();

        let mut session = sample_session("session-published-missing-workspace");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics = crate::diagnostics::starting_diagnostics(
            "session-published-missing-workspace",
            30,
            "record",
        );
        let intent = SessionFinalization::new(
            "session-published-missing-workspace",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(published.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            Some(output_ownership.content_identity),
            Some(staging.display().to_string()),
            published_identity,
            true,
        )
        .with_output_file_object_identity(output_ownership.object_identity)
        .with_mp4_staging_file_object_identity(published_object_identity)
        .with_mp4_staging_directory_ownership(
            staging_directory.display().to_string(),
            directory_identity,
            cleanup_directory.display().to_string(),
        );
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();
        std::fs::remove_dir(&staging_directory).unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!recovery.exists());
        assert_eq!(
            std::fs::read(&published).unwrap(),
            b"completed published mp4"
        );
        assert!(
            !output.exists(),
            "identity-matched MP4 commits before MKV cleanup"
        );
        assert_eq!(
            database.list_sessions(1).unwrap()[0].mp4_path.as_deref(),
            published.to_str()
        );
        assert!(directory.read_dir().unwrap().all(|entry| {
            let name = entry.unwrap().file_name();
            let name = name.to_string_lossy();
            !name.starts_with(".videorc-export-")
                && !name.starts_with(".videorc-recovery-validation-")
        }));
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_rehomes_but_never_adopts_replaced_mp4_when_original_workspace_is_missing() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let published = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        let (staging_directory, staging, cleanup_directory, directory_identity) =
            create_owned_mp4_staging_directory(directory, "missing-replaced-workspace", None);
        std::fs::write(&published, b"owned published mp4").unwrap();
        let published_identity = capture_session_file_identity(&published).unwrap();
        let published_object_identity = capture_session_file_object_identity(&published)
            .unwrap()
            .unwrap();

        let mut session = sample_session("session-replaced-mp4-missing-workspace");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics = crate::diagnostics::starting_diagnostics(
            "session-replaced-mp4-missing-workspace",
            30,
            "record",
        );
        let intent = SessionFinalization::new(
            "session-replaced-mp4-missing-workspace",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(published.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            capture_session_file_identity(&output).unwrap(),
            Some(staging.display().to_string()),
            published_identity,
            true,
        )
        .with_mp4_staging_file_object_identity(published_object_identity)
        .with_mp4_staging_directory_ownership(
            staging_directory.display().to_string(),
            directory_identity,
            cleanup_directory.display().to_string(),
        );
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();
        std::fs::remove_dir(&staging_directory).unwrap();
        std::fs::remove_file(&published).unwrap();
        std::fs::write(&published, b"unrelated replacement mp4").unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!recovery.exists());
        assert_eq!(
            std::fs::read(&published).unwrap(),
            b"unrelated replacement mp4"
        );
        assert_eq!(std::fs::read(&output).unwrap(), b"authoritative mkv");
        assert_eq!(database.list_sessions(1).unwrap()[0].mp4_path, None);
        assert!(directory.read_dir().unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".videorc-recovery-validation-")
        }));
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_retains_replaced_staging_directory_and_candidate_then_retires_recovery() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let candidate = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        std::fs::write(&candidate, b"unrelated existing candidate").unwrap();
        let (staging_directory, staging, cleanup_directory, directory_identity) =
            create_owned_mp4_staging_directory(
                directory,
                "replaced-directory",
                Some(b"owned staged mp4"),
            );
        let staging_identity = capture_session_file_identity(&staging).unwrap();
        let staging_object_identity = capture_session_file_object_identity(&staging)
            .unwrap()
            .unwrap();

        let mut session = sample_session("session-replaced-staging-directory");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics = crate::diagnostics::starting_diagnostics(
            "session-replaced-staging-directory",
            30,
            "record",
        );
        let intent = SessionFinalization::new(
            "session-replaced-staging-directory",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(candidate.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            capture_session_file_identity(&output).unwrap(),
            Some(staging.display().to_string()),
            staging_identity,
            true,
        )
        .with_mp4_staging_file_object_identity(staging_object_identity)
        .with_mp4_staging_directory_ownership(
            staging_directory.display().to_string(),
            directory_identity,
            cleanup_directory.display().to_string(),
        );
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();
        std::fs::remove_dir_all(&staging_directory).unwrap();
        std::fs::create_dir(&staging_directory).unwrap();
        std::fs::write(&staging, b"unrelated replacement staging").unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!recovery.exists());
        assert_eq!(
            std::fs::read(&candidate).unwrap(),
            b"unrelated existing candidate"
        );
        assert_eq!(
            std::fs::read(&staging).unwrap(),
            b"unrelated replacement staging"
        );
        assert!(!cleanup_directory.exists());
        assert_eq!(std::fs::read(&output).unwrap(), b"authoritative mkv");
        assert_eq!(database.list_sessions(1).unwrap()[0].mp4_path, None);
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_discards_object_bound_partial_mp4_after_interrupted_export() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let staging = directory.join(".recording.partial.mp4");
        let cleanup = directory.join(".recording.cleanup.mp4");
        let preferred_mp4 = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        let output_identity = capture_session_file_identity(&output).unwrap();
        let mut staging_file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&staging)
            .unwrap();
        let object_identity =
            capture_session_file_object_identity_from_file(&staging_file, &staging).unwrap();
        staging_file.write_all(b"interrupted ffmpeg bytes").unwrap();
        staging_file.sync_all().unwrap();
        drop(staging_file);
        let mut session = sample_session("session-interrupted-export");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-interrupted-export", 30, "record");
        let intent = SessionFinalization::new(
            "session-interrupted-export",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(preferred_mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            output_identity,
            Some(staging.display().to_string()),
            None,
            false,
        )
        .with_mp4_staging_object_ownership(object_identity, cleanup.display().to_string());
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!staging.exists());
        assert!(!cleanup.exists());
        assert!(!recovery.exists());
        assert_eq!(std::fs::read(&output).unwrap(), b"authoritative mkv");
        assert_eq!(database.list_sessions(1).unwrap()[0].mp4_path, None);
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_retains_replaced_partial_mp4_and_its_recovery_record() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let staging = directory.join(".recording.partial.mp4");
        let cleanup = directory.join(".recording.cleanup.mp4");
        let preferred_mp4 = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        let staging_file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&staging)
            .unwrap();
        let object_identity =
            capture_session_file_object_identity_from_file(&staging_file, &staging).unwrap();
        drop(staging_file);
        let mut session = sample_session("session-replaced-partial");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-replaced-partial", 30, "record");
        let intent = SessionFinalization::new(
            "session-replaced-partial",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(preferred_mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            capture_session_file_identity(&output).unwrap(),
            Some(staging.display().to_string()),
            None,
            false,
        )
        .with_mp4_staging_object_ownership(object_identity, cleanup.display().to_string());
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();
        std::fs::remove_file(&staging).unwrap();
        std::fs::write(&staging, b"replacement partial").unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 0);
        assert_eq!(summary.pending, 1);
        assert!(recovery.exists());
        assert_eq!(std::fs::read(&staging).unwrap(), b"replacement partial");
        assert!(!cleanup.exists());
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_adopts_identity_matched_mp4_published_before_db_commit() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let staging = directory.join(".recording.partial.mp4");
        let mp4 = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        std::fs::write(&mp4, b"published mp4").unwrap();
        let output_ownership = capture_session_file_bound_identity(&output)
            .unwrap()
            .unwrap();
        let mp4_identity = capture_session_file_identity(&mp4).unwrap();
        let mut session = sample_session("session-published-before-db");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-published-before-db", 30, "record");
        let intent = SessionFinalization::new(
            "session-published-before-db",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            Some(output_ownership.content_identity),
            Some(staging.display().to_string()),
            mp4_identity,
            true,
        )
        .with_output_file_object_identity(output_ownership.object_identity);
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!recovery.exists());
        assert!(
            !output.exists(),
            "owned MKV is removed only after DB commit"
        );
        assert_eq!(std::fs::read(&mp4).unwrap(), b"published mp4");
        let session = database.list_sessions(1).unwrap().remove(0);
        assert_eq!(session.status, "completed");
        assert_eq!(session.mp4_path, Some(mp4.display().to_string()));
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_publishes_identity_matched_mp4_staged_before_a_crash() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let staging = directory.join(".recording.partial.mp4");
        let mp4 = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        std::fs::write(&staging, b"staged mp4").unwrap();
        let output_ownership = capture_session_file_bound_identity(&output)
            .unwrap()
            .unwrap();
        let mp4_identity = capture_session_file_identity(&staging).unwrap();
        let mut session = sample_session("session-staged-before-crash");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-staged-before-crash", 30, "record");
        let intent = SessionFinalization::new(
            "session-staged-before-crash",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            Some(output_ownership.content_identity),
            Some(staging.display().to_string()),
            mp4_identity,
            true,
        )
        .with_output_file_object_identity(output_ownership.object_identity);
        database
            .persist_session_finalization_recovery(&intent)
            .unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert!(!staging.exists());
        assert_eq!(std::fs::read(&mp4).unwrap(), b"staged mp4");
        assert!(!output.exists());
        let session = database.list_sessions(1).unwrap().remove(0);
        assert_eq!(session.mp4_path, Some(mp4.display().to_string()));
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_restores_a_raced_staging_replacement_instead_of_adopting_it() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let staging = directory.join(".recording.partial.mp4");
        let mp4 = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        std::fs::write(&staging, b"owned staged mp4").unwrap();
        let output_identity = capture_session_file_identity(&output).unwrap();
        let mp4_identity = capture_session_file_identity(&staging).unwrap();
        let mut session = sample_session("session-raced-staging");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-raced-staging", 30, "record");
        let intent = SessionFinalization::new(
            "session-raced-staging",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            output_identity,
            Some(staging.display().to_string()),
            mp4_identity,
            true,
        );
        database
            .persist_session_finalization_recovery(&intent)
            .unwrap();
        std::fs::remove_file(&staging).unwrap();
        std::fs::write(&staging, b"raced staging replacement").unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!mp4.exists(), "replacement must not be adopted as the MP4");
        assert_eq!(
            std::fs::read(&staging).unwrap(),
            b"raced staging replacement"
        );
        assert_eq!(std::fs::read(&output).unwrap(), b"authoritative mkv");
        let session = database.list_sessions(1).unwrap().remove(0);
        assert_eq!(session.mp4_path, None);
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_falls_back_to_mkv_without_adopting_or_deleting_a_replaced_mp4() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let staging = directory.join(".recording.partial.mp4");
        let mp4 = directory.join("recording.mp4");
        std::fs::write(&output, b"authoritative mkv").unwrap();
        std::fs::write(&mp4, b"owned mp4").unwrap();
        let output_identity = capture_session_file_identity(&output).unwrap();
        let mp4_identity = capture_session_file_identity(&mp4).unwrap();
        let mut session = sample_session("session-replaced-mp4");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-replaced-mp4", 30, "record");
        let intent = SessionFinalization::new(
            "session-replaced-mp4",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            output_identity,
            Some(staging.display().to_string()),
            mp4_identity,
            true,
        );
        database
            .persist_session_finalization_recovery(&intent)
            .unwrap();
        std::fs::remove_file(&mp4).unwrap();
        std::fs::write(&mp4, b"replacement mp4").unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert_eq!(std::fs::read(&output).unwrap(), b"authoritative mkv");
        assert_eq!(std::fs::read(&mp4).unwrap(), b"replacement mp4");
        let session = database.list_sessions(1).unwrap().remove(0);
        assert_eq!(session.status, "completed");
        assert_eq!(session.mp4_path, None);
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_clears_committed_mp4_path_after_rejecting_replacement() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let fixture = create_committed_mp4_recovery_fixture(
            &database,
            directory,
            "session-committed-replaced-mp4",
        );
        std::fs::remove_file(&fixture.mp4).unwrap();
        std::fs::write(&fixture.mp4, b"unrelated replacement mp4").unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!fixture.recovery.exists());
        assert_eq!(database.list_sessions(1).unwrap()[0].mp4_path, None);
        assert_eq!(
            std::fs::read(&fixture.mp4).unwrap(),
            b"unrelated replacement mp4"
        );
        assert_eq!(
            std::fs::read(&fixture.output).unwrap(),
            b"authoritative mkv"
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_clears_committed_mp4_path_after_published_file_disappears() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let fixture = create_committed_mp4_recovery_fixture(
            &database,
            directory,
            "session-committed-missing-mp4",
        );
        std::fs::remove_file(&fixture.mp4).unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!fixture.recovery.exists());
        assert_eq!(database.list_sessions(1).unwrap()[0].mp4_path, None);
        assert!(!fixture.mp4.exists());
        assert_eq!(
            std::fs::read(&fixture.output).unwrap(),
            b"authoritative mkv"
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn stale_recovery_never_clears_a_newer_committed_mp4_path() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let fixture = create_committed_mp4_recovery_fixture(
            &database,
            directory,
            "session-newer-committed-mp4",
        );
        let newer_mp4 = directory.join("newer-recording.mp4");
        std::fs::write(&newer_mp4, b"newer committed mp4").unwrap();
        database
            .finish_session(
                "session-newer-committed-mp4",
                "completed",
                None,
                Some(newer_mp4.display().to_string()),
                None,
            )
            .unwrap();
        std::fs::remove_file(&fixture.mp4).unwrap();
        std::fs::write(&fixture.mp4, b"unrelated replacement mp4").unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!fixture.recovery.exists());
        assert_eq!(
            database.list_sessions(1).unwrap()[0].mp4_path.as_deref(),
            newer_mp4.to_str()
        );
        assert_eq!(std::fs::read(&newer_mp4).unwrap(), b"newer committed mp4");
        assert_eq!(
            std::fs::read(&fixture.mp4).unwrap(),
            b"unrelated replacement mp4"
        );
        assert_eq!(
            std::fs::read(&fixture.output).unwrap(),
            b"authoritative mkv"
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_never_deletes_a_replacement_at_the_finalized_mkv_path() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let staging = directory.join(".recording.partial.mp4");
        let mp4 = directory.join("recording.mp4");
        std::fs::write(&output, b"owned mkv").unwrap();
        std::fs::write(&mp4, b"owned mp4").unwrap();
        let output_identity = capture_session_file_identity(&output).unwrap();
        let mp4_identity = capture_session_file_identity(&mp4).unwrap();
        let mut session = sample_session("session-replaced-mkv");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-replaced-mkv", 30, "record");
        let intent = SessionFinalization::new(
            "session-replaced-mkv",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            output_identity,
            Some(staging.display().to_string()),
            mp4_identity,
            true,
        );
        let cleanup_path = PathBuf::from(intent.output_cleanup_path.as_ref().unwrap());
        database
            .persist_session_finalization_recovery(&intent)
            .unwrap();
        std::fs::remove_file(&output).unwrap();
        std::fs::write(&output, b"replacement mkv").unwrap();

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(std::fs::read(&output).unwrap(), b"replacement mkv");
        assert!(!cleanup_path.exists());
        assert_eq!(std::fs::read(&mp4).unwrap(), b"owned mp4");
        let session = database.list_sessions(1).unwrap().remove(0);
        assert_eq!(session.mp4_path, Some(mp4.display().to_string()));
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_never_deletes_same_content_replacement_at_finalized_mkv_path() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let replacement = directory.join("replacement.mkv");
        let staging = directory.join(".recording.partial.mp4");
        let mp4 = directory.join("recording.mp4");
        std::fs::write(&output, b"byte-identical mkv").unwrap();
        std::fs::write(&mp4, b"owned mp4").unwrap();
        let output_identity = capture_session_file_identity(&output).unwrap();
        let original_object_identity = capture_session_file_object_identity(&output)
            .unwrap()
            .unwrap();
        let original_modified = std::fs::metadata(&output).unwrap().modified().unwrap();
        let mp4_identity = capture_session_file_identity(&mp4).unwrap();
        let mut session = sample_session("session-same-content-replaced-mkv");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics = crate::diagnostics::starting_diagnostics(
            "session-same-content-replaced-mkv",
            30,
            "record",
        );
        let intent = SessionFinalization::new(
            "session-same-content-replaced-mkv",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            output_identity.clone(),
            Some(staging.display().to_string()),
            mp4_identity,
            true,
        )
        .with_output_file_object_identity(original_object_identity.clone());
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();

        std::fs::write(&replacement, b"byte-identical mkv").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(original_modified))
            .unwrap();
        let replacement_object_identity = capture_session_file_object_identity(&replacement)
            .unwrap()
            .unwrap();
        assert_ne!(replacement_object_identity, original_object_identity);
        std::fs::remove_file(&output).unwrap();
        crate::session_ops::rename_session_file_no_replace(&replacement, &output).unwrap();
        assert_eq!(
            capture_session_file_identity(&output).unwrap(),
            output_identity
        );

        let summary = database
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!recovery.exists());
        assert_eq!(
            std::fs::read(&output).unwrap(),
            b"byte-identical mkv",
            "a new filesystem object must survive even when sampled bytes and mtime match"
        );
        assert_eq!(std::fs::read(&mp4).unwrap(), b"owned mp4");
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn legacy_recovery_persists_generated_mkv_cleanup_path_before_the_move() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let output = directory.join("recording.mkv");
        let staging = directory.join(".recording.partial.mp4");
        let mp4 = directory.join("recording.mp4");
        std::fs::write(&output, b"owned legacy mkv").unwrap();
        std::fs::write(&mp4, b"owned legacy mp4").unwrap();
        let output_identity = capture_session_file_identity(&output).unwrap();
        let mp4_identity = capture_session_file_identity(&mp4).unwrap();
        let mut session = sample_session("session-legacy-cleanup-path");
        session.output_path = Some(output.display().to_string());
        database.create_session(&session).unwrap();
        let diagnostics =
            crate::diagnostics::starting_diagnostics("session-legacy-cleanup-path", 30, "record");
        let mut intent = SessionFinalization::new(
            "session-legacy-cleanup-path",
            "completed",
            Some("2026-07-12T12:00:00Z".to_string()),
            Some(mp4.display().to_string()),
            Some(9_876),
            &diagnostics,
        )
        .unwrap()
        .with_media_ownership(
            Some(output.display().to_string()),
            output_identity,
            Some(staging.display().to_string()),
            mp4_identity,
            true,
        );
        intent.output_cleanup_path = None;
        let recovery = database
            .persist_session_finalization_recovery(&intent)
            .unwrap();

        let prepared = database
            .persist_missing_session_finalization_cleanup_path(&recovery, &intent)
            .unwrap();
        let cleanup = PathBuf::from(
            prepared
                .output_cleanup_path
                .as_deref()
                .expect("legacy cleanup path is now durable"),
        );
        let persisted: SessionFinalization =
            serde_json::from_slice(&std::fs::read(&recovery).unwrap()).unwrap();
        assert_eq!(
            persisted.output_cleanup_path,
            Some(cleanup.display().to_string())
        );

        // Simulate a crash after the MKV move but before unlink/record clear.
        crate::session_ops::rename_session_file_no_replace(&output, &cleanup).unwrap();
        drop(database);
        let reopened = Database {
            conn: Arc::new(Mutex::new(Connection::open(&database_path).unwrap())),
            path: database_path.clone(),
            busy: Arc::default(),
        };
        reopened.migrate().unwrap();

        let summary = reopened
            .reconcile_session_finalization_recoveries()
            .unwrap();

        assert_eq!(summary.recovered, 1);
        assert_eq!(summary.pending, 0);
        assert!(!recovery.exists());
        assert!(!cleanup.exists());
        assert_eq!(
            std::fs::read(&output).unwrap(),
            b"owned legacy mkv",
            "legacy cleanup without object identity must restore, never delete"
        );
        assert_eq!(std::fs::read(&mp4).unwrap(), b"owned legacy mp4");
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_cleans_object_bound_copy_interrupted_before_content_binding() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let staging = directory.join(".interrupted.partial");
        let final_path = directory.join("interrupted.mp4");
        let operation = database
            .begin_session_file_operation("import", "interrupted-row", &staging, &final_path)
            .unwrap();
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&staging)
            .unwrap();
        let object_identity =
            capture_session_file_object_identity_from_file(&file, &staging).unwrap();
        database
            .bind_session_file_operation_object_identity(&operation.id, &object_identity)
            .unwrap();
        file.write_all(b"interrupted copy bytes").unwrap();
        file.sync_all().unwrap();
        drop(file);
        let cleanup = PathBuf::from(operation.staging_cleanup_path.as_ref().unwrap());

        let summary = database.reconcile_session_file_operations().unwrap();

        assert_eq!(summary.discarded, 1);
        assert_eq!(summary.pending, 0);
        assert!(!staging.exists());
        assert!(!cleanup.exists());
        assert!(
            database
                .pending_session_file_operations()
                .unwrap()
                .is_empty()
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_quarantines_unbound_copy_without_path_only_deletion() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let staging = directory.join(".unbound.partial");
        let final_path = directory.join("unbound.mp4");
        let operation = database
            .begin_session_file_operation("import", "unbound-row", &staging, &final_path)
            .unwrap();
        std::fs::write(&staging, b"bytes from the create-before-bind window").unwrap();
        let cleanup = PathBuf::from(operation.staging_cleanup_path.as_ref().unwrap());

        let summary = database.reconcile_session_file_operations().unwrap();

        assert_eq!(summary.discarded, 1);
        assert_eq!(summary.pending, 0);
        assert!(!staging.exists());
        assert_eq!(
            std::fs::read(&cleanup).unwrap(),
            b"bytes from the create-before-bind window"
        );
        assert!(
            database
                .pending_session_file_operations()
                .unwrap()
                .is_empty()
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn cancellation_reloads_identity_bound_operation_before_cleanup() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let staging = directory.join(".cancel.partial");
        let final_path = directory.join("cancel.mp4");
        let operation = database
            .begin_session_file_operation("duplicate", "cancel-row", &staging, &final_path)
            .unwrap();
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&staging)
            .unwrap();
        let object_identity =
            capture_session_file_object_identity_from_file(&file, &staging).unwrap();
        database
            .bind_session_file_operation_object_identity(&operation.id, &object_identity)
            .unwrap();
        file.write_all(b"completed staging bytes").unwrap();
        file.sync_all().unwrap();
        drop(file);
        database
            .bind_session_file_operation_identity(&operation.id, &staging)
            .unwrap();

        // `operation` is intentionally the stale value returned before either
        // identity bind. Cancellation must reload the durable row.
        database.cancel_session_file_operation(&operation).unwrap();

        assert!(!staging.exists());
        assert!(
            database
                .pending_session_file_operations()
                .unwrap()
                .is_empty()
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_discards_an_unowned_published_library_file() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let staging = directory.join(".orphan.partial");
        let final_path = directory.join("orphan.mp4");
        std::fs::write(&staging, b"orphan").unwrap();
        let operation = database
            .begin_session_file_operation("import", "missing-row", &staging, &final_path)
            .unwrap();
        database
            .bind_session_file_operation_identity(&operation.id, &staging)
            .unwrap();
        crate::session_ops::rename_session_file_no_replace(&staging, &final_path).unwrap();

        let summary = database.reconcile_session_file_operations().unwrap();

        assert_eq!(summary.discarded, 1);
        assert_eq!(summary.pending, 0);
        assert!(!final_path.exists());
        assert!(
            database
                .pending_session_file_operations()
                .unwrap()
                .is_empty()
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_never_removes_a_raced_external_destination() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let staging = directory.join(".raced.partial");
        let final_path = directory.join("raced.mp4");
        std::fs::write(&staging, b"operation bytes").unwrap();
        let operation = database
            .begin_session_file_operation("import", "missing-row", &staging, &final_path)
            .unwrap();
        database
            .bind_session_file_operation_identity(&operation.id, &staging)
            .unwrap();
        std::fs::write(&final_path, b"external bytes").unwrap();

        let summary = database.reconcile_session_file_operations().unwrap();

        assert_eq!(summary.discarded, 1);
        assert_eq!(summary.pending, 0);
        assert_eq!(std::fs::read(&final_path).unwrap(), b"external bytes");
        assert!(!staging.exists());
        assert!(
            database
                .pending_session_file_operations()
                .unwrap()
                .is_empty()
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_never_cleans_up_a_replacement_installed_after_publication() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let staging = directory.join(".published.partial");
        let final_path = directory.join("published.mp4");
        std::fs::write(&staging, b"operation bytes").unwrap();
        let operation = database
            .begin_session_file_operation("import", "missing-row", &staging, &final_path)
            .unwrap();
        database
            .bind_session_file_operation_identity(&operation.id, &staging)
            .unwrap();
        crate::session_ops::rename_session_file_no_replace(&staging, &final_path).unwrap();
        std::fs::remove_file(&final_path).unwrap();
        std::fs::write(&final_path, b"replacement bytes").unwrap();

        let summary = database.reconcile_session_file_operations().unwrap();

        assert_eq!(summary.discarded, 1);
        assert_eq!(summary.pending, 0);
        assert_eq!(std::fs::read(&final_path).unwrap(), b"replacement bytes");
        assert!(
            database
                .pending_session_file_operations()
                .unwrap()
                .is_empty()
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_discards_an_owned_row_instead_of_adopting_a_replacement() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let staging = directory.join(".owned-replaced.partial");
        let final_path = directory.join("owned-replaced.mp4");
        database
            .create_session(&sample_session("owned-replaced-row"))
            .unwrap();
        std::fs::write(&staging, b"operation bytes").unwrap();
        let operation = database
            .begin_session_file_operation("duplicate", "owned-replaced-row", &staging, &final_path)
            .unwrap();
        database
            .bind_session_file_operation_identity(&operation.id, &staging)
            .unwrap();
        crate::session_ops::rename_session_file_no_replace(&staging, &final_path).unwrap();
        std::fs::remove_file(&final_path).unwrap();
        std::fs::write(&final_path, b"replacement bytes").unwrap();

        let summary = database.reconcile_session_file_operations().unwrap();

        assert_eq!(summary.published, 0);
        assert_eq!(summary.discarded, 1);
        assert_eq!(summary.pending, 0);
        assert_eq!(std::fs::read(&final_path).unwrap(), b"replacement bytes");
        assert!(database.list_sessions(10).unwrap().is_empty());
        assert!(
            database
                .pending_session_file_operations()
                .unwrap()
                .is_empty()
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_publishes_staged_library_bytes_for_an_owned_row() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let staging = directory.join(".owned.partial");
        let final_path = directory.join("owned.mp4");
        database
            .create_session(&sample_session("owned-row"))
            .unwrap();
        let operation = database
            .begin_session_file_operation("duplicate", "owned-row", &staging, &final_path)
            .unwrap();
        std::fs::write(&staging, b"owned").unwrap();
        database
            .bind_session_file_operation_identity(&operation.id, &staging)
            .unwrap();

        let summary = database.reconcile_session_file_operations().unwrap();

        assert_eq!(summary.published, 1);
        assert_eq!(summary.pending, 0);
        assert_eq!(std::fs::read(&final_path).unwrap(), b"owned");
        assert!(!staging.exists());
        assert!(
            database
                .pending_session_file_operations()
                .unwrap()
                .is_empty()
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_publishes_object_bound_library_bytes_after_mtime_drift() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let staging = directory.join(".owned-mtime.partial");
        let final_path = directory.join("owned-mtime.mp4");
        database
            .create_session(&sample_session("owned-mtime-row"))
            .unwrap();
        let operation = database
            .begin_session_file_operation("duplicate", "owned-mtime-row", &staging, &final_path)
            .unwrap();
        std::fs::write(&staging, b"owned timestamp-drift bytes").unwrap();
        let expected = capture_session_file_bound_identity(&staging)
            .unwrap()
            .unwrap();
        database
            .bind_session_file_operation_object_identity(&operation.id, &expected.object_identity)
            .unwrap();
        database
            .bind_session_file_operation_content_identity(&operation.id, &expected.content_identity)
            .unwrap();
        let changed_modified =
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_234_567_890);
        std::fs::File::options()
            .write(true)
            .open(&staging)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(changed_modified))
            .unwrap();
        let timestamp_drift = capture_session_file_bound_identity(&staging)
            .unwrap()
            .unwrap();
        assert_ne!(timestamp_drift.content_identity, expected.content_identity);
        assert_eq!(timestamp_drift.object_identity, expected.object_identity);

        let summary = database.reconcile_session_file_operations().unwrap();

        assert_eq!(summary.published, 1);
        assert_eq!(summary.pending, 0);
        assert_eq!(
            std::fs::read(&final_path).unwrap(),
            b"owned timestamp-drift bytes"
        );
        assert!(!staging.exists());
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_never_adopts_a_raced_library_staging_replacement() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let staging = directory.join(".owned-raced.partial");
        let final_path = directory.join("owned-raced.mp4");
        database
            .create_session(&sample_session("owned-raced-row"))
            .unwrap();
        std::fs::write(&staging, b"owned bytes").unwrap();
        let operation = database
            .begin_session_file_operation("duplicate", "owned-raced-row", &staging, &final_path)
            .unwrap();
        database
            .bind_session_file_operation_identity(&operation.id, &staging)
            .unwrap();
        std::fs::remove_file(&staging).unwrap();
        std::fs::write(&staging, b"raced replacement").unwrap();

        let summary = database.reconcile_session_file_operations().unwrap();

        assert_eq!(summary.published, 0);
        assert_eq!(summary.pending, 1);
        assert!(!final_path.exists());
        assert_eq!(std::fs::read(&staging).unwrap(), b"raced replacement");
        assert_eq!(database.list_sessions(10).unwrap().len(), 1);
        assert_eq!(database.pending_session_file_operations().unwrap().len(), 1);
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_keeps_a_completed_library_row_and_clears_its_journal() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let staging = directory.join(".done.partial");
        let final_path = directory.join("done.mp4");
        database
            .create_session(&sample_session("done-row"))
            .unwrap();
        let operation = database
            .begin_session_file_operation("import", "done-row", &staging, &final_path)
            .unwrap();
        std::fs::write(&staging, b"done").unwrap();
        database
            .bind_session_file_operation_identity(&operation.id, &staging)
            .unwrap();
        crate::session_ops::rename_session_file_no_replace(&staging, &final_path).unwrap();

        let summary = database.reconcile_session_file_operations().unwrap();

        assert_eq!(summary.published, 1);
        assert_eq!(database.list_sessions(10).unwrap().len(), 1);
        assert!(
            database
                .pending_session_file_operations()
                .unwrap()
                .is_empty()
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn startup_never_adopts_a_same_sample_replacement_for_a_completed_row() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let staging = directory.join(".same-sample.partial");
        let replacement = directory.join("same-sample-replacement.mp4");
        let final_path = directory.join("same-sample.mp4");
        database
            .create_session(&sample_session("same-sample-row"))
            .unwrap();
        let operation = database
            .begin_session_file_operation("import", "same-sample-row", &staging, &final_path)
            .unwrap();
        let mut staging_file = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&staging)
            .unwrap();
        staging_file
            .write_all(&sampled_identity_collision_bytes(0x41))
            .unwrap();
        staging_file.sync_all().unwrap();
        let expected_object_identity =
            capture_session_file_object_identity_from_file(&staging_file, &staging).unwrap();
        let expected_content_identity =
            capture_session_file_content_identity_from_file(&mut staging_file, &staging).unwrap();
        let original_modified = staging_file.metadata().unwrap().modified().unwrap();
        database
            .bind_session_file_operation_object_identity(&operation.id, &expected_object_identity)
            .unwrap();
        database
            .bind_session_file_operation_content_identity(&operation.id, &expected_content_identity)
            .unwrap();
        drop(staging_file);
        crate::session_ops::rename_session_file_no_replace(&staging, &final_path).unwrap();

        std::fs::write(&replacement, sampled_identity_collision_bytes(0x42)).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(original_modified))
            .unwrap();
        let replacement_ownership = capture_session_file_bound_identity(&replacement)
            .unwrap()
            .unwrap();
        assert_eq!(
            replacement_ownership.content_identity,
            expected_content_identity
        );
        assert_ne!(
            replacement_ownership.object_identity,
            expected_object_identity
        );
        std::fs::remove_file(&final_path).unwrap();
        crate::session_ops::rename_session_file_no_replace(&replacement, &final_path).unwrap();

        let summary = database.reconcile_session_file_operations().unwrap();

        assert_eq!(summary.published, 0);
        assert_eq!(summary.discarded, 1);
        assert_eq!(summary.pending, 0);
        assert!(database.list_sessions(10).unwrap().is_empty());
        assert!(
            database
                .pending_session_file_operations()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            capture_session_file_object_identity(&final_path)
                .unwrap()
                .unwrap(),
            replacement_ownership.object_identity
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn deleting_a_recording_also_deletes_its_repair_backup() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let mp4 = directory.join("recording.mp4");
        std::fs::write(&mp4, b"repaired recording").unwrap();
        let backup = crate::repair::backup_path_for(&mp4).unwrap();
        std::fs::create_dir_all(backup.parent().unwrap()).unwrap();
        std::fs::write(&backup, b"original before repair").unwrap();
        // Another recording's backup in the same folder is not touched.
        let other_backup = backup.with_file_name("other.mp4");
        std::fs::write(&other_backup, b"someone else's backup").unwrap();
        let mut session = sample_session("delete-backup");
        session.output_path = Some(mp4.display().to_string());
        database.create_session(&session).unwrap();
        database
            .finish_session(
                "delete-backup",
                "completed",
                None,
                Some(mp4.display().to_string()),
                None,
            )
            .unwrap();

        let operations = database
            .prepare_session_deletions(&["delete-backup".to_string()])
            .unwrap();
        assert_eq!(operations.len(), 1);
        assert_eq!(
            operations[0].paths.len(),
            2,
            "the recording and its backup: {:?}",
            operations[0].paths
        );
        assert!(!mp4.exists());
        assert!(
            !backup.exists(),
            "the backup is quarantined with the recording"
        );
        let quarantined_backup = operations[0]
            .paths
            .iter()
            .map(PathBuf::from)
            .find(|path| path.parent().and_then(Path::parent) == backup.parent())
            .expect("the backup's quarantine sits in the backup folder");
        assert_eq!(
            std::fs::read(&quarantined_backup).unwrap(),
            b"original before repair"
        );
        // Electron moves both to the Trash.
        for path in &operations[0].paths {
            std::fs::remove_file(path).unwrap();
        }
        let completion = database
            .complete_session_deletion(&operations[0].operation_id, &[])
            .unwrap();
        assert!(completion.deleted);
        assert_eq!(
            std::fs::read(&other_backup).unwrap(),
            b"someone else's backup"
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn deleting_a_stopped_early_separate_file_removes_its_empty_private_folder() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let hidden = directory.join(".videorc-iso-delete-test");
        std::fs::create_dir(&hidden).unwrap();
        let mkv = hidden.join("take-camera.mkv");
        std::fs::write(&mkv, b"stopped early").unwrap();
        let mut session = sample_session("delete-iso-folder");
        session.output_path = Some(mkv.display().to_string());
        database.create_session(&session).unwrap();
        database
            .finish_session("delete-iso-folder", "completed", None, None, None)
            .unwrap();

        let operations = database
            .prepare_session_deletions(&["delete-iso-folder".to_string()])
            .unwrap();
        for path in &operations[0].paths {
            std::fs::remove_file(path).unwrap();
        }
        assert!(hidden.exists(), "the folder waits for the row");
        let completion = database
            .complete_session_deletion(&operations[0].operation_id, &[])
            .unwrap();
        assert!(completion.deleted);
        assert!(
            !hidden.exists(),
            "the empty private folder goes with the row"
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn the_stored_size_is_the_published_mp4s_after_an_export() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let mkv = directory.join("take.mkv");
        let mp4 = directory.join("take.mp4");
        std::fs::write(&mkv, vec![0_u8; 4096]).unwrap();
        std::fs::write(&mp4, vec![0_u8; 1500]).unwrap();
        let mut session = sample_session("size-after-export");
        session.output_path = Some(mkv.display().to_string());
        database.create_session(&session).unwrap();
        // The Library listed the MKV while it exported.
        database
            .lock()
            .unwrap()
            .execute(
                "UPDATE sessions SET file_size_bytes = 4096 WHERE id = 'size-after-export'",
                [],
            )
            .unwrap();
        let finalization = SessionFinalization::new(
            "size-after-export",
            "completed",
            Some("2026-10-26T10:00:00Z".to_string()),
            Some(mp4.display().to_string()),
            Some(1_000),
            &crate::diagnostics::idle_diagnostics(),
        )
        .unwrap();
        database
            .finalize_session_with_diagnostics(&finalization)
            .unwrap();
        let stored: Option<i64> = database
            .lock()
            .unwrap()
            .query_row(
                "SELECT file_size_bytes FROM sessions WHERE id = 'size-after-export'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, Some(1500));
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn two_phase_session_delete_hides_then_retries_failed_trash_paths() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let media_path = directory.join("recording.mkv");
        std::fs::write(&media_path, b"recording").unwrap();
        let mut session = sample_session("delete-row");
        session.output_path = Some(media_path.display().to_string());
        database.create_session(&session).unwrap();
        database
            .finish_session("delete-row", "completed", None, None, None)
            .unwrap();

        let operations = database
            .prepare_session_deletions(&["delete-row".to_string()])
            .unwrap();
        assert_eq!(operations.len(), 1);
        assert_eq!(operations[0].paths.len(), 1);
        let quarantined_path = PathBuf::from(&operations[0].paths[0]);
        assert_ne!(quarantined_path, media_path);
        assert!(!media_path.exists());
        assert_eq!(std::fs::read(&quarantined_path).unwrap(), b"recording");
        assert!(database.list_sessions(10).unwrap().is_empty());
        assert_eq!(database.session_storage_totals().unwrap().count, 0);

        let retained = database
            .complete_session_deletion(
                &operations[0].operation_id,
                &[quarantined_path.display().to_string()],
            )
            .unwrap();
        assert!(!retained.deleted);
        assert_eq!(retained.pending_paths.len(), 1);
        assert_eq!(database.pending_session_deletions().unwrap().len(), 1);

        std::fs::remove_file(&quarantined_path).unwrap();
        let recovered = database.reconcile_session_deletions().unwrap();
        assert_eq!(recovered.completed, 1);
        assert!(database.pending_session_deletions().unwrap().is_empty());
        assert!(
            database
                .session_media_candidates("delete-row")
                .unwrap()
                .is_empty()
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn session_delete_completion_rejects_paths_outside_its_tombstone() {
        let database = test_database();
        database
            .create_session(&sample_session("delete-guard"))
            .unwrap();
        database
            .finish_session("delete-guard", "completed", None, None, None)
            .unwrap();
        let operation = database
            .prepare_session_deletions(&["delete-guard".to_string()])
            .unwrap()
            .remove(0);

        let error = database
            .complete_session_deletion(
                &operation.operation_id,
                &["/tmp/not-owned-by-operation".to_string()],
            )
            .unwrap_err();
        assert!(error.to_string().contains("outside"));
        assert_eq!(database.pending_session_deletions().unwrap().len(), 1);
    }

    #[test]
    fn active_session_delete_is_rejected_without_hiding_the_row() {
        let database = test_database();
        database
            .create_session(&sample_session("active-delete"))
            .unwrap();

        let error = database
            .prepare_session_deletions(&["active-delete".to_string()])
            .unwrap_err();

        assert!(error.to_string().contains("still active"));
        assert_eq!(database.list_sessions(10).unwrap().len(), 1);
        assert!(database.pending_session_deletions().unwrap().is_empty());
    }

    #[test]
    fn delete_quarantine_never_trashes_a_replacement_at_the_original_path() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let media_path = directory.join("replacement.mp4");
        std::fs::write(&media_path, b"original recording").unwrap();
        let mut session = sample_session("replacement-delete");
        session.output_path = Some(media_path.display().to_string());
        database.create_session(&session).unwrap();
        database
            .finish_session("replacement-delete", "completed", None, None, None)
            .unwrap();
        let operation = database
            .prepare_session_deletions(&["replacement-delete".to_string()])
            .unwrap()
            .remove(0);

        assert!(!media_path.exists(), "phase one quarantines the owned file");
        std::fs::write(&media_path, b"unrelated replacement").unwrap();

        let pending = database.pending_session_deletions().unwrap().remove(0);
        assert_eq!(pending.paths, operation.paths);
        assert!(pending.blocked_paths.is_empty());
        std::fs::remove_file(&operation.paths[0]).unwrap();
        let completion = database
            .complete_session_deletion(&operation.operation_id, &[])
            .unwrap();
        assert!(completion.deleted);
        assert!(completion.pending_paths.is_empty());
        assert_eq!(
            std::fs::read(&media_path).unwrap(),
            b"unrelated replacement"
        );
        assert!(database.list_sessions(10).unwrap().is_empty());
        assert!(database.pending_session_deletions().unwrap().is_empty());

        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn delete_quarantine_retains_a_replacement_installed_before_the_rename() {
        let directory = std::env::temp_dir().join(format!(
            "videorc-delete-before-quarantine-{}",
            Uuid::new_v4()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let original = directory.join("recording.mp4");
        let quarantine = directory.join(".recording.op.videorc-trash");
        std::fs::write(&original, b"owned recording").unwrap();
        let identity = capture_session_file_identity(&original).unwrap();
        let object_identity = capture_session_file_object_identity(&original).unwrap();
        let record = SessionDeletionPathRecord {
            original_path: original.display().to_string(),
            quarantine_path: Some(quarantine.display().to_string()),
            identity,
            object_identity,
        };
        std::fs::remove_file(&original).unwrap();
        std::fs::write(&original, b"replacement before quarantine").unwrap();

        assert_eq!(
            deletion_path_state(&record).unwrap(),
            DeletionPathState::Missing
        );
        assert!(!quarantine.exists());
        assert_eq!(
            std::fs::read(&original).unwrap(),
            b"replacement before quarantine"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn delete_quarantine_rejects_a_same_sample_replacement_before_the_move() {
        let directory =
            std::env::temp_dir().join(format!("videorc-delete-same-sample-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let original = directory.join("recording.mp4");
        let replacement = directory.join("replacement.mp4");
        let quarantine = directory.join(".recording.op.videorc-trash");
        std::fs::write(&original, sampled_identity_collision_bytes(0x41)).unwrap();
        let expected = capture_session_file_bound_identity(&original)
            .unwrap()
            .unwrap();
        let original_modified = std::fs::metadata(&original).unwrap().modified().unwrap();
        let record = SessionDeletionPathRecord {
            original_path: original.display().to_string(),
            quarantine_path: Some(quarantine.display().to_string()),
            identity: Some(expected.content_identity.clone()),
            object_identity: Some(expected.object_identity.clone()),
        };

        std::fs::write(&replacement, sampled_identity_collision_bytes(0x42)).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(original_modified))
            .unwrap();
        let replacement_ownership = capture_session_file_bound_identity(&replacement)
            .unwrap()
            .unwrap();
        assert_eq!(
            replacement_ownership.content_identity,
            expected.content_identity
        );
        assert_ne!(
            replacement_ownership.object_identity,
            expected.object_identity
        );
        std::fs::remove_file(&original).unwrap();
        crate::session_ops::rename_session_file_no_replace(&replacement, &original).unwrap();

        assert_eq!(
            deletion_path_state(&record).unwrap(),
            DeletionPathState::Missing
        );
        assert!(!quarantine.exists());
        assert_eq!(
            capture_session_file_object_identity(&original)
                .unwrap()
                .unwrap(),
            replacement_ownership.object_identity
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn legacy_structured_delete_tombstone_blocks_every_existing_path() {
        let directory =
            std::env::temp_dir().join(format!("videorc-delete-legacy-object-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let original = directory.join("recording.mp4");
        let quarantine = directory.join(".recording.op.videorc-trash");
        std::fs::write(&original, b"legacy recording").unwrap();
        let identity = capture_session_file_identity(&original).unwrap().unwrap();
        let records = parse_session_deletion_path_records(
            &serde_json::json!([{
                "originalPath": original.display().to_string(),
                "quarantinePath": quarantine.display().to_string(),
                "identity": identity,
            }])
            .to_string(),
        )
        .unwrap();
        let record = &records[0];
        assert!(record.object_identity.is_none());

        assert_eq!(
            deletion_path_state(record).unwrap(),
            DeletionPathState::Blocked(original.display().to_string())
        );
        assert!(original.exists());
        assert!(!quarantine.exists());

        std::fs::remove_file(&original).unwrap();
        assert_eq!(
            deletion_path_state(record).unwrap(),
            DeletionPathState::Missing
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn delete_quarantine_restores_a_mismatch_instead_of_trashing_it() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let media_path = directory.join("quarantine-replaced.mp4");
        std::fs::write(&media_path, b"owned recording").unwrap();
        let mut session = sample_session("quarantine-replaced");
        session.output_path = Some(media_path.display().to_string());
        database.create_session(&session).unwrap();
        database
            .finish_session("quarantine-replaced", "completed", None, None, None)
            .unwrap();
        let operation = database
            .prepare_session_deletions(&["quarantine-replaced".to_string()])
            .unwrap()
            .remove(0);
        let quarantine = PathBuf::from(&operation.paths[0]);
        std::fs::remove_file(&quarantine).unwrap();
        std::fs::write(&quarantine, b"unrelated quarantine replacement").unwrap();

        let pending = database.pending_session_deletions().unwrap().remove(0);
        assert!(pending.paths.is_empty());
        assert!(pending.blocked_paths.is_empty());
        let completion = database
            .complete_session_deletion(&operation.operation_id, &[])
            .unwrap();
        assert!(completion.deleted);
        assert!(!quarantine.exists());
        assert!(!quarantine.parent().unwrap().exists());
        assert_eq!(
            std::fs::read(&media_path).unwrap(),
            b"unrelated quarantine replacement"
        );
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn delete_quarantine_path_keeps_the_recording_file_name() {
        let original = Path::new("/recordings/videorc-session-2026-10-29.mp4");
        let quarantine = session_deletion_quarantine_path(original, "op-id", 1);

        assert_eq!(
            quarantine,
            Path::new("/recordings/.videorc-trash-op-id-1/videorc-session-2026-10-29.mp4")
        );
        assert_eq!(quarantine.file_name(), original.file_name());
        assert_eq!(quarantine.extension().unwrap(), "mp4");
        assert_eq!(
            session_deletion_quarantine_directory(original, &quarantine),
            Some(Path::new("/recordings/.videorc-trash-op-id-1"))
        );
        // A legacy tombstone's hidden file beside the recording has no
        // private folder, so cleanup never touches the recordings folder.
        assert_eq!(
            session_deletion_quarantine_directory(
                original,
                Path::new("/recordings/.videorc-trash-op-id-1")
            ),
            None
        );
    }

    #[test]
    fn delete_quarantine_moves_files_under_their_names_and_completion_removes_the_folders() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap();
        let mp4 = directory.join("videorc-session-named.mp4");
        let mkv = directory.join("videorc-session-named.mkv");
        std::fs::write(&mp4, b"exported recording").unwrap();
        std::fs::write(&mkv, b"capture recording").unwrap();
        let mut session = sample_session("named-delete");
        session.output_path = Some(mkv.display().to_string());
        database.create_session(&session).unwrap();
        database
            .finish_session(
                "named-delete",
                "completed",
                None,
                Some(mp4.display().to_string()),
                None,
            )
            .unwrap();

        let operation = database
            .prepare_session_deletions(&["named-delete".to_string()])
            .unwrap()
            .remove(0);
        assert!(!mp4.exists() && !mkv.exists());
        let resolved = database.pending_session_deletions().unwrap().remove(0);
        assert_eq!(resolved.paths, operation.paths);
        assert!(resolved.blocked_paths.is_empty());
        let mut names = Vec::new();
        for path in resolved.paths.iter().map(PathBuf::from) {
            let folder = path.parent().unwrap();
            assert_eq!(folder.parent().unwrap(), directory);
            assert!(
                folder
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with(".videorc-trash-")
            );
            names.push(path.file_name().unwrap().to_str().unwrap().to_string());
        }
        names.sort();
        assert_eq!(
            names,
            ["videorc-session-named.mkv", "videorc-session-named.mp4"]
        );
        assert_eq!(
            std::fs::read(
                resolved
                    .paths
                    .iter()
                    .find(|path| path.ends_with(".mp4"))
                    .unwrap()
            )
            .unwrap(),
            b"exported recording"
        );

        // Electron moves both to the Trash.
        for path in &resolved.paths {
            std::fs::remove_file(path).unwrap();
        }
        let completion = database
            .complete_session_deletion(&operation.operation_id, &[])
            .unwrap();
        assert!(completion.deleted);
        for path in resolved.paths.iter().map(PathBuf::from) {
            assert!(!path.parent().unwrap().exists(), "{}", path.display());
        }
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn delete_quarantine_folder_restores_a_replacement_to_its_name() {
        let directory = std::env::temp_dir().join(format!(
            "videorc-delete-folder-replacement-{}",
            Uuid::new_v4()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let original = directory.join("videorc-session-replaced.mp4");
        let quarantine = session_deletion_quarantine_path(&original, "op", 0);
        std::fs::write(&original, b"owned recording").unwrap();
        let record = SessionDeletionPathRecord {
            original_path: original.display().to_string(),
            quarantine_path: Some(quarantine.display().to_string()),
            identity: capture_session_file_identity(&original).unwrap(),
            object_identity: capture_session_file_object_identity(&original).unwrap(),
        };
        std::fs::remove_file(&original).unwrap();
        std::fs::write(&original, b"replacement before quarantine").unwrap();

        // The replacement is moved first, fails verification, and goes back.
        assert_eq!(
            deletion_path_state(&record).unwrap(),
            DeletionPathState::Missing
        );
        assert!(!quarantine.exists());
        assert_eq!(
            std::fs::read(&original).unwrap(),
            b"replacement before quarantine"
        );
        remove_empty_session_deletion_quarantine_directory(&record);
        assert!(!quarantine.parent().unwrap().exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn delete_quarantine_folder_that_is_not_a_directory_never_moves_the_file() {
        let directory =
            std::env::temp_dir().join(format!("videorc-delete-folder-taken-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let original = directory.join("videorc-session-taken.mp4");
        let quarantine = session_deletion_quarantine_path(&original, "op", 0);
        std::fs::write(&original, b"owned recording").unwrap();
        let record = SessionDeletionPathRecord {
            original_path: original.display().to_string(),
            quarantine_path: Some(quarantine.display().to_string()),
            identity: capture_session_file_identity(&original).unwrap(),
            object_identity: capture_session_file_object_identity(&original).unwrap(),
        };

        // A file at the folder name fails closed and stays retryable.
        std::fs::write(quarantine.parent().unwrap(), b"not a folder").unwrap();
        assert!(deletion_path_state(&record).is_err());
        assert_eq!(std::fs::read(&original).unwrap(), b"owned recording");
        remove_empty_session_deletion_quarantine_directory(&record);
        assert_eq!(
            std::fs::read(quarantine.parent().unwrap()).unwrap(),
            b"not a folder"
        );
        std::fs::remove_file(quarantine.parent().unwrap()).unwrap();

        // A link at the folder name never carries the file out of the folder.
        #[cfg(unix)]
        {
            let elsewhere = directory.join("elsewhere");
            std::fs::create_dir(&elsewhere).unwrap();
            std::os::unix::fs::symlink(&elsewhere, quarantine.parent().unwrap()).unwrap();
            assert_eq!(
                deletion_path_state(&record).unwrap(),
                DeletionPathState::Blocked(original.display().to_string())
            );
            assert_eq!(std::fs::read(&original).unwrap(), b"owned recording");
            assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn delete_quarantine_folder_survives_a_restart_before_and_after_the_move() {
        let (_dir, database, database_path) = file_database();
        let directory = database_path.parent().unwrap().to_path_buf();
        let media_path = directory.join("videorc-session-restart.mp4");
        std::fs::write(&media_path, b"owned recording").unwrap();
        let mut session = sample_session("restart-delete");
        session.output_path = Some(media_path.display().to_string());
        database.create_session(&session).unwrap();
        database
            .finish_session("restart-delete", "completed", None, None, None)
            .unwrap();
        let operation = database
            .prepare_session_deletions(&["restart-delete".to_string()])
            .unwrap()
            .remove(0);
        let quarantine = PathBuf::from(&operation.paths[0]);
        assert_eq!(quarantine.file_name(), media_path.file_name());

        // A crash after the tombstone but before the move: the file is still
        // at its name and the private folder does not exist yet.
        crate::session_ops::rename_session_file_no_replace(&quarantine, &media_path).unwrap();
        std::fs::remove_dir(quarantine.parent().unwrap()).unwrap();
        drop(database);
        let database = Database::open_file_for_tests(&database_path);
        let recovered = database.reconcile_session_deletions().unwrap();
        assert_eq!(recovered.pending, 1);
        assert!(!media_path.exists());
        assert_eq!(std::fs::read(&quarantine).unwrap(), b"owned recording");

        // A crash after the move: the next launch resolves the inner path.
        drop(database);
        let database = Database::open_file_for_tests(&database_path);
        let resolved = database.pending_session_deletions().unwrap().remove(0);
        assert_eq!(resolved.paths, vec![quarantine.display().to_string()]);
        assert!(resolved.blocked_paths.is_empty());
        std::fs::remove_file(&quarantine).unwrap();
        let recovered = database.reconcile_session_deletions().unwrap();
        assert_eq!(recovered.completed, 1);
        assert!(!quarantine.parent().unwrap().exists());
        assert!(database.pending_session_deletions().unwrap().is_empty());
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn session_summary_includes_latest_completed_quality_gate_for_recording_file() {
        use crate::repair::{GateStatus, QualityExpectations, RepairOutcome};

        let database = test_database();
        database
            .create_session(&sample_session("session-1"))
            .unwrap();
        database
            .finish_session(
                "session-1",
                "completed",
                None,
                Some("/tmp/videorc-test.mp4".to_string()),
                Some(1000),
            )
            .unwrap();

        let expectations = QualityExpectations {
            intended_fps: Some(30.0),
            expect_audio: true,
            pipeline_reported_freezes: false,
            pipeline_reported_audio_loss: false,
            still_source: None,
        };
        let mut older_output_job = RepairJob::pending(
            "job-output-ready".to_string(),
            "/tmp/videorc-test.mkv".to_string(),
            &expectations,
            "t0".to_string(),
        );
        older_output_job.complete_with_gate(
            &GateStatus::Ready {
                path: "/tmp/videorc-test.mkv".to_string(),
                sampled: false,
            },
            "t1".to_string(),
        );
        let mut latest_mp4_gate = RepairJob::pending(
            "job-mp4-not-100".to_string(),
            "/tmp/videorc-test.mp4".to_string(),
            &expectations,
            "t0".to_string(),
        );
        latest_mp4_gate.complete_with_gate(
            &GateStatus::NotHundredPercent {
                path: "/tmp/videorc-test.mp4".to_string(),
                reasons: vec!["Frozen video segment detected.".to_string()],
                needs_attention: false,
                sampled: false,
            },
            "t2".to_string(),
        );
        database.upsert_repair_job(&older_output_job).unwrap();
        database.upsert_repair_job(&latest_mp4_gate).unwrap();

        let sessions = database.list_sessions(1).unwrap();
        assert_eq!(
            sessions[0].quality_status,
            Some(GateStatus::NotHundredPercent {
                path: "/tmp/videorc-test.mp4".to_string(),
                reasons: vec!["Frozen video segment detected.".to_string()],
                needs_attention: false,
                sampled: false,
            })
        );
        let page = database.list_session_items_page(None, 1).unwrap();
        assert_eq!(page.items[0].quality_status, sessions[0].quality_status);

        let mut running_fast_gate = RepairJob::pending(
            "job-running-fast-not-100".to_string(),
            "/tmp/videorc-test.mp4".to_string(),
            &expectations,
            "t0".to_string(),
        );
        running_fast_gate.mark_running("t3".to_string());
        running_fast_gate.outcome = serde_json::to_value(&GateStatus::NotHundredPercent {
            path: "/tmp/videorc-test.mp4".to_string(),
            reasons: vec!["Only 8fps observed while live.".to_string()],
            needs_attention: false,
            sampled: false,
        })
        .ok();
        database.upsert_repair_job(&running_fast_gate).unwrap();

        let sessions = database.list_sessions(1).unwrap();
        assert_eq!(
            sessions[0].quality_status,
            Some(GateStatus::NotHundredPercent {
                path: "/tmp/videorc-test.mp4".to_string(),
                reasons: vec!["Only 8fps observed while live.".to_string()],
                needs_attention: false,
                sampled: false,
            })
        );
        let page = database.list_session_items_page(None, 1).unwrap();
        assert_eq!(page.items[0].quality_status, sessions[0].quality_status);

        let mut stale_repair_outcome = RepairJob::pending(
            "job-stale-repaired".to_string(),
            "/tmp/videorc-test.mp4".to_string(),
            &expectations,
            "t0".to_string(),
        );
        stale_repair_outcome.complete(
            &RepairOutcome::Repaired {
                path: "/tmp/videorc-test.mp4".to_string(),
                interpolated: true,
            },
            "t3".to_string(),
        );
        stale_repair_outcome.reason =
            Some("quality check deferred because capture started".to_string());
        database.upsert_repair_job(&stale_repair_outcome).unwrap();

        let sessions = database.list_sessions(1).unwrap();
        assert_eq!(
            sessions[0].quality_status,
            Some(GateStatus::NotHundredPercent {
                path: "/tmp/videorc-test.mp4".to_string(),
                reasons: vec!["Only 8fps observed while live.".to_string()],
                needs_attention: false,
                sampled: false,
            })
        );
        let page = database.list_session_items_page(None, 1).unwrap();
        assert_eq!(page.items[0].quality_status, sessions[0].quality_status);

        let malformed_outcomes = [
            (
                "ready-missing-path",
                serde_json::json!({ "status": "ready" }),
            ),
            (
                "ready-path-type",
                serde_json::json!({ "status": "ready", "path": 7 }),
            ),
            (
                "repaired-missing-path",
                serde_json::json!({ "status": "repaired", "interpolated": true }),
            ),
            (
                "repaired-path-type",
                serde_json::json!({ "status": "repaired", "path": false, "interpolated": true }),
            ),
            (
                "repaired-missing-interpolated",
                serde_json::json!({ "status": "repaired", "path": "/tmp/videorc-test.mp4" }),
            ),
            (
                "repaired-interpolated-type",
                serde_json::json!({
                    "status": "repaired",
                    "path": "/tmp/videorc-test.mp4",
                    "interpolated": 1
                }),
            ),
            (
                "not-hundred-percent-missing-path",
                serde_json::json!({ "status": "not-hundred-percent", "reasons": [] }),
            ),
            (
                "not-hundred-percent-path-type",
                serde_json::json!({
                    "status": "not-hundred-percent",
                    "path": 7,
                    "reasons": []
                }),
            ),
            (
                "not-hundred-percent-missing-reasons",
                serde_json::json!({
                    "status": "not-hundred-percent",
                    "path": "/tmp/videorc-test.mp4"
                }),
            ),
            (
                "not-hundred-percent-reasons-type",
                serde_json::json!({
                    "status": "not-hundred-percent",
                    "path": "/tmp/videorc-test.mp4",
                    "reasons": "not-an-array"
                }),
            ),
            (
                "not-hundred-percent-reason-element-type",
                serde_json::json!({
                    "status": "not-hundred-percent",
                    "path": "/tmp/videorc-test.mp4",
                    "reasons": ["valid", 7]
                }),
            ),
            (
                "not-hundred-percent-attention-type",
                serde_json::json!({
                    "status": "not-hundred-percent",
                    "path": "/tmp/videorc-test.mp4",
                    "reasons": [],
                    "needs_attention": null
                }),
            ),
            (
                "failed-missing-path",
                serde_json::json!({ "status": "failed", "reason": "probe failed" }),
            ),
            (
                "failed-path-type",
                serde_json::json!({ "status": "failed", "path": 7, "reason": "probe failed" }),
            ),
            (
                "failed-missing-reason",
                serde_json::json!({ "status": "failed", "path": "/tmp/videorc-test.mp4" }),
            ),
            (
                "failed-reason-type",
                serde_json::json!({
                    "status": "failed",
                    "path": "/tmp/videorc-test.mp4",
                    "reason": false
                }),
            ),
        ];
        for (index, (label, outcome)) in malformed_outcomes.into_iter().enumerate() {
            let mut malformed_job = RepairJob::pending(
                format!("job-malformed-{label}"),
                "/tmp/videorc-test.mp4".to_string(),
                &expectations,
                "t0".to_string(),
            );
            malformed_job.status = RepairJobStatus::Completed;
            malformed_job.outcome = Some(outcome);
            malformed_job.updated_at = format!("t3-malformed-{index:02}");
            database.upsert_repair_job(&malformed_job).unwrap();

            // A recognized tag is not enough: legacy summary selection fully
            // deserializes GateStatus and skips malformed rows before
            // considering the next older candidate.
            let sessions = database.list_sessions(1).unwrap();
            assert_eq!(
                sessions[0].quality_status,
                Some(GateStatus::NotHundredPercent {
                    path: "/tmp/videorc-test.mp4".to_string(),
                    reasons: vec!["Only 8fps observed while live.".to_string()],
                    needs_attention: false,
                    sampled: false,
                }),
                "legacy fallback for {label}"
            );
            let page = database.list_session_items_page(None, 1).unwrap();
            assert_eq!(
                page.items[0].quality_status, sessions[0].quality_status,
                "slim fallback for {label}"
            );
        }

        let mut raw_invalid_json_job = RepairJob::pending(
            "job-raw-invalid-json".to_string(),
            "/tmp/videorc-test.mp4".to_string(),
            &expectations,
            "t0".to_string(),
        );
        raw_invalid_json_job.status = RepairJobStatus::Completed;
        raw_invalid_json_job.outcome = Some(serde_json::json!({
            "status": "ready",
            "path": "/tmp/videorc-test.mp4"
        }));
        raw_invalid_json_job.updated_at = "t3-raw-invalid".to_string();
        database.upsert_repair_job(&raw_invalid_json_job).unwrap();
        database
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE repair_jobs SET outcome_json = '{not-json' WHERE id = ?1",
                params![raw_invalid_json_job.id],
            )
            .unwrap();

        let sessions = database.list_sessions(1).unwrap();
        assert_eq!(
            sessions[0].quality_status,
            Some(GateStatus::NotHundredPercent {
                path: "/tmp/videorc-test.mp4".to_string(),
                reasons: vec!["Only 8fps observed while live.".to_string()],
                needs_attention: false,
                sampled: false,
            })
        );
        let page = database.list_session_items_page(None, 1).unwrap();
        assert_eq!(page.items[0].quality_status, sessions[0].quality_status);

        let mut newer_repair_outcome = RepairJob::pending(
            "job-newer-repaired".to_string(),
            "/tmp/videorc-test.mp4".to_string(),
            &expectations,
            "t0".to_string(),
        );
        newer_repair_outcome.complete(
            &RepairOutcome::Repaired {
                path: "/tmp/videorc-test.mp4".to_string(),
                interpolated: true,
            },
            "t4".to_string(),
        );
        database.upsert_repair_job(&newer_repair_outcome).unwrap();

        let sessions = database.list_sessions(1).unwrap();
        assert_eq!(
            sessions[0].quality_status,
            Some(GateStatus::Repaired {
                path: "/tmp/videorc-test.mp4".to_string(),
                interpolated: true,
            })
        );
        let page = database.list_session_items_page(None, 1).unwrap();
        assert_eq!(page.items[0].quality_status, sessions[0].quality_status);
    }

    #[test]
    fn imported_screen_images_infer_names_and_persist_in_order() {
        let database = test_database();
        let first = import_stub_screen(&database, "be-right_back.png");
        let second = import_stub_screen(&database, "ending.png");

        assert_eq!(first.name, "Be Right Back");
        assert_eq!(first.status, StreamScreenStatus::Ready);
        assert_eq!(first.sort_order, 0);
        assert!(first.image_path.ends_with(".png"));
        assert!(Path::new(&first.image_path).exists());
        assert_eq!(second.name, "Ending");
        assert_eq!(second.sort_order, 1);

        let screens = database.list_stream_screens().unwrap();
        assert_eq!(screens.len(), 2);
        assert_eq!(screens[0].id, first.id);
        assert_eq!(screens[1].id, second.id);
    }

    #[test]
    fn blocked_screen_optimizer_does_not_block_session_finalization_commit() {
        let (_dir, database, database_path) = file_database();
        database
            .create_session(&sample_session("finalize-during-screen-import"))
            .unwrap();
        let source_path = database_path.parent().unwrap().join("break.png");
        std::fs::write(&source_path, b"source image placeholder").unwrap();

        let (optimizer_started_tx, optimizer_started_rx) = std::sync::mpsc::sync_channel(0);
        let (release_optimizer_tx, release_optimizer_rx) = std::sync::mpsc::sync_channel(0);
        let import_database = database.clone();
        let import_source = source_path.clone();
        let import = std::thread::spawn(move || {
            import_database.import_screen_image_with_optimizer(
                import_source.to_str().unwrap(),
                |_, destination| {
                    optimizer_started_tx.send(()).unwrap();
                    release_optimizer_rx.recv().unwrap();
                    std::fs::write(destination, b"optimized image")?;
                    Ok(())
                },
            )
        });
        optimizer_started_rx.recv().unwrap();

        let (finalized_tx, finalized_rx) = std::sync::mpsc::sync_channel(0);
        let finalize_database = database.clone();
        let finalization = std::thread::spawn(move || {
            let result = finalize_database.finish_session(
                "finalize-during-screen-import",
                "completed",
                Some("2026-08-28T00:00:00Z".to_string()),
                None,
                Some(1_000),
            );
            finalized_tx.send(result).unwrap();
        });
        finalized_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("finalization must not wait for Screen optimization")
            .unwrap();

        release_optimizer_tx.send(()).unwrap();
        import.join().unwrap().unwrap();
        finalization.join().unwrap();
        drop(database);
        std::fs::remove_dir_all(database_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn blocked_session_delete_identity_probe_does_not_block_finalization_commit() {
        let (_dir, database, database_path) = file_database();
        let media_path = database_path.parent().unwrap().join("delete-probe.mkv");
        std::fs::write(&media_path, b"recording").unwrap();
        let mut deleting = sample_session("delete-probe");
        deleting.output_path = Some(media_path.display().to_string());
        database.create_session(&deleting).unwrap();
        database
            .finish_session("delete-probe", "completed", None, None, None)
            .unwrap();
        database
            .create_session(&sample_session("finalize-during-delete-probe"))
            .unwrap();

        let (probe_started_tx, probe_started_rx) = std::sync::mpsc::sync_channel(0);
        let (release_probe_tx, release_probe_rx) = std::sync::mpsc::sync_channel(0);
        let delete_database = database.clone();
        let deletion = std::thread::spawn(move || {
            let mut release_probe_rx = Some(release_probe_rx);
            delete_database.prepare_session_deletions_with_identity(
                &["delete-probe".to_string()],
                |path| {
                    if let Some(release) = release_probe_rx.take() {
                        probe_started_tx.send(()).unwrap();
                        release.recv().unwrap();
                    }
                    capture_session_file_bound_identity(path)
                },
            )
        });
        probe_started_rx.recv().unwrap();

        let (finalized_tx, finalized_rx) = std::sync::mpsc::sync_channel(0);
        let finalize_database = database.clone();
        let finalization = std::thread::spawn(move || {
            let result = finalize_database.finish_session(
                "finalize-during-delete-probe",
                "completed",
                Some("2026-08-28T00:00:00Z".to_string()),
                None,
                Some(1_000),
            );
            finalized_tx.send(result).unwrap();
        });
        finalized_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("finalization must not wait for deletion identity hashing")
            .unwrap();

        release_probe_tx.send(()).unwrap();
        let operation = deletion.join().unwrap().unwrap().remove(0);
        finalization.join().unwrap();
        std::fs::remove_file(&operation.paths[0]).unwrap();
        database
            .complete_session_deletion(&operation.operation_id, &[])
            .unwrap();
        drop(database);
        std::fs::remove_dir_all(database_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn blocked_session_delete_completion_probe_does_not_block_finalization_commit() {
        let (_dir, database, database_path) = file_database();
        let media_path = database_path.parent().unwrap().join("delete-complete.mkv");
        std::fs::write(&media_path, b"recording").unwrap();
        let mut deleting = sample_session("delete-complete");
        deleting.output_path = Some(media_path.display().to_string());
        database.create_session(&deleting).unwrap();
        database
            .finish_session("delete-complete", "completed", None, None, None)
            .unwrap();
        let operation = database
            .prepare_session_deletions(&["delete-complete".to_string()])
            .unwrap()
            .remove(0);
        database
            .create_session(&sample_session("finalize-during-delete-complete"))
            .unwrap();

        let (probe_started_tx, probe_started_rx) = std::sync::mpsc::sync_channel(0);
        let (release_probe_tx, release_probe_rx) = std::sync::mpsc::sync_channel(0);
        let complete_database = database.clone();
        let operation_id = operation.operation_id.clone();
        let completion = std::thread::spawn(move || {
            let mut release_probe_rx = Some(release_probe_rx);
            complete_database.complete_session_deletion_with_inspector(
                &operation_id,
                &[],
                |record| {
                    if let Some(release) = release_probe_rx.take() {
                        probe_started_tx.send(()).unwrap();
                        release.recv().unwrap();
                    }
                    deletion_path_state(record)
                },
            )
        });
        probe_started_rx.recv().unwrap();

        let (finalized_tx, finalized_rx) = std::sync::mpsc::sync_channel(0);
        let finalize_database = database.clone();
        let finalization = std::thread::spawn(move || {
            let result = finalize_database.finish_session(
                "finalize-during-delete-complete",
                "completed",
                Some("2026-08-28T00:00:00Z".to_string()),
                None,
                Some(1_000),
            );
            finalized_tx.send(result).unwrap();
        });
        finalized_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("finalization must not wait for deletion path reconciliation")
            .unwrap();

        release_probe_tx.send(()).unwrap();
        let pending = completion.join().unwrap().unwrap();
        assert!(!pending.deleted);
        finalization.join().unwrap();
        std::fs::remove_file(&operation.paths[0]).unwrap();
        database
            .complete_session_deletion(&operation.operation_id, &[])
            .unwrap();
        drop(database);
        std::fs::remove_dir_all(database_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn imported_screen_images_reject_unsupported_formats() {
        let database = test_database();
        let (_dir, path) = temp_screen_image("notes.txt");

        let error = database
            .import_screen_image_with_optimizer(path.to_str().unwrap(), |_, _| {
                panic!("unsupported inputs should not be optimized");
            })
            .unwrap_err();

        assert!(error.to_string().contains("PNG, JPEG, or WebP"));
    }

    /// Plan 268: the FFmpeg the import would use, with the encoders a test
    /// needs to make its own fixture; `None` (and why) otherwise.
    fn video_fixture_ffmpeg(encoders: &[&str]) -> Option<String> {
        let path = crate::ffmpeg::for_tests::real_ffmpeg()?;
        let output = Command::new(&path)
            .args(["-hide_banner", "-encoders"])
            .output()
            .unwrap();
        let listed = String::from_utf8_lossy(&output.stdout).to_string();
        for encoder in encoders {
            if !listed.contains(&format!(" {encoder} ")) {
                crate::ffmpeg::for_tests::skip(&format!("{path} has no {encoder} encoder"));
                return None;
            }
        }
        Some(path)
    }

    /// A lavfi test video with a 1 kHz tone, made at test time.
    fn make_video_fixture(ffmpeg: &str, path: &Path, seconds: &str, codecs: &[String]) {
        let status = Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args([
                "-f",
                "lavfi",
                "-i",
                &format!("testsrc2=size=320x180:rate=30:duration={seconds}"),
            ])
            .args([
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency=1000:sample_rate=48000:duration={seconds}"),
            ])
            .args(codecs)
            .arg("-shortest")
            .arg(path)
            .status()
            .expect("run ffmpeg");
        assert!(
            status.success(),
            "fixture encode failed for {}",
            path.display()
        );
    }

    #[test]
    fn a_video_takeover_imports_with_its_still_sound_and_level() {
        let Some(ffmpeg) = video_fixture_ffmpeg(&["aac"]) else {
            return;
        };
        let Some(mut codecs) = crate::repair::test_h264_encode_args(&ffmpeg, "video takeover")
        else {
            return;
        };
        codecs.extend(["-c:a", "aac"].map(String::from));
        let dir = TestTempDir::new("video-takeover");
        let source = dir.join("my-intro.mp4");
        make_video_fixture(&ffmpeg, &source, "2", &codecs);
        let database = test_database();

        let screen = database
            .import_screen_video(source.to_str().unwrap(), &ffmpeg)
            .expect("import");
        assert_eq!(screen.name, "My Intro");
        assert!(Path::new(&screen.image_path).is_file(), "the still");
        let video = screen.video.clone().expect("a video record");
        assert!(video.file_path.ends_with(&format!("{}.mp4", screen.id)));
        assert!(Path::new(&video.file_path).is_file());
        assert!(
            (1_900..=2_100).contains(&video.duration_ms),
            "{}",
            video.duration_ms
        );
        assert_eq!((video.width, video.height), (320, 180));
        assert_eq!(video.fps_milli, 30_000);
        let audio = video.audio_path.clone().expect("the sound");
        let pcm =
            crate::sound_store::read_wav_s16_stereo_48k(&std::fs::read(&audio).unwrap()).unwrap();
        let frames = pcm.len() / 2;
        assert!(
            (90_000..=100_000).contains(&frames),
            "{frames} frames of sound"
        );
        assert!(video.level_db.is_finite());
        assert!(!video.loop_playback);

        // Listed as it was imported, and its options change.
        let listed = database.list_stream_screens().unwrap();
        assert_eq!(listed[0].video, Some(video.clone()));
        let looped = database
            .set_stream_screen_video_options(&screen.id, Some(true), Some(40.0))
            .unwrap();
        let looped_video = looped.video.unwrap();
        assert!(looped_video.loop_playback);
        assert_eq!(looped_video.volume_db, crate::video_takeover::MAX_VOLUME_DB);

        // Delete takes the still, the video and the sound.
        database.delete_stream_screen(&screen.id).unwrap();
        assert!(!Path::new(&screen.image_path).exists());
        assert!(!Path::new(&video.file_path).exists());
        assert!(!Path::new(&audio).exists());
    }

    /// Plan 268 V3: picture and sound line up after import. A fixture turns
    /// white and starts a 1 kHz tone at 1.000 s; the first white frame's
    /// time and the tone's first sample in the extracted WAV, moved by the
    /// stored offset, agree within one frame plus 5 ms (AAC priming and the
    /// MP4 edit list included).
    #[test]
    fn a_video_takeovers_sound_lines_up_with_its_picture() {
        let Some(ffmpeg) = video_fixture_ffmpeg(&["aac"]) else {
            return;
        };
        let Some(h264) = crate::repair::test_h264_encode_args(&ffmpeg, "video takeover sync")
        else {
            return;
        };
        let dir = TestTempDir::new("video-takeover-sync");
        let source = dir.join("flash.mp4");
        let status = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-f", "lavfi", "-i", "color=c=black:s=160x90:r=30:d=2"])
            .args(["-f", "lavfi", "-i", "color=c=white:s=160x90:r=30:d=2"])
            .args([
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=1000:sample_rate=48000:duration=2",
            ])
            .args([
                "-filter_complex",
                "[0:v][1:v]overlay=enable='gte(t,1)'[v];[2:a]volume=enable='lt(t,1)':volume=0[a]",
            ])
            .args(["-map", "[v]", "-map", "[a]"])
            .args(h264)
            .args(["-c:a", "aac"])
            .arg(&source)
            .status()
            .unwrap();
        assert!(status.success());
        let database = test_database();
        let screen = database
            .import_screen_video(source.to_str().unwrap(), &ffmpeg)
            .unwrap();
        let video = screen.video.unwrap();

        // The first white frame, as the player decodes it.
        let gray = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(&video.file_path)
            .args([
                "-an",
                "-vf",
                "format=gray",
                "-r",
                "30",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .output()
            .unwrap();
        let frame_bytes = 160 * 90;
        let white_frame = gray
            .stdout
            .chunks_exact(frame_bytes)
            .position(|frame| {
                frame.iter().map(|&value| u64::from(value)).sum::<u64>() / frame_bytes as u64 > 128
            })
            .expect("a white frame");
        let picture_s = white_frame as f64 / 30.0;

        // The tone's first loud sample in the extracted sound.
        let pcm = crate::sound_store::read_wav_s16_stereo_48k(
            &std::fs::read(video.audio_path.unwrap()).unwrap(),
        )
        .unwrap();
        let tone_frame = pcm
            .chunks_exact(2)
            .position(|frame| frame[0].unsigned_abs() > 2_000)
            .expect("the tone");
        let sound_s = tone_frame as f64 / 48_000.0 + video.audio_offset_ms as f64 / 1000.0;
        assert!(
            (picture_s - sound_s).abs() <= 1.0 / 30.0 + 0.005,
            "picture at {picture_s:.4} s, sound at {sound_s:.4} s (offset {} ms)",
            video.audio_offset_ms
        );
    }

    #[test]
    fn a_webm_video_takeover_imports() {
        let Some(ffmpeg) = video_fixture_ffmpeg(&[]) else {
            return;
        };
        let dir = TestTempDir::new("video-takeover-webm");
        let source = dir.join("b-roll.webm");
        // Pre-encoded VP9 + Opus fixture: the shipped macOS LGPL FFmpeg
        // decodes WebM natively without bundling libvpx/libopus encoders.
        std::fs::write(
            &source,
            include_bytes!("../tests/fixtures/video-takeover.webm"),
        )
        .expect("write webm fixture");
        let database = test_database();
        let screen = database
            .import_screen_video(source.to_str().unwrap(), &ffmpeg)
            .expect("import");
        let video = screen.video.expect("a video record");
        assert!(video.file_path.ends_with(".webm"));
        assert!(video.audio_path.is_some());
    }

    #[test]
    fn a_video_takeover_import_refuses_what_cannot_play() {
        let Some(ffmpeg) = video_fixture_ffmpeg(&[]) else {
            return;
        };
        let dir = TestTempDir::new("video-takeover-refusals");
        let database = test_database();

        let not_video = dir.join("notes.txt");
        std::fs::write(&not_video, b"text").unwrap();
        let error = database
            .import_screen_video(not_video.to_str().unwrap(), &ffmpeg)
            .unwrap_err();
        assert_eq!(error.to_string(), crate::video_takeover::REFUSAL_NOT_VIDEO);

        let broken = dir.join("broken.mp4");
        std::fs::write(&broken, b"not a video at all").unwrap();
        let error = database
            .import_screen_video(broken.to_str().unwrap(), &ffmpeg)
            .unwrap_err();
        assert_eq!(error.to_string(), crate::video_takeover::REFUSAL_FORMAT);
        assert!(database.list_stream_screens().unwrap().is_empty());
    }

    #[test]
    fn a_picture_takeover_reads_and_writes_no_video_field() {
        let database = test_database();
        let screen = import_stub_screen(&database, "plain.png");
        assert!(screen.video.is_none());
        let json = serde_json::to_value(&screen).unwrap();
        assert!(json.get("video").is_none(), "no `video` key: {json}");
        let error = database
            .set_stream_screen_video_options(&screen.id, Some(true), None)
            .unwrap_err();
        assert_eq!(error.to_string(), "This takeover is not a video.");
    }

    #[test]
    fn stream_screens_can_be_renamed_reordered_and_deleted() {
        let database = test_database();
        let first = import_stub_screen(&database, "first.png");
        let second = import_stub_screen(&database, "second.png");

        let renamed = database
            .rename_stream_screen(&first.id, "  Main Break  ")
            .unwrap();
        assert_eq!(renamed.name, "Main Break");

        let reordered = database
            .reorder_stream_screens(&[second.id.clone(), first.id.clone()])
            .unwrap();
        assert_eq!(reordered[0].id, second.id);
        assert_eq!(reordered[0].sort_order, 0);
        assert_eq!(reordered[1].id, first.id);
        assert_eq!(reordered[1].sort_order, 1);

        let first_image_path = renamed.image_path.clone();
        assert!(Path::new(&first_image_path).exists());
        database.delete_stream_screen(&first.id).unwrap();
        assert!(!Path::new(&first_image_path).exists());

        let screens = database.list_stream_screens().unwrap();
        assert_eq!(screens.len(), 1);
        assert_eq!(screens[0].id, second.id);
    }

    #[test]
    fn stream_screen_delete_keeps_active_row_and_asset_when_database_commit_fails() {
        let database = test_database();
        let screen = import_stub_screen(&database, "break.png");
        let image_path = PathBuf::from(&screen.image_path);
        database.activate_stream_screen(&screen.id).unwrap();
        database
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_stream_screen_delete
                 BEFORE DELETE ON stream_screens
                 BEGIN
                   SELECT RAISE(ABORT, 'injected delete failure');
                 END;",
            )
            .unwrap();

        let error = database.delete_stream_screen(&screen.id).unwrap_err();

        assert!(error.to_string().contains("injected delete failure"));
        assert!(image_path.is_file(), "asset deletion must follow DB commit");
        assert_eq!(
            database.active_stream_screen().unwrap().unwrap().id,
            screen.id,
            "row deletion and activeScreenId clear must roll back together"
        );
    }

    #[test]
    fn stream_screens_report_missing_when_optimized_file_disappears() {
        let database = test_database();
        let screen = import_stub_screen(&database, "break.png");
        std::fs::remove_file(&screen.image_path).unwrap();

        let screens = database.list_stream_screens().unwrap();
        assert_eq!(screens[0].status, StreamScreenStatus::Missing);
    }

    #[test]
    fn persisted_screen_path_outside_managed_root_is_pathless_missing_everywhere() {
        let (_dir, database, database_path) = file_database();
        let screen = import_stub_screen(&database, "break.png");
        let outside = database_path.parent().unwrap().join("outside-screen.png");
        std::fs::write(&outside, b"must survive").unwrap();
        database
            .lock()
            .unwrap()
            .execute(
                "UPDATE stream_screens SET image_path = ?2 WHERE id = ?1",
                params![screen.id, outside.display().to_string()],
            )
            .unwrap();

        let listed = database.list_stream_screens().unwrap().remove(0);
        assert_eq!(listed.status, StreamScreenStatus::Missing);
        assert!(listed.image_path.is_empty(), "invalid paths must not leak");
        let fetched = database.stream_screen_by_id(&screen.id).unwrap();
        assert_eq!(fetched.status, StreamScreenStatus::Missing);
        assert!(fetched.image_path.is_empty());
        assert!(database.activate_stream_screen(&screen.id).is_err());

        let compositor = database.revalidate_stream_screen_for_compositor(StreamScreen {
            image_path: outside.display().to_string(),
            ..screen.clone()
        });
        assert_eq!(compositor.status, StreamScreenStatus::Missing);
        assert!(compositor.image_path.is_empty());

        database.delete_stream_screen(&screen.id).unwrap();
        assert!(
            outside.exists(),
            "invalid outside target must never be deleted"
        );
        assert!(database.stream_screen_by_id(&screen.id).is_err());
    }

    #[test]
    fn persisted_screen_nonregular_target_is_missing_and_never_removed() {
        let (_dir, database, _) = file_database();
        let screen = import_stub_screen(&database, "break.png");
        let managed_path = PathBuf::from(&screen.image_path);
        std::fs::remove_file(&managed_path).unwrap();
        std::fs::create_dir(&managed_path).unwrap();

        let listed = database.list_stream_screens().unwrap().remove(0);
        assert_eq!(listed.status, StreamScreenStatus::Missing);
        assert!(listed.image_path.is_empty());
        database.delete_stream_screen(&screen.id).unwrap();
        assert!(
            managed_path.is_dir(),
            "nonregular managed targets must not be consumed by file deletion"
        );
    }

    #[cfg(unix)]
    #[test]
    fn persisted_screen_symlink_and_managed_root_symlink_are_rejected() {
        use std::os::unix::fs::symlink;

        let (_dir, database, database_path) = file_database();
        let screen = import_stub_screen(&database, "break.png");
        let managed_path = PathBuf::from(&screen.image_path);
        let outside = database_path.parent().unwrap().join("outside.png");
        std::fs::write(&outside, b"outside").unwrap();
        std::fs::remove_file(&managed_path).unwrap();
        symlink(&outside, &managed_path).unwrap();

        let listed = database.list_stream_screens().unwrap().remove(0);
        assert_eq!(listed.status, StreamScreenStatus::Missing);
        assert!(listed.image_path.is_empty());
        assert!(database.activate_stream_screen(&screen.id).is_err());

        let managed_root = database.screen_assets_dir();
        let original_root = managed_root.with_file_name("Screens-original");
        std::fs::rename(&managed_root, &original_root).unwrap();
        let outside_root = managed_root.with_file_name("Screens-outside");
        std::fs::create_dir(&outside_root).unwrap();
        std::fs::write(outside_root.join(format!("{}.png", screen.id)), b"outside").unwrap();
        symlink(&outside_root, &managed_root).unwrap();

        let listed = database.list_stream_screens().unwrap().remove(0);
        assert_eq!(listed.status, StreamScreenStatus::Missing);
        assert!(listed.image_path.is_empty());
        assert_eq!(std::fs::read(&outside).unwrap(), b"outside");
    }

    #[test]
    fn active_stream_screen_persists_and_clears() {
        let database = test_database();
        let first = import_stub_screen(&database, "first.png");
        let second = import_stub_screen(&database, "second.png");

        assert!(database.active_stream_screen().unwrap().is_none());

        let active = database.activate_stream_screen(&first.id).unwrap();
        assert_eq!(active.id, first.id);
        assert_eq!(
            database.active_stream_screen().unwrap().unwrap().id,
            first.id
        );

        database.activate_stream_screen(&second.id).unwrap();
        assert_eq!(
            database.active_stream_screen().unwrap().unwrap().id,
            second.id
        );

        database.clear_active_stream_screen().unwrap();
        assert!(database.active_stream_screen().unwrap().is_none());
    }

    #[test]
    fn active_stream_screen_is_retired_at_launch() {
        let database = test_database();
        let screen = import_stub_screen(&database, "brb.png");

        assert_eq!(
            database.retire_active_stream_screen_at_launch().unwrap(),
            None
        );

        database.activate_stream_screen(&screen.id).unwrap();
        assert_eq!(
            database.retire_active_stream_screen_at_launch().unwrap(),
            Some(screen.id.clone())
        );
        assert!(database.active_stream_screen().unwrap().is_none());
        // The image itself stays in the library.
        assert_eq!(
            database.stream_screen_by_id(&screen.id).unwrap().id,
            screen.id
        );
    }

    #[test]
    fn active_stream_screen_rejects_missing_images_and_clears_on_delete() {
        let database = test_database();
        let screen = import_stub_screen(&database, "break.png");

        database.activate_stream_screen(&screen.id).unwrap();
        database.delete_stream_screen(&screen.id).unwrap();
        assert!(database.active_stream_screen().unwrap().is_none());

        let missing = import_stub_screen(&database, "missing.png");
        std::fs::remove_file(&missing.image_path).unwrap();
        let error = database.activate_stream_screen(&missing.id).unwrap_err();
        assert!(error.to_string().contains("missing"));
    }

    #[test]
    fn active_stream_screen_missing_read_leaves_retirement_to_output_transition_owner() {
        let database = test_database();
        let screen = import_stub_screen(&database, "break.png");
        database.activate_stream_screen(&screen.id).unwrap();
        std::fs::remove_file(&screen.image_path).unwrap();

        assert!(database.active_stream_screen().unwrap().is_none());
        assert_eq!(
            database.active_stream_screen_selection().unwrap(),
            ActiveStreamScreenSelection::Unavailable {
                screen_id: screen.id.clone()
            },
            "a pure authoritative read must not clear the pointer without clearing output"
        );
        assert_eq!(
            database.active_stream_screen_selection().unwrap(),
            ActiveStreamScreenSelection::Unavailable {
                screen_id: screen.id
            },
            "the transition owner must still be able to observe and retire it"
        );
    }

    #[test]
    fn stream_metadata_draft_backfills_missing_platform_rows_on_load() {
        let database = test_database();

        // An empty override list parses, so the default fallback never fired
        // and the Destinations page drew no per-destination rows for months.
        database
            .save_setting(
                "streamMetadataDraft",
                &serde_json::json!({
                    "title": "Reviewing projects",
                    "description": "Global description",
                    "defaultPrivacy": "public",
                    "targetOverrides": [],
                    "updatedAt": "2026-09-24T21:31:42Z"
                }),
            )
            .unwrap();

        let loaded = database.stream_metadata_draft().unwrap();
        assert_eq!(loaded.title, "Reviewing projects");
        assert_eq!(loaded.description, "Global description");
        assert_eq!(loaded.default_privacy, StreamPrivacy::Public);
        assert_eq!(
            loaded
                .target_overrides
                .iter()
                .map(|target| target.platform)
                .collect::<Vec<_>>(),
            vec![
                StreamPlatform::Youtube,
                StreamPlatform::Twitch,
                StreamPlatform::Kick,
                StreamPlatform::X
            ]
        );
        assert!(
            loaded
                .target_overrides
                .iter()
                .all(|target| !target.customize)
        );
    }

    #[test]
    fn stream_metadata_draft_keeps_customized_rows_and_adds_the_missing_ones() {
        let database = test_database();

        let mut draft = default_stream_metadata_draft("old".to_string());
        draft.title = "Launch stream".to_string();
        draft
            .target_overrides
            .retain(|target| target.platform == StreamPlatform::Twitch);
        let twitch = draft.target_overrides.first_mut().unwrap();
        twitch.customize = true;
        twitch.title = "Twitch launch".to_string();
        twitch.twitch_category_name = Some("Just Chatting".to_string());

        let saved = database.save_stream_metadata_draft(draft).unwrap();
        assert_eq!(
            saved
                .target_overrides
                .iter()
                .map(|target| target.platform)
                .collect::<Vec<_>>(),
            vec![
                StreamPlatform::Twitch,
                StreamPlatform::Youtube,
                StreamPlatform::Kick,
                StreamPlatform::X
            ]
        );
        let twitch = &saved.target_overrides[0];
        assert!(twitch.customize);
        assert_eq!(twitch.title, "Twitch launch");
        assert_eq!(
            twitch.twitch_category_name.as_deref(),
            Some("Just Chatting")
        );
        assert!(
            saved
                .target_overrides
                .iter()
                .all(|target| target.updated_at == saved.updated_at)
        );
        assert_eq!(database.stream_metadata_draft().unwrap(), saved);
    }

    #[test]
    fn stream_metadata_draft_defaults_and_persists() {
        let database = test_database();

        let default_draft = database.stream_metadata_draft().unwrap();
        assert_eq!(default_draft.default_privacy, StreamPrivacy::Private);
        assert_eq!(
            default_draft
                .target_overrides
                .iter()
                .map(|target| target.platform)
                .collect::<Vec<_>>(),
            vec![
                StreamPlatform::Youtube,
                StreamPlatform::Twitch,
                StreamPlatform::Kick,
                StreamPlatform::X
            ]
        );
        assert_eq!(
            default_draft
                .target_overrides
                .iter()
                .find(|target| target.platform == StreamPlatform::Twitch)
                .unwrap()
                .twitch_language
                .as_deref(),
            Some("en")
        );

        let mut draft = default_stream_metadata_draft("old".to_string());
        draft.title = "Launch stream".to_string();
        draft.description = "Global description".to_string();
        draft.default_privacy = StreamPrivacy::Unlisted;
        let twitch = draft
            .target_overrides
            .iter_mut()
            .find(|target| target.platform == StreamPlatform::Twitch)
            .unwrap();
        twitch.customize = true;
        twitch.title = "Twitch launch".to_string();
        twitch.description = "Twitch description".to_string();
        twitch.privacy = StreamPrivacy::Public;
        twitch.twitch_category_id = Some("509658".to_string());
        twitch.twitch_category_name = Some("Just Chatting".to_string());
        twitch.twitch_language = Some("es".to_string());

        let saved = database.save_stream_metadata_draft(draft).unwrap();
        assert_ne!(saved.updated_at, "old");
        assert!(
            saved
                .target_overrides
                .iter()
                .all(|target| target.updated_at == saved.updated_at)
        );
        assert_eq!(
            saved
                .target_overrides
                .iter()
                .find(|target| target.platform == StreamPlatform::Twitch)
                .unwrap()
                .twitch_category_name
                .as_deref(),
            Some("Just Chatting")
        );

        assert_eq!(database.stream_metadata_draft().unwrap(), saved);
    }

    #[test]
    fn platform_accounts_persist_without_exposing_secret_refs() {
        let database = test_database();

        let account = database
            .upsert_platform_account(UpsertPlatformAccount {
                platform: StreamPlatform::Youtube,
                account_id: "channel-123".to_string(),
                account_label: "Main Channel".to_string(),
                account_handle: Some("@main".to_string()),
                avatar_url: Some("https://example.test/avatar.png".to_string()),
                scopes: vec![
                    "youtube.force-ssl".to_string(),
                    " youtube.readonly ".to_string(),
                    "youtube.force-ssl".to_string(),
                    "".to_string(),
                ],
                token_secret_ref: Some("platform:youtube:channel-123:access".to_string()),
                refresh_token_secret_ref: Some("platform:youtube:channel-123:refresh".to_string()),
                stream_key_secret_ref: Some("platform:youtube:channel-123:stream-key".to_string()),
                expires_at: Some("2026-06-03T12:00:00Z".to_string()),
                status: PlatformAccountStatus::Connected,
            })
            .unwrap();

        assert_eq!(account.platform, StreamPlatform::Youtube);
        assert_eq!(account.account_label, "Main Channel");
        assert_eq!(
            account.scopes,
            vec![
                "youtube.force-ssl".to_string(),
                "youtube.readonly".to_string()
            ]
        );
        assert!(account.access_token_present);
        assert!(account.refresh_token_present);
        assert!(account.stream_key_present);

        let json = serde_json::to_string(&account).unwrap();
        assert!(!json.contains("secretRef"));
        assert!(!json.contains("platform:youtube"));

        let accounts = database.list_platform_accounts().unwrap();
        assert_eq!(accounts, vec![account]);
    }

    #[test]
    fn platform_accounts_are_one_per_platform_and_disconnect_deletes_secrets() {
        let database = test_database();
        database
            .upsert_platform_account(UpsertPlatformAccount {
                platform: StreamPlatform::Twitch,
                account_id: "first".to_string(),
                account_label: "First Twitch".to_string(),
                account_handle: None,
                avatar_url: None,
                scopes: vec!["channel:manage:broadcast".to_string()],
                token_secret_ref: Some("platform:twitch:first:access".to_string()),
                refresh_token_secret_ref: None,
                stream_key_secret_ref: Some("platform:twitch:first:stream-key".to_string()),
                expires_at: None,
                status: PlatformAccountStatus::Connected,
            })
            .unwrap();
        let updated = database
            .upsert_platform_account(UpsertPlatformAccount {
                platform: StreamPlatform::Twitch,
                account_id: "second".to_string(),
                account_label: "Second Twitch".to_string(),
                account_handle: Some("second".to_string()),
                avatar_url: None,
                scopes: vec!["channel:read:stream_key".to_string()],
                token_secret_ref: Some("platform:twitch:second:access".to_string()),
                refresh_token_secret_ref: Some("platform:twitch:second:refresh".to_string()),
                stream_key_secret_ref: None,
                expires_at: None,
                status: PlatformAccountStatus::NeedsReconnect,
            })
            .unwrap();

        let accounts = database.list_platform_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, updated.id);
        assert_eq!(accounts[0].account_id, "second");
        assert!(accounts[0].refresh_token_present);
        assert!(!accounts[0].stream_key_present);

        let mut deleted = Vec::new();
        let disconnected = database
            .disconnect_platform_account_with_secret_deleter(StreamPlatform::Twitch, |secret_ref| {
                deleted.push(secret_ref.to_string());
                Ok(())
            })
            .unwrap()
            .unwrap();
        assert_eq!(disconnected.account_id, "second");
        assert_eq!(
            deleted,
            vec![
                "platform:twitch:second:access".to_string(),
                "platform:twitch:second:refresh".to_string()
            ]
        );
        assert!(database.list_platform_accounts().unwrap().is_empty());
    }

    #[test]
    fn platform_account_reconnect_preserves_refresh_token_for_same_account() {
        let database = test_database();
        database
            .upsert_platform_account(UpsertPlatformAccount {
                platform: StreamPlatform::Youtube,
                account_id: "channel-123".to_string(),
                account_label: "Main Channel".to_string(),
                account_handle: Some("@main".to_string()),
                avatar_url: None,
                scopes: vec!["youtube.force-ssl".to_string()],
                token_secret_ref: Some("platform:youtube:oauth:access".to_string()),
                refresh_token_secret_ref: Some("platform:youtube:oauth:refresh".to_string()),
                stream_key_secret_ref: None,
                expires_at: None,
                status: PlatformAccountStatus::Connected,
            })
            .unwrap();

        let reconnected = database
            .upsert_platform_account(UpsertPlatformAccount {
                platform: StreamPlatform::Youtube,
                account_id: "channel-123".to_string(),
                account_label: "Main Channel".to_string(),
                account_handle: Some("@main".to_string()),
                avatar_url: Some("https://example.test/avatar.png".to_string()),
                scopes: vec!["youtube.force-ssl".to_string()],
                token_secret_ref: Some("platform:youtube:oauth:access".to_string()),
                refresh_token_secret_ref: None,
                stream_key_secret_ref: None,
                expires_at: None,
                status: PlatformAccountStatus::Connected,
            })
            .unwrap();

        assert!(reconnected.refresh_token_present);
        let credentials = database.list_platform_account_credentials().unwrap();
        assert_eq!(
            credentials[0].refresh_token_secret_ref.as_deref(),
            Some("platform:youtube:oauth:refresh")
        );
    }

    #[test]
    fn platform_account_reconnect_without_refresh_token_clears_other_account_token() {
        let database = test_database();
        database
            .upsert_platform_account(UpsertPlatformAccount {
                platform: StreamPlatform::Youtube,
                account_id: "channel-123".to_string(),
                account_label: "Main Channel".to_string(),
                account_handle: Some("@main".to_string()),
                avatar_url: None,
                scopes: vec!["youtube.force-ssl".to_string()],
                token_secret_ref: Some("platform:youtube:oauth:access".to_string()),
                refresh_token_secret_ref: Some("platform:youtube:oauth:refresh".to_string()),
                stream_key_secret_ref: None,
                expires_at: None,
                status: PlatformAccountStatus::Connected,
            })
            .unwrap();

        let switched = database
            .upsert_platform_account(UpsertPlatformAccount {
                platform: StreamPlatform::Youtube,
                account_id: "channel-456".to_string(),
                account_label: "Brand Channel".to_string(),
                account_handle: Some("@brand".to_string()),
                avatar_url: None,
                scopes: vec!["youtube.force-ssl".to_string()],
                token_secret_ref: Some("platform:youtube:oauth:access".to_string()),
                refresh_token_secret_ref: None,
                stream_key_secret_ref: None,
                expires_at: None,
                status: PlatformAccountStatus::Connected,
            })
            .unwrap();

        assert!(!switched.refresh_token_present);
        let credentials = database.list_platform_account_credentials().unwrap();
        assert_eq!(credentials[0].refresh_token_secret_ref, None);
    }

    #[test]
    fn newer_oauth_generation_wins_even_when_pending_stages_replay_out_of_order() {
        let database = test_database();
        database
            .upsert_platform_account(oauth_account("original", "platform:x:oauth:original"))
            .unwrap();
        let original = database
            .platform_account_write_expectation(StreamPlatform::X)
            .unwrap();
        let account_a = oauth_account("account-a", "platform:x:oauth:candidate:a:access");
        let expected_a =
            PlatformAccountWriteExpectation::for_account(&account_a, original.generation + 1);
        let account_b = oauth_account("account-b", "platform:x:oauth:candidate:b:access");

        let b = database
            .compare_and_upsert_platform_account(
                account_b.clone(),
                Some(&expected_a),
                expected_a.generation + 1,
                true,
                true,
                || Ok(()),
            )
            .unwrap();
        assert!(matches!(b, PlatformAccountCasOutcome::Applied(_)));
        let a = database
            .compare_and_upsert_platform_account(
                account_a,
                Some(&original),
                original.generation + 1,
                true,
                true,
                || Ok(()),
            )
            .unwrap();
        assert!(matches!(a, PlatformAccountCasOutcome::Stale(_)));
        let credentials = database.list_platform_account_credentials().unwrap();
        assert_eq!(credentials[0].account.account_id, "account-b");
        assert_eq!(credentials[0].token_secret_ref, account_b.token_secret_ref);
    }

    #[test]
    fn disconnect_tombstone_rejects_stale_refresh_and_pre_disconnect_reconnect() {
        let database = test_database();
        database
            .upsert_platform_account(oauth_account("account-a", "platform:x:oauth:a"))
            .unwrap();
        let stale = database
            .platform_account_write_expectation(StreamPlatform::X)
            .unwrap();
        let pending_generation = stale.generation + 5;
        database
            .disconnect_platform_account_with_generation_and_secret_deleter(
                StreamPlatform::X,
                pending_generation,
                |_| Ok(()),
            )
            .unwrap();
        let tombstone = database
            .platform_account_write_expectation(StreamPlatform::X)
            .unwrap();
        assert!(!tombstone.exists);
        assert!(tombstone.generation > pending_generation);

        let stale_refresh = database
            .compare_and_upsert_platform_account(
                oauth_account("account-a", "platform:x:oauth:a"),
                Some(&stale),
                stale.generation + 1,
                false,
                false,
                || panic!("stale refresh must not rewrite deleted secrets"),
            )
            .unwrap();
        assert!(matches!(stale_refresh, PlatformAccountCasOutcome::Stale(_)));
        let stale_reconnect = database
            .compare_and_upsert_platform_account(
                oauth_account("account-b", "platform:x:oauth:b"),
                Some(&stale),
                stale.generation + 1,
                true,
                true,
                || Ok(()),
            )
            .unwrap();
        assert!(matches!(
            stale_reconnect,
            PlatformAccountCasOutcome::Stale(_)
        ));
        assert!(database.list_platform_accounts().unwrap().is_empty());

        let fresh_reconnect = database
            .compare_and_upsert_platform_account(
                oauth_account("account-c", "platform:x:oauth:c"),
                Some(&tombstone),
                tombstone.generation + 1,
                true,
                true,
                || Ok(()),
            )
            .unwrap();
        assert!(matches!(
            fresh_reconnect,
            PlatformAccountCasOutcome::Applied(_)
        ));
        assert_eq!(
            database.list_platform_accounts().unwrap()[0].account_id,
            "account-c"
        );
    }

    #[test]
    fn platform_accounts_reject_custom_and_blank_labels() {
        let database = test_database();
        let error = database
            .upsert_platform_account(UpsertPlatformAccount {
                platform: StreamPlatform::Custom,
                account_id: "custom".to_string(),
                account_label: "Custom".to_string(),
                account_handle: None,
                avatar_url: None,
                scopes: vec![],
                token_secret_ref: None,
                refresh_token_secret_ref: None,
                stream_key_secret_ref: None,
                expires_at: None,
                status: PlatformAccountStatus::Connected,
            })
            .unwrap_err();
        assert!(error.to_string().contains("Custom RTMP"));

        let error = database
            .upsert_platform_account(UpsertPlatformAccount {
                platform: StreamPlatform::X,
                account_id: "x-account".to_string(),
                account_label: " ".to_string(),
                account_handle: None,
                avatar_url: None,
                scopes: vec![],
                token_secret_ref: None,
                refresh_token_secret_ref: None,
                stream_key_secret_ref: None,
                expires_at: None,
                status: PlatformAccountStatus::Connected,
            })
            .unwrap_err();
        assert!(error.to_string().contains("label"));
    }

    #[test]
    fn incomplete_repair_jobs_round_trip_and_exclude_finished() {
        use crate::repair::{QualityExpectations, RepairOutcome};

        let database = test_database();
        let expectations = QualityExpectations {
            intended_fps: Some(30.0),
            expect_audio: true,
            pipeline_reported_freezes: false,
            pipeline_reported_audio_loss: false,
            still_source: None,
        };

        let pending = RepairJob::pending(
            "job-pending".to_string(),
            "/m/a.mp4".to_string(),
            &expectations,
            "t0".to_string(),
        );
        let mut running = RepairJob::pending(
            "job-running".to_string(),
            "/m/b.mp4".to_string(),
            &expectations,
            "t0".to_string(),
        );
        running.mark_running("t1".to_string());
        let mut done = RepairJob::pending(
            "job-done".to_string(),
            "/m/c.mp4".to_string(),
            &expectations,
            "t0".to_string(),
        );
        done.complete(
            &RepairOutcome::Repaired {
                path: "/m/c.mp4".to_string(),
                interpolated: true,
            },
            "t1".to_string(),
        );

        database.upsert_repair_job(&pending).unwrap();
        database.upsert_repair_job(&running).unwrap();
        database.upsert_repair_job(&done).unwrap();

        // Only pending + running come back for resume; the completed job is excluded.
        let mut incomplete = database.incomplete_repair_jobs().unwrap();
        incomplete.sort_by(|a, b| a.id.cmp(&b.id));
        let ids: Vec<_> = incomplete.iter().map(|job| job.id.clone()).collect();
        assert_eq!(
            ids,
            vec!["job-pending".to_string(), "job-running".to_string()]
        );

        // Fields round-trip through the DB.
        let running_back = incomplete
            .iter()
            .find(|job| job.id == "job-running")
            .unwrap();
        assert_eq!(running_back.status, RepairJobStatus::Running);
        assert_eq!(running_back.intended_fps, Some(30.0));
        assert!(running_back.expect_audio);

        // Upsert updates in place: cancelling the pending job removes it from the set.
        let mut cancelled = pending;
        cancelled.cancel("t2".to_string());
        database.upsert_repair_job(&cancelled).unwrap();
        let incomplete = database.incomplete_repair_jobs().unwrap();
        assert_eq!(incomplete.len(), 1);
        assert_eq!(incomplete[0].id, "job-running");
    }
}

#[cfg(test)]
mod cloud_show_session_tests {
    use super::*;

    #[test]
    fn cloud_show_row_is_idempotent_and_closes_without_a_local_file() {
        let db = Database::open_in_memory_for_tests();
        let mut status = Database::cloud_show_status_for_tests();
        db.sync_cloud_show_session(&status).unwrap();
        db.sync_cloud_show_session(&status).unwrap();
        let rows = db.list_sessions(10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Cloud Q&A");
        assert_eq!(rows[0].mode, "cloud-stream");
        assert!(rows[0].output_path.is_none());
        assert!(rows[0].mp4_path.is_none());
        status.room.as_mut().unwrap().live = false;
        db.sync_cloud_show_session(&status).unwrap();
        let rows = db.list_sessions(10).unwrap();
        assert_eq!(rows[0].status, "completed");
        assert!(rows[0].ended_at.is_some());
        assert!(rows[0].duration_ms.is_some_and(|ms| ms >= 0));
        status.room.as_mut().unwrap().live = true;
        db.sync_cloud_show_session(&status).unwrap();
        let reopened = db.list_sessions(10).unwrap();
        assert_eq!(reopened.len(), 1);
        assert!(reopened[0].duration_ms.is_none());
    }
}
