use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::account::SessionState;
use crate::live_chat::{LiveChatProviderState, LiveChatSnapshot};
use crate::protocol::{
    AccountStatus, AiArtifactKind, AiArtifactStatus, AudioMeterSampleSnapshot, BackendHealth,
    BackendLogEvent, DeviceList, DiagnosticStats, EntitlementsSnapshot, HealthEvent,
    PreviewScreenSourceKind, PreviewScreenState, PreviewScreenStatus, RecordingStatus,
    SessionLogEntry, SessionSummary, VideorcAccountSnapshot,
};
use crate::repair::GateStatus;
use crate::screen_capture::DisplayFacts;

// v2 (plan 024 S2): app.version + health.version now carry the DESKTOP app
// version (threaded from Electron `app.getVersion()`), not the backend crate
// version — remote triage keys off this, and every prior bundle read "0.9.0".
const SCHEMA_VERSION: u32 = 2;
const SECRET_REDACTION: &str = "<redacted:secret>";
const DATABASE_PATH_REDACTION: &str = "<redacted:database-path>";

/// How long an export waits for its parts (#3200). They are read side by
/// side, so an export takes at most the longest of them and then the write:
/// [`ExportLimits::worst_case`].
#[derive(Debug, Clone, Copy)]
pub struct ExportLimits {
    /// What the backend holds in memory, its database, its files and the facts
    /// about the machine: milliseconds each, unless the disk is busy or one is
    /// stuck.
    pub quick: Duration,
    /// `ffmpeg -version`: the health check's own limit.
    pub ffmpeg: Duration,
    /// The device list: maybe the rest of a run in flight and then a fresh
    /// one, and macOS gives the FFmpeg probe inside a run 6 s.
    pub devices: Duration,
    /// Redacting the bundle and writing the file.
    pub write: Duration,
}

pub const EXPORT_LIMITS: ExportLimits = ExportLimits {
    quick: Duration::from_secs(5),
    ffmpeg: crate::FFMPEG_STATUS_LIMIT,
    devices: Duration::from_secs(8),
    write: Duration::from_secs(5),
};

impl ExportLimits {
    pub const fn worst_case(&self) -> Duration {
        let mut longest = self.quick;
        if self.ffmpeg.as_millis() > longest.as_millis() {
            longest = self.ffmpeg;
        }
        if self.devices.as_millis() > longest.as_millis() {
            longest = self.devices;
        }
        longest.saturating_add(self.write)
    }
}

/// How one part of the bundle was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExportSectionOutcome {
    Done,
    /// It had no answer at its limit; the bundle went without it.
    TimedOut,
    /// It ended before its limit without an answer: its read failed or
    /// panicked, or an earlier export's read of the same part is still stuck.
    NotRead,
}

/// One part of the bundle, by the name it has there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSection {
    pub name: &'static str,
    pub duration_ms: u64,
    pub outcome: ExportSectionOutcome,
}

/// Reads the parts of one export and keeps how long each took.
#[derive(Debug, Default)]
pub struct ExportSections(Mutex<Vec<ExportSection>>);

impl ExportSections {
    /// `section`'s answer, or `None` once `limit` is over.
    ///
    /// It runs on a blocking thread, so one that blocks (a file, the secrets
    /// store, starting a process) holds no async worker and cannot hold the
    /// export. At the limit a section that waits is dropped, which also stops
    /// an FFmpeg it started. One that is blocked cannot be stopped: it keeps
    /// its thread until the call returns, and its answer goes nowhere.
    ///
    /// It never times out under tokio's paused clock, which does not move on
    /// by itself while a `spawn_blocking` task runs, so a test of a stuck part
    /// uses real time.
    pub async fn read<T: Send + 'static>(
        &self,
        name: &'static str,
        limit: Duration,
        section: impl Future<Output = Option<T>> + Send + 'static,
    ) -> Option<T> {
        let started = std::time::Instant::now();
        let runtime = tokio::runtime::Handle::current();
        let reading = tokio::task::spawn_blocking(move || {
            runtime.block_on(async { tokio::time::timeout(limit, section).await.ok().flatten() })
        });
        let answer = match tokio::time::timeout(limit, reading).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) | Err(_) => None,
        };
        let elapsed = started.elapsed();
        let outcome = match &answer {
            Some(_) => ExportSectionOutcome::Done,
            None if elapsed >= limit => ExportSectionOutcome::TimedOut,
            None => ExportSectionOutcome::NotRead,
        };
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(ExportSection {
                name,
                duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
                outcome,
            });
        answer
    }

    /// Every part read, the slowest first.
    pub fn finish(self) -> Vec<ExportSection> {
        let mut sections = self.0.into_inner().unwrap_or_else(PoisonError::into_inner);
        sections.sort_by_key(|section| std::cmp::Reverse(section.duration_ms));
        sections
    }
}

/// The parts of one export for the backend log, on one line.
pub fn export_sections_summary(sections: &[ExportSection]) -> String {
    let parts: Vec<_> = sections
        .iter()
        .map(|section| {
            let mark = match section.outcome {
                ExportSectionOutcome::Done => "",
                ExportSectionOutcome::TimedOut => " (timed out)",
                ExportSectionOutcome::NotRead => " (not read)",
            };
            format!("{} {} ms{mark}", section.name, section.duration_ms)
        })
        .collect();
    parts.join(", ")
}

/// `write` off the async workers, or an error at `limit`. A write that is
/// stuck keeps its thread, and may still finish the file, whole
/// ([`write_whole`]), after the export has said it failed.
pub async fn write_within<T: Send + 'static>(
    limit: Duration,
    write: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    match tokio::time::timeout(limit, tokio::task::spawn_blocking(write)).await {
        Ok(written) => written.context("Writing the support bundle stopped unexpectedly")?,
        Err(_) => bail!(
            "The support bundle was not written within {} seconds",
            limit.as_secs()
        ),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundleExportParams {
    pub output_directory: Option<String>,
    pub ffmpeg_path: Option<String>,
    /// The Electron app version (`app.getVersion()`), forwarded from the
    /// renderer. The backend only knows its own crate version, which is
    /// decoupled from the shipped app version (plan 024 S2).
    #[serde(default)]
    pub app_version: Option<String>,
    #[serde(default)]
    pub renderer_diagnostics: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundleExportResult {
    pub path: String,
    pub included_sections: Vec<String>,
    pub redaction_summary: SupportBundleRedactionSummary,
}

#[derive(Debug, Clone)]
pub struct SupportBundleExportInput {
    pub output_directory: Option<PathBuf>,
    /// The Electron app version (plan 024 S2); a missing/empty value degrades
    /// to the backend crate version rather than an empty string.
    pub app_version: Option<String>,
    pub renderer_diagnostics: Option<Value>,
    pub database_path: PathBuf,
    pub health: BackendHealth,
    pub devices: DeviceList,
    pub displays: SupportBundleDisplays,
    pub last_audio_meter: Option<AudioMeterSampleSnapshot>,
    pub entitlements: EntitlementsSnapshot,
    /// `None`, here and below: not read in time, see `export_sections`.
    pub recording: Option<RecordingStatus>,
    pub diagnostics: Option<DiagnosticStats>,
    pub logs: Vec<BackendLogEvent>,
    pub sessions: Vec<SessionSummary>,
    /// What this machine measured in the performance check. Secret- and
    /// path-free by contract, so it is embedded without redaction.
    pub performance_check: Option<crate::protocol::PerformanceCheckResult>,
    /// The last 2 h of metrics journal lines; `None` while the journal is off.
    pub metrics_journal: Option<Vec<Value>>,
    /// The Videorc account as the desktop holds it, against the secrets store
    /// (plan 215 A6).
    pub account: Option<SupportBundleAccount>,
    /// The chat provider rows as they stand (plan 215 A6).
    pub live_chat: Option<SupportBundleLiveChat>,
    /// The computer: OS, CPU, memory, GPUs and drivers, and its power state
    /// when the bundle was made (#3113). `None` leaves the section out.
    pub machine: Option<crate::machine_facts::MachineFacts>,
    /// How each part above was read (#3200).
    pub export_sections: Vec<ExportSection>,
    /// Extra secret values scrubbed by exact match (plain, URL-encoded, and
    /// JSON-escaped) before shape matching and in the final pass over the
    /// finished file (plan 285 S1). Values shorter than 8 bytes are ignored.
    pub known_secrets: Vec<String>,
}

/// The Videorc account as the support bundle sees it (plan 215 A6): whether
/// the app shows a signed-in account, whether a session token is on disk, and
/// whether the secrets store could be read at all. The first two disagree
/// exactly when a streamer "is signed in" while chat says sign in; the third
/// tells an unreadable store from a signed-out one. Booleans only: never the
/// token, never the identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundleAccount {
    pub signed_in: bool,
    pub token_present: bool,
    pub store_readable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store_error: Option<String>,
}

impl SupportBundleAccount {
    pub fn from_state(account: &VideorcAccountSnapshot, session: &SessionState) -> Self {
        Self {
            signed_in: account.status == AccountStatus::SignedIn,
            token_present: session.is_signed_in(),
            store_readable: !matches!(session, SessionState::Unreadable(_)),
            store_error: match session {
                SessionState::Unreadable(error) => Some(error.clone()),
                SessionState::SignedIn | SessionState::SignedOut => None,
            },
        }
    }
}

/// The chat provider rows (plan 215 A6): which destination reads and sends,
/// which waits on a sign-in, and the last error on file, with the session they
/// belong to. Never the messages.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundleLiveChat {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub providers: Vec<LiveChatProviderState>,
}

impl SupportBundleLiveChat {
    pub fn from_snapshot(snapshot: &LiveChatSnapshot) -> Self {
        Self {
            session_id: snapshot.session_id.clone(),
            providers: snapshot.providers.clone(),
        }
    }
}

/// The Displays section (plan 213 F3): what macOS says of each display, the
/// one the screen preview captures and at what size, and the last screen and
/// camera capture log lines (never the whole log).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundleDisplays {
    pub displays: Vec<DisplayFacts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub captured: Option<SupportBundleCapturedDisplay>,
    pub capture_log: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundleCapturedDisplay {
    pub source_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_id: Option<u32>,
    pub state: PreviewScreenState,
    /// The display's own pixel size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_height: Option<u32>,
    /// The size the capture asks for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_height: Option<u32>,
    /// The size its frames arrive at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_height: Option<u32>,
}

impl SupportBundleCapturedDisplay {
    /// The display the screen preview captures; `None` while it captures a
    /// window or nothing.
    pub fn from_status(status: &PreviewScreenStatus) -> Option<Self> {
        if status.source_kind != Some(PreviewScreenSourceKind::Screen) {
            return None;
        }
        let source_id = status.source_id.clone()?;
        Some(Self {
            display_id: crate::screen_capture::parse_screencapturekit_display_id(&source_id),
            source_id,
            state: status.state.clone(),
            native_width: status.native_width,
            native_height: status.native_height,
            requested_width: status.requested_width,
            requested_height: status.requested_height,
            actual_width: status.actual_width,
            actual_height: status.actual_height,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundle {
    pub schema_version: u32,
    pub generated_at: String,
    pub app: SupportBundleApp,
    pub health: Value,
    pub devices: DeviceList,
    pub displays: Value,
    pub camera_connections: Vec<crate::device_watch::CameraConnectionEvent>,
    pub last_audio_meter: Option<AudioMeterSampleSnapshot>,
    pub entitlements: Value,
    pub recording: Value,
    pub diagnostics: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renderer_diagnostics: Option<Value>,
    pub logs: Value,
    pub sessions: Vec<SupportBundleSessionSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub performance_check: Option<crate::protocol::PerformanceCheckResult>,
    /// Plan 166 S1: the last 2 h of metrics journal lines, only while the
    /// journal is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics_journal: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows_mf_probe: Option<Value>,
    /// Plan 215 A6: `{ signedIn, tokenPresent, storeReadable }`, so a bundle
    /// shows an app that says signed in over a store with no token.
    pub account: Value,
    /// Plan 215 A6: the chat provider rows.
    pub live_chat: Value,
    /// #3113: the computer and its power state at export.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<Value>,
    /// #3200: how long each part of this bundle took to read, the slowest
    /// first, and which ran out of time and are missing here.
    pub export_sections: Vec<ExportSection>,
    pub redaction_summary: SupportBundleRedactionSummary,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundleApp {
    pub version: String,
    pub commit: Option<String>,
    pub platform: String,
    pub run_mode: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundleSessionSummary {
    pub id: String,
    pub title: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub status: String,
    pub mode: String,
    pub output_file: Option<String>,
    pub mp4_file: Option<String>,
    pub stream_preset: Option<String>,
    pub container: Option<String>,
    pub duration_ms: Option<i64>,
    pub quality_status: Option<GateStatus>,
    pub final_diagnostics: Option<DiagnosticStats>,
    pub health_events: Vec<HealthEvent>,
    pub session_logs: Vec<SessionLogEntry>,
    pub ai_artifacts: Vec<SupportBundleAiArtifact>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundleAiArtifact {
    pub id: String,
    pub session_id: String,
    pub kind: AiArtifactKind,
    pub status: AiArtifactStatus,
    pub file: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundleRedactionSummary {
    pub secret_values: u32,
    pub database_paths: u32,
    pub media_paths: u32,
    pub home_paths: u32,
    pub url_credentials: u32,
    pub ai_artifact_bodies: u32,
}

impl SupportBundleRedactionSummary {
    fn merge(&mut self, other: SupportBundleRedactionSummary) {
        self.secret_values += other.secret_values;
        self.database_paths += other.database_paths;
        self.media_paths += other.media_paths;
        self.home_paths += other.home_paths;
        self.url_credentials += other.url_credentials;
        self.ai_artifact_bodies += other.ai_artifact_bodies;
    }
}

pub fn export_support_bundle(input: SupportBundleExportInput) -> Result<SupportBundleExportResult> {
    let directory = input
        .output_directory
        .clone()
        .unwrap_or_else(|| default_support_bundle_directory(&input.database_path));
    std::fs::create_dir_all(&directory).with_context(|| {
        format!(
            "Could not create support bundle directory {}",
            directory.display()
        )
    })?;

    let known_secrets = input.known_secrets.clone();
    let mut bundle = build_support_bundle(input)?;
    let filename = format!(
        "videorc-support-bundle-{}.json",
        Utc::now().format("%Y%m%d-%H%M%SZ")
    );
    let path = directory.join(filename);
    let raw_json = serde_json::to_string_pretty(&bundle)?;
    let (final_json, extra_redactions) = scrub_finished_bundle_json(&raw_json, &known_secrets);
    let had_extra = extra_redactions != SupportBundleRedactionSummary::default();
    bundle.redaction_summary.merge(extra_redactions);
    let json = if had_extra {
        let updated = serde_json::to_string_pretty(&bundle)?;
        scrub_finished_bundle_json(&updated, &known_secrets).0
    } else {
        final_json
    };
    write_whole(&path, json.as_bytes())
        .with_context(|| format!("Could not write support bundle {}", path.display()))?;

    let mut sections = included_sections();
    sections.retain(|name| {
        !bundle
            .export_sections
            .iter()
            .any(|part| part.name == name && part.outcome != ExportSectionOutcome::Done)
    });
    if bundle.metrics_journal.is_some() {
        sections.push("metricsJournal".into());
    }
    if bundle.windows_mf_probe.is_some() {
        sections.push("windowsMfProbe".into());
    }
    if bundle.machine.is_some() {
        sections.push("machine".into());
    }
    Ok(SupportBundleExportResult {
        path: path.display().to_string(),
        included_sections: sections,
        redaction_summary: bundle.redaction_summary,
    })
}

/// Writes beside `path` and renames once complete, so a file with a bundle's
/// name is never cut short, whenever the write is given up on or ends.
fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let staged = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4()));
    let written = (|| {
        let mut file = std::fs::File::create(&staged)?;
        file.write_all(bytes)?;
        // On the disk before it takes the bundle's name.
        file.sync_all()?;
        drop(file);
        crate::atomic_file::replace_file(&staged, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    written
}

/// A part of the bundle, or a mark in its place when it was not read. Only
/// `recording`, `diagnostics`, `account` and `liveChat` are marked this way;
/// `devices` carries a warning and `health.ffmpeg` its timed-out message. An
/// unread `sessions`, `displays`, `displays.captured`, `lastAudioMeter`,
/// `performanceCheck`, `metricsJournal` or `machine` is empty, null or absent
/// in its place: only `exportSections` tells it from an empty answer.
fn section_value<T: Serialize>(section: Option<T>) -> Result<Value> {
    Ok(match section {
        Some(section) => serde_json::to_value(section)?,
        None => serde_json::json!({ "notRead": true }),
    })
}

pub fn build_support_bundle(input: SupportBundleExportInput) -> Result<SupportBundle> {
    let mut redaction_summary = SupportBundleRedactionSummary::default();
    let secret_needles = known_secret_needles(&input.known_secrets);
    // Resolve the reported app version ONCE: the Electron app version when the
    // renderer forwarded it, else the crate version — never empty (plan 024 S2).
    let app_version = input
        .app_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let mut health = serde_json::to_value(input.health)?;
    // health.version reads the same crate version at its source (main.rs); make
    // the bundle copy agree with app.version so both identify the shipped build.
    if let Some(object) = health.as_object_mut() {
        object.insert(
            "version".to_string(),
            serde_json::Value::String(app_version.clone()),
        );
    }
    let mut entitlements = serde_json::to_value(input.entitlements)?;
    let mut recording = section_value(input.recording)?;
    let mut diagnostics = section_value(input.diagnostics)?;
    let mut renderer_diagnostics = input.renderer_diagnostics;
    let mut displays = serde_json::to_value(input.displays)?;
    let mut logs = serde_json::to_value(input.logs)?;
    let mut account = section_value(input.account)?;
    let mut live_chat = section_value(input.live_chat)?;
    let mut machine = input.machine.map(serde_json::to_value).transpose()?;
    let mut windows_mf_probe = match crate::windows_mf_probe::load_report(&input.database_path) {
        Ok(report) => report.map(serde_json::to_value).transpose()?,
        Err(_) => Some(
            serde_json::json!({ "state": "invalid", "reason": "Stored Media Foundation probe report failed bounded schema validation; other support evidence is retained." }),
        ),
    };
    if let Some(report) = windows_mf_probe.as_mut() {
        redact_value_with_secrets(report, &secret_needles, &mut redaction_summary);
    }

    redact_value_with_secrets(&mut health, &secret_needles, &mut redaction_summary);
    redact_value_with_secrets(&mut entitlements, &secret_needles, &mut redaction_summary);
    redact_value_with_secrets(&mut recording, &secret_needles, &mut redaction_summary);
    redact_value_with_secrets(&mut diagnostics, &secret_needles, &mut redaction_summary);
    if let Some(value) = renderer_diagnostics.as_mut() {
        redact_value_with_secrets(value, &secret_needles, &mut redaction_summary);
    }
    redact_value_with_secrets(&mut displays, &secret_needles, &mut redaction_summary);
    redact_value_with_secrets(&mut logs, &secret_needles, &mut redaction_summary);
    // Booleans pass the redactor untouched, so `tokenPresent` survives its
    // "token" key; a store error is a message like any other.
    redact_value_with_secrets(&mut account, &secret_needles, &mut redaction_summary);
    redact_value_with_secrets(&mut live_chat, &secret_needles, &mut redaction_summary);
    // Device and plan names only, but every section passes the redactor.
    if let Some(value) = machine.as_mut() {
        redact_value_with_secrets(value, &secret_needles, &mut redaction_summary);
    }
    let mut metrics_journal = input.metrics_journal.map(Value::Array);
    if let Some(lines) = metrics_journal.as_mut() {
        redact_value_with_secrets(lines, &secret_needles, &mut redaction_summary);
    }
    let metrics_journal = metrics_journal.and_then(|lines| match lines {
        Value::Array(lines) => Some(lines),
        _ => None,
    });

    let devices = redact_devices(input.devices, &secret_needles, &mut redaction_summary);
    let camera_connections = redact_camera_connections(
        crate::device_watch::recent_camera_connections(),
        &secret_needles,
        &mut redaction_summary,
    );
    let last_audio_meter = input
        .last_audio_meter
        .map(|meter| redact_audio_meter(meter, &secret_needles, &mut redaction_summary));
    let performance_check = input
        .performance_check
        .map(|check| redact_performance_check(check, &secret_needles, &mut redaction_summary));

    let (sessions, session_redactions) =
        redact_sessions_with_secrets(input.sessions, &secret_needles);
    redaction_summary.merge(session_redactions);

    Ok(SupportBundle {
        schema_version: SCHEMA_VERSION,
        generated_at: Utc::now().to_rfc3339(),
        app: SupportBundleApp {
            version: app_version,
            commit: support_bundle_commit(),
            platform: std::env::consts::OS.to_string(),
            run_mode: backend_run_mode(),
        },
        health,
        devices,
        displays,
        camera_connections,
        last_audio_meter,
        entitlements,
        recording,
        diagnostics,
        renderer_diagnostics,
        logs,
        sessions,
        performance_check,
        metrics_journal,
        windows_mf_probe,
        account,
        live_chat,
        machine,
        export_sections: input.export_sections,
        redaction_summary,
    })
}

#[cfg(test)]
fn redact_value(value: &mut Value, summary: &mut SupportBundleRedactionSummary) {
    redact_value_with_secrets(value, &[], summary);
}

fn redact_value_with_secrets(
    value: &mut Value,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) {
    redact_value_with_key(None, value, known_needles, summary);
}

fn redact_value_with_key(
    key: Option<&str>,
    value: &mut Value,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) {
    match value {
        Value::Object(map) => {
            for (child_key, child_value) in map.iter_mut() {
                redact_value_with_key(Some(child_key), child_value, known_needles, summary);
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_value_with_key(key, item, known_needles, summary);
            }
        }
        Value::String(text) => {
            let redacted = redact_string(key, text, known_needles, summary);
            if let Some(redacted) = redacted {
                *text = redacted;
            }
        }
        _ => {}
    }
}

fn redact_string(
    key: Option<&str>,
    text: &str,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) -> Option<String> {
    let key = key.unwrap_or_default();
    let normalized_key = normalize_key(key);
    if is_secret_key(&normalized_key) {
        summary.secret_values += 1;
        return Some(SECRET_REDACTION.to_string());
    }
    if normalized_key == "databasepath" {
        summary.database_paths += 1;
        return Some(DATABASE_PATH_REDACTION.to_string());
    }
    if is_media_path_key(&normalized_key) {
        summary.media_paths += 1;
        return Some(redact_to_basename(text));
    }
    if normalized_key.contains("url")
        && let Some((redacted, had_url_creds, secret_count)) = redact_url_detailed(text)
    {
        if had_url_creds {
            summary.url_credentials += 1;
        }
        summary.secret_values += secret_count;
        let final_url =
            redact_inline_sensitive_text(&redacted, known_needles, summary).unwrap_or(redacted);
        return Some(final_url);
    }
    // Both rules run: a raw error line can carry a credentialed URL and a
    // home path at once (plan 216 A5, rendererDiagnostics.recentUserErrors).
    let inline = redact_inline_sensitive_text(text, known_needles, summary);
    match redact_home_path(inline.as_deref().unwrap_or(text)) {
        Some(redacted) => {
            summary.home_paths += 1;
            Some(redacted)
        }
        None => inline,
    }
}

fn redact_devices(
    mut devices: DeviceList,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) -> DeviceList {
    for device in &mut devices.devices {
        device.name =
            redact_message_with_secrets(std::mem::take(&mut device.name), known_needles, summary);
        device.window_title = device
            .window_title
            .take()
            .map(|value| redact_message_with_secrets(value, known_needles, summary));
        device.detail = device
            .detail
            .take()
            .map(|value| redact_message_with_secrets(value, known_needles, summary));
    }
    devices.warnings = devices
        .warnings
        .into_iter()
        .map(|warning| redact_message_with_secrets(warning, known_needles, summary))
        .collect();
    devices
}

fn redact_camera_connections(
    mut events: Vec<crate::device_watch::CameraConnectionEvent>,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) -> Vec<crate::device_watch::CameraConnectionEvent> {
    for event in &mut events {
        event.unique_id = redact_message_with_secrets(
            std::mem::take(&mut event.unique_id),
            known_needles,
            summary,
        );
        event.alternate_unique_id = event
            .alternate_unique_id
            .take()
            .map(|value| redact_message_with_secrets(value, known_needles, summary));
        event.name =
            redact_message_with_secrets(std::mem::take(&mut event.name), known_needles, summary);
        event.device_type = redact_message_with_secrets(
            std::mem::take(&mut event.device_type),
            known_needles,
            summary,
        );
    }
    events
}

fn redact_audio_meter(
    mut meter: AudioMeterSampleSnapshot,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) -> AudioMeterSampleSnapshot {
    meter.microphone_id = meter
        .microphone_id
        .take()
        .map(|value| redact_message_with_secrets(value, known_needles, summary));
    meter.result.message = meter
        .result
        .message
        .take()
        .map(|value| redact_message_with_secrets(value, known_needles, summary));
    meter
}

fn redact_performance_check(
    check: crate::protocol::PerformanceCheckResult,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) -> crate::protocol::PerformanceCheckResult {
    let Ok(mut value) = serde_json::to_value(&check) else {
        return check;
    };
    redact_value_with_secrets(&mut value, known_needles, summary);
    serde_json::from_value(value).unwrap_or(check)
}

#[cfg(test)]
fn redact_sessions(
    sessions: Vec<SessionSummary>,
) -> (
    Vec<SupportBundleSessionSummary>,
    SupportBundleRedactionSummary,
) {
    redact_sessions_with_secrets(sessions, &[])
}

fn redact_sessions_with_secrets(
    sessions: Vec<SessionSummary>,
    known_needles: &[String],
) -> (
    Vec<SupportBundleSessionSummary>,
    SupportBundleRedactionSummary,
) {
    let mut summary = SupportBundleRedactionSummary::default();
    let sessions = sessions
        .into_iter()
        .map(|session| {
            let title = redact_message_with_secrets(session.title, known_needles, &mut summary);
            let output_file = session.output_path.as_deref().map(|path| {
                summary.media_paths += 1;
                redact_to_basename(path)
            });
            let mp4_file = session.mp4_path.as_deref().map(|path| {
                summary.media_paths += 1;
                redact_to_basename(path)
            });
            let ai_artifacts = session
                .ai_artifacts
                .into_iter()
                .map(|artifact| {
                    summary.ai_artifact_bodies += 1;
                    let file = artifact.file_path.as_deref().map(|path| {
                        summary.media_paths += 1;
                        redact_to_basename(path)
                    });
                    SupportBundleAiArtifact {
                        id: artifact.id,
                        session_id: artifact.session_id,
                        kind: artifact.kind,
                        status: artifact.status,
                        file,
                        created_at: artifact.created_at,
                    }
                })
                .collect();
            SupportBundleSessionSummary {
                id: session.id,
                title,
                started_at: session.started_at,
                ended_at: session.ended_at,
                status: session.status,
                mode: session.mode,
                output_file,
                mp4_file,
                stream_preset: session.stream_preset,
                container: session.container,
                duration_ms: session.duration_ms,
                quality_status: session
                    .quality_status
                    .map(|status| redact_quality_status(status, known_needles, &mut summary)),
                final_diagnostics: session.final_diagnostics,
                health_events: session
                    .health_events
                    .into_iter()
                    .map(|event| redact_health_event(event, known_needles, &mut summary))
                    .collect(),
                session_logs: session
                    .session_logs
                    .into_iter()
                    .map(|entry| redact_session_log(entry, known_needles, &mut summary))
                    .collect(),
                ai_artifacts,
            }
        })
        .collect();
    (sessions, summary)
}

fn redact_quality_status(
    status: GateStatus,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) -> GateStatus {
    let mut redact_path = |path: String| {
        summary.media_paths += 1;
        redact_to_basename(&path)
    };

    match status {
        GateStatus::Ready { path, sampled } => GateStatus::Ready {
            path: redact_path(path),
            sampled,
        },
        GateStatus::Repaired { path, interpolated } => GateStatus::Repaired {
            path: redact_path(path),
            interpolated,
        },
        GateStatus::NotHundredPercent {
            path,
            reasons,
            needs_attention,
            sampled,
        } => {
            let path = redact_path(path);
            let reasons = reasons
                .into_iter()
                .map(|reason| redact_message_with_secrets(reason, known_needles, summary))
                .collect();
            GateStatus::NotHundredPercent {
                path,
                reasons,
                needs_attention,
                sampled,
            }
        }
        GateStatus::Failed { path, reason } => {
            let path = redact_path(path);
            let reason = redact_message_with_secrets(reason, known_needles, summary);
            GateStatus::Failed { path, reason }
        }
    }
}

fn redact_health_event(
    mut event: HealthEvent,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) -> HealthEvent {
    event.message = redact_chat_quotes(
        &event.code,
        redact_message_with_secrets(event.message, known_needles, summary),
    );
    event
}

fn redact_session_log(
    mut entry: SessionLogEntry,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) -> SessionLogEntry {
    entry.message = redact_chat_quotes(
        &entry.code,
        redact_message_with_secrets(entry.message, known_needles, summary),
    );
    entry
}

/// Plan 223 L4: a `watchdog-chat-says*` row keeps the count and the class,
/// never a viewer's words. New rows are written that way; a row from
/// before the rule, with the card's quotes ("3 people in the last 2
/// minutes: “no sound??”, …"), is cut at the quotes here.
pub(crate) fn redact_chat_quotes(code: &str, message: String) -> String {
    if !code.starts_with("watchdog-chat-says") {
        return message;
    }
    match message.find(": \u{201c}") {
        Some(index) => format!("{}.", message[..index].trim_end_matches('.')),
        None => message,
    }
}

fn redact_message_with_secrets(
    message: String,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) -> String {
    redact_string(Some("message"), &message, known_needles, summary).unwrap_or(message)
}

fn included_sections() -> Vec<String> {
    [
        "app",
        "health",
        "devices",
        "displays",
        "cameraConnections",
        "lastAudioMeter",
        "entitlements",
        "recording",
        "diagnostics",
        "rendererDiagnostics",
        "logs",
        "sessions",
        "performanceCheck",
        "account",
        "liveChat",
        "exportSections",
    ]
    .iter()
    .map(|section| (*section).to_string())
    .collect()
}

fn default_support_bundle_directory(database_path: &Path) -> PathBuf {
    database_path
        .parent()
        .map(|parent| parent.join("support-bundles"))
        .unwrap_or_else(|| std::env::temp_dir().join("videorc-support-bundles"))
}

fn support_bundle_commit() -> Option<String> {
    option_env!("VIDEORC_GIT_SHA")
        .or(option_env!("GIT_SHA"))
        .or(option_env!("VERGEN_GIT_SHA"))
        .map(str::to_string)
}

fn backend_run_mode() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.to_str().map(str::to_string))
        .map(|path| {
            if path.contains("/target/") || path.contains("\\target\\") {
                "dev"
            } else {
                "packaged"
            }
        })
        .unwrap_or("unknown")
        .to_string()
}

fn normalize_key(key: &str) -> String {
    key.chars()
        .filter(|ch| *ch != '_' && *ch != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_secret_key(key: &str) -> bool {
    if key == "secretstorebackend" {
        return false;
    }
    key.contains("token")
        || key.contains("secret")
        || key.contains("streamkey")
        || key.contains("apikey")
        || key.contains("authorization")
        || key.contains("password")
}

fn is_media_path_key(key: &str) -> bool {
    key == "outputpath"
        || key == "mp4path"
        || key == "filepath"
        || key == "audiopath"
        || key == "markdownpath"
        || key == "recordingpath"
}

fn redact_to_basename(path: &str) -> String {
    let basename = basename(path).unwrap_or("file");
    format!("<redacted:path:{basename}>")
}

fn basename(path: &str) -> Option<&str> {
    path.rsplit(['/', '\\'])
        .find(|part| !part.trim().is_empty())
}

const MIN_KNOWN_SECRET_LEN: usize = 8;

fn known_secret_needles(secrets: &[String]) -> Vec<String> {
    let mut needles = Vec::new();
    let mut push_unique = |candidate: String| {
        if candidate.len() >= MIN_KNOWN_SECRET_LEN && !needles.contains(&candidate) {
            needles.push(candidate);
        }
    };
    for secret in secrets {
        if secret.len() < MIN_KNOWN_SECRET_LEN {
            continue;
        }
        push_unique(secret.clone());
        push_unique(percent_encode_secret(secret, true));
        push_unique(percent_encode_secret(secret, false));
        if secret.contains(' ') {
            push_unique(form_encode_secret(secret, true));
            push_unique(form_encode_secret(secret, false));
        }
        if let Ok(escaped) = serde_json::to_string(secret)
            && escaped.len() >= 2
        {
            push_unique(escaped[1..escaped.len() - 1].to_string());
        }
    }
    // Longest first so a shorter substring never leaves a partial tail behind.
    needles.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    needles
}

fn percent_encode_secret(secret: &str, uppercase: bool) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(secret.len());
    for byte in secret.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(byte as char);
        } else if uppercase {
            let _ = write!(&mut out, "%{byte:02X}");
        } else {
            let _ = write!(&mut out, "%{byte:02x}");
        }
    }
    out
}

fn form_encode_secret(secret: &str, uppercase: bool) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(secret.len());
    for byte in secret.bytes() {
        if byte == b' ' {
            out.push('+');
        } else if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else if uppercase {
            let _ = write!(&mut out, "%{byte:02X}");
        } else {
            let _ = write!(&mut out, "%{byte:02x}");
        }
    }
    out
}

fn scrub_json_value_strings_and_keys(
    value: &mut Value,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) {
    match value {
        Value::String(text) => {
            if let Some(updated) = redact_inline_sensitive_text(text, known_needles, summary) {
                *text = updated;
            }
        }
        Value::Array(items) => {
            for item in items {
                scrub_json_value_strings_and_keys(item, known_needles, summary);
            }
        }
        Value::Object(map) => {
            let entries = std::mem::take(map);
            for (key, mut entry_value) in entries {
                let scrubbed_key =
                    redact_inline_sensitive_text(&key, known_needles, summary).unwrap_or(key);
                scrub_json_value_strings_and_keys(&mut entry_value, known_needles, summary);
                map.insert(scrubbed_key, entry_value);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Last pass over the finished JSON written to disk (plan 285 S1): runs all
/// shape and known-secret rules on the parsed JSON string-by-string and
/// key-by-key so shape rules can never break JSON syntax, re-serializes, and
/// then runs a final raw-text sweep for known secrets only.
fn scrub_finished_bundle_json(
    json: &str,
    known_secrets: &[String],
) -> (String, SupportBundleRedactionSummary) {
    let mut summary = SupportBundleRedactionSummary::default();
    let needles = known_secret_needles(known_secrets);
    let mut current = if let Ok(mut parsed) = serde_json::from_str::<Value>(json) {
        scrub_json_value_strings_and_keys(&mut parsed, &needles, &mut summary);
        serde_json::to_string_pretty(&parsed).unwrap_or_else(|_| json.to_string())
    } else {
        json.to_string()
    };

    for needle in &needles {
        // Only replace needles that are valid JSON string fragments so the raw
        // sweep can never break JSON quotes or escapes.
        if serde_json::from_str::<String>(&format!("\"{needle}\"")).is_err() {
            continue;
        }
        let hits = current.matches(needle.as_str()).count();
        if hits > 0 {
            current = current.replace(needle.as_str(), SECRET_REDACTION);
            summary.secret_values += hits as u32;
        }
    }

    (current, summary)
}

fn redact_url_detailed(text: &str) -> Option<(String, bool, u32)> {
    let scheme_end = text.find("://")?;
    let scheme = &text[..scheme_end];
    if scheme.is_empty()
        || !scheme.as_bytes()[0].is_ascii_alphabetic()
        || !scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'+')
    {
        return None;
    }
    let after_scheme = scheme_end + 3;
    let tail = &text[after_scheme..];
    // Only a stream address is done as a whole. After a hidden host the query
    // can still hold a key.
    if tail.is_empty() || tail.starts_with("<redacted:rtmp-url>") {
        return None;
    }
    if (scheme.eq_ignore_ascii_case("rtmp") || scheme.eq_ignore_ascii_case("rtmps"))
        && !is_masked_stream_address(tail)
    {
        return Some((format!("{scheme}://<redacted:rtmp-url>"), true, 0));
    }
    let authority_end = tail.find(['/', '?', '#']).unwrap_or(tail.len());
    let authority = &tail[..authority_end];
    let rest = &tail[authority_end..];
    let mut had_url_creds = false;
    let redacted_authority = if authority.contains('@') && !authority.starts_with("<redacted:") {
        let host = authority.rsplit('@').next().unwrap_or(authority);
        had_url_creds = true;
        format!("<redacted:credentials>@{host}")
    } else {
        authority.to_string()
    };
    let (redacted_rest, query_secrets) = match rest.split_once('?') {
        // An SRT address' options can hold the key in more than one way.
        Some((path, options))
            if scheme.eq_ignore_ascii_case("srt")
                && !options.is_empty()
                && !options.starts_with(SECRET_REDACTION)
                && !options.starts_with('•') =>
        {
            (format!("{path}?{SECRET_REDACTION}"), 1)
        }
        _ => redact_sensitive_url_query(rest),
    };
    if !had_url_creds && query_secrets == 0 {
        return None;
    }
    Some((
        format!("{scheme}://{redacted_authority}{redacted_rest}"),
        had_url_creds,
        query_secrets,
    ))
}

/// What `redact_stream_urls` leaves of an address: `host/app/••••`, with
/// `?••••` behind it when there were options.
fn is_masked_stream_address(tail: &str) -> bool {
    // A sentence can go on right behind the address.
    let tail = tail.trim_end_matches(|ch: char| ch.is_ascii_punctuation());
    let address = tail.strip_suffix("?••••").unwrap_or(tail);
    let path = address.find('/').map_or("", |at| &address[at..]);
    tail.contains('•') && !address.contains('?') && crate::state::short_stream_path(path) == path
}

fn redact_sensitive_url_query(rest: &str) -> (String, u32) {
    let Some(query_start) = rest.find('?') else {
        return (rest.to_string(), 0);
    };
    let (prefix, after_q) = rest.split_at(query_start + 1);
    let (query, fragment) = match after_q.find('#') {
        Some(hash) => after_q.split_at(hash),
        None => (after_q, ""),
    };
    let mut secrets = 0u32;
    let mut rebuilt = String::with_capacity(query.len());
    for (index, pair) in query.split('&').enumerate() {
        if index > 0 {
            rebuilt.push('&');
        }
        if let Some((name, value)) = pair.split_once('=')
            && is_sensitive_query_param(name)
            && !value.is_empty()
            && value != SECRET_REDACTION
        {
            rebuilt.push_str(name);
            rebuilt.push('=');
            rebuilt.push_str(SECRET_REDACTION);
            secrets += 1;
        } else {
            rebuilt.push_str(pair);
        }
    }
    if secrets == 0 {
        return (rest.to_string(), 0);
    }
    (format!("{prefix}{rebuilt}{fragment}"), secrets)
}

fn is_sensitive_query_param(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "key"
            | "api_key"
            | "apikey"
            | "token"
            | "access_token"
            | "refresh_token"
            | "auth"
            | "secret"
            | "client_secret"
            | "id_token"
            | "code"
            | "password"
            | "passphrase"
            | "streamid"
            | "stream_key"
            | "streamkey"
            | "sig"
            | "signature"
            | "x-amz-signature"
    )
}

fn redact_inline_sensitive_text(
    text: &str,
    known_needles: &[String],
    summary: &mut SupportBundleRedactionSummary,
) -> Option<String> {
    let mut current = text.to_string();
    let mut changed = false;

    for needle in known_needles {
        let hits = current.matches(needle.as_str()).count();
        if hits > 0 {
            current = current.replace(needle.as_str(), SECRET_REDACTION);
            summary.secret_values += hits as u32;
            changed = true;
        }
    }

    if let Some(updated) = redact_gateway_hosts_in_text(&current, summary) {
        current = updated;
        changed = true;
    }
    if let Some(updated) = redact_urls_in_text(&current, summary) {
        current = updated;
        changed = true;
    }
    if let Some(updated) = redact_auth_headers_in_text(&current, summary) {
        current = updated;
        changed = true;
    }
    if let Some(updated) = redact_named_fields_in_text(&current, summary) {
        current = updated;
        changed = true;
    }
    if let Some(updated) = redact_kv_secrets_in_text(&current, summary) {
        current = updated;
        changed = true;
    }
    if let Some(updated) = redact_prefixed_secrets_in_text(&current, summary) {
        current = updated;
        changed = true;
    }

    changed.then_some(current)
}

/// A person's own Neon AI Gateway, `<branch>-api.ai.<cell>.<region>.aws.neon.tech`
/// in any case (plan 285). It names their account, and it may be of a key
/// that was removed before the file was made, so it goes by its shape.
fn redact_gateway_hosts_in_text(
    text: &str,
    summary: &mut SupportBundleRedactionSummary,
) -> Option<String> {
    let part_of_a_host = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut hits = 0u32;
    while let Some(start) = rest.find(part_of_a_host) {
        let (before, from) = rest.split_at(start);
        let end = from.find(|ch| !part_of_a_host(ch)).unwrap_or(from.len());
        let (word, after) = from.split_at(end);
        out.push_str(before);
        let host = word.trim_end_matches('.');
        let lower = host.to_ascii_lowercase();
        if lower.ends_with(".aws.neon.tech") && lower.contains("-api.ai.") {
            out.push_str(SECRET_REDACTION);
            out.push_str(&word[host.len()..]);
            hits += 1;
        } else {
            out.push_str(word);
        }
        rest = after;
    }
    if hits == 0 {
        return None;
    }
    out.push_str(rest);
    summary.secret_values += hits;
    Some(out)
}

fn redact_urls_in_text(text: &str, summary: &mut SupportBundleRedactionSummary) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut changed = false;
    while let Some(rel) = text[cursor..].find("://") {
        let sep = cursor + rel;
        let scheme_start = text[cursor..sep]
            .char_indices()
            .rfind(|(_, ch)| !ch.is_ascii_alphanumeric() && *ch != '+')
            .map(|(offset, ch)| cursor + offset + ch.len_utf8())
            .unwrap_or(cursor);
        let scheme = &text[scheme_start..sep];
        if scheme.is_empty() || !scheme.as_bytes()[0].is_ascii_alphabetic() {
            out.push_str(&text[cursor..sep + 3]);
            cursor = sep + 3;
            continue;
        }
        let mut end = sep + 3;
        while end < text.len() {
            if text[end..].starts_with("<redacted:")
                && let Some(close) = text[end..].find('>')
            {
                end += close + 1;
                continue;
            }
            let ch = text[end..].chars().next().unwrap();
            if ch.is_whitespace()
                || matches!(
                    ch,
                    '"' | '\'' | ')' | ']' | '}' | '<' | '>' | '`' | '\\' | '”' | '’'
                )
            {
                break;
            }
            end += ch.len_utf8();
        }
        while end > sep + 3 && matches!(text.as_bytes()[end - 1], b'.' | b',' | b';') {
            end -= 1;
        }
        if end == sep + 3 {
            out.push_str(&text[cursor..end]);
            cursor = end;
            continue;
        }
        let candidate = &text[scheme_start..end];
        if let Some((redacted, had_url_creds, secret_count)) = redact_url_detailed(candidate) {
            out.push_str(&text[cursor..scheme_start]);
            out.push_str(&redacted);
            if had_url_creds {
                summary.url_credentials += 1;
            }
            summary.secret_values += secret_count;
            changed = true;
            cursor = end;
        } else {
            out.push_str(&text[cursor..end]);
            cursor = end;
        }
    }
    if !changed {
        return None;
    }
    out.push_str(&text[cursor..]);
    Some(out)
}

fn is_header_value_delimiter(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '"' | '\'' | ',' | ';' | ')' | ']' | '}' | '<' | '>' | '\\'
        )
}

/// One text for the log, with what looks private left out.
pub(crate) fn clean_log_text(text: &str) -> String {
    let text = crate::state::redact_stream_urls(text);
    redact_inline_sensitive_text(&text, &[], &mut SupportBundleRedactionSummary::default())
        .unwrap_or(text)
}

/// A field's name whose value never belongs in a text.
fn is_private_field(name: &str, value: &str) -> bool {
    let name = normalize_key(name);
    is_secret_key(&name)
        || name.contains("passphrase")
        || matches!(
            name.as_str(),
            "cookie" | "setcookie" | "verifier" | "secwebsocketprotocol"
        )
        || (name == "key" && value.len() >= 16 && !value.contains(' '))
}

/// `name: "value"`, in every way a line can quote it (`"`, `'`, `\"`).
fn redact_named_fields_in_text(
    text: &str,
    summary: &mut SupportBundleRedactionSummary,
) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let (mut cursor, mut at) = (0usize, 0usize);
    while let Some(colon) = text[at..].find(':').map(|offset| at + offset) {
        at = colon + 1;
        let name = text[..colon].trim_end_matches(['"', '\'', '\\']);
        let name = name
            .rsplit(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
            .next()
            .unwrap_or_default();
        let rest = text[at..].trim_start_matches(' ');
        let rest = ["Some(", "String(", "Zeroizing("]
            .into_iter()
            .fold(rest, |rest, wrap| rest.strip_prefix(wrap).unwrap_or(rest));
        let slashes = rest.len() - rest.trim_start_matches('\\').len();
        if name.is_empty() || !rest[slashes..].starts_with(['"', '\'']) {
            continue;
        }
        let (quote, value) = rest.split_at(slashes + 1);
        let start = text.len() - value.len();
        // A line that was cut short has no closing quote.
        let mut end = text.len();
        for (offset, _) in value.match_indices(quote) {
            let escaped = slashes == 0 && {
                let before = &value[..offset];
                (before.len() - before.trim_end_matches('\\').len()) % 2 == 1
            };
            if !escaped {
                end = start + offset;
                break;
            }
        }
        let value = &text[start..end];
        if value.is_empty() || value.starts_with(SECRET_REDACTION) || !is_private_field(name, value)
        {
            continue;
        }
        out.push_str(&text[cursor..start]);
        out.push_str(SECRET_REDACTION);
        summary.secret_values += 1;
        (cursor, at) = (end, end);
    }
    if cursor == 0 {
        return None;
    }
    out.push_str(&text[cursor..]);
    Some(out)
}

fn redact_auth_headers_in_text(
    text: &str,
    summary: &mut SupportBundleRedactionSummary,
) -> Option<String> {
    const HEADERS: &[&str] = &[
        "authorization:",
        "x-api-key:",
        "x-goog-api-key:",
        "xi-api-key:",
    ];
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut changed = false;

    while cursor < text.len() {
        let next_match = HEADERS
            .iter()
            .filter_map(|header| {
                lower[cursor..]
                    .find(header)
                    .map(|pos| (cursor + pos, *header))
            })
            .min_by_key(|(pos, _)| *pos);
        let Some((pos, header)) = next_match else {
            break;
        };
        if pos > 0 {
            let prev = text[..pos].chars().next_back().unwrap();
            if prev.is_ascii_alphanumeric() || prev == '_' || prev == '-' {
                out.push_str(&text[cursor..pos + header.len()]);
                cursor = pos + header.len();
                continue;
            }
        }
        let mut val_start = pos + header.len();
        while val_start < text.len() && matches!(text.as_bytes()[val_start], b' ' | b'\t') {
            val_start += 1;
        }
        if header == "authorization:" {
            let rest_lower = &lower[val_start..];
            let scheme_len =
                if rest_lower.starts_with("bearer ") || rest_lower.starts_with("bearer\t") {
                    6
                } else if rest_lower.starts_with("token ")
                    || rest_lower.starts_with("token\t")
                    || rest_lower.starts_with("basic ")
                    || rest_lower.starts_with("basic\t")
                {
                    5
                } else {
                    out.push_str(&text[cursor..val_start]);
                    cursor = val_start;
                    continue;
                };
            val_start += scheme_len;
            while val_start < text.len() && matches!(text.as_bytes()[val_start], b' ' | b'\t') {
                val_start += 1;
            }
        }
        if text[val_start..].starts_with(SECRET_REDACTION) {
            let skip = val_start + SECRET_REDACTION.len();
            out.push_str(&text[cursor..skip]);
            cursor = skip;
            continue;
        }
        let mut val_end = val_start;
        while val_end < text.len() {
            let ch = text[val_end..].chars().next().unwrap();
            if is_header_value_delimiter(ch) {
                break;
            }
            val_end += ch.len_utf8();
        }
        if val_end > val_start {
            out.push_str(&text[cursor..val_start]);
            out.push_str(SECRET_REDACTION);
            summary.secret_values += 1;
            changed = true;
            cursor = val_end;
        } else {
            out.push_str(&text[cursor..val_start]);
            cursor = val_start;
        }
    }

    if !changed {
        return None;
    }
    out.push_str(&text[cursor..]);
    Some(out)
}

fn redact_kv_secrets_in_text(
    text: &str,
    summary: &mut SupportBundleRedactionSummary,
) -> Option<String> {
    const KEYS: &[&str] = &[
        "access_token=",
        "refresh_token=",
        "token_secret=",
        "chat_token=",
        "api_key=",
        "apikey=",
        "stream_key=",
        "streamkey=",
        "client_secret=",
        "secret_key=",
        "passphrase=",
        "password=",
    ];
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut changed = false;

    while cursor < text.len() {
        let next_match = KEYS
            .iter()
            .filter_map(|key| lower[cursor..].find(key).map(|pos| (cursor + pos, *key)))
            .min_by_key(|(pos, _)| *pos);
        let Some((pos, key)) = next_match else {
            break;
        };
        if pos > 0 {
            let prev = text[..pos].chars().next_back().unwrap();
            if prev.is_ascii_alphanumeric() || prev == '_' {
                out.push_str(&text[cursor..pos + key.len()]);
                cursor = pos + key.len();
                continue;
            }
        }
        let val_start = pos + key.len();
        let (quote, inner_start): (Option<&str>, usize) = if text[val_start..].starts_with("\\\"") {
            (Some("\\\""), val_start + 2)
        } else if text[val_start..].starts_with('"') {
            (Some("\""), val_start + 1)
        } else if text[val_start..].starts_with('\'') {
            (Some("'"), val_start + 1)
        } else {
            (None, val_start)
        };
        if text[inner_start..].starts_with(SECRET_REDACTION) {
            let mut skip = inner_start + SECRET_REDACTION.len();
            if let Some(q) = quote
                && text[skip..].starts_with(q)
            {
                skip += q.len();
            }
            out.push_str(&text[cursor..skip]);
            cursor = skip;
            continue;
        }
        let val_end = if let Some(q) = quote {
            let mut scan = inner_start;
            while scan < text.len() {
                if text[scan..].starts_with(q) {
                    break;
                }
                let ch = text[scan..].chars().next().unwrap();
                if ch == '\n' || ch == '\r' {
                    break;
                }
                if q == "\"" && ch == '\\' && scan + 1 < text.len() {
                    let next = text[scan + 1..].chars().next().unwrap();
                    scan += 1 + next.len_utf8();
                    continue;
                }
                scan += ch.len_utf8();
            }
            scan
        } else {
            let mut scan = inner_start;
            while scan < text.len() {
                let ch = text[scan..].chars().next().unwrap();
                if is_header_value_delimiter(ch) || ch == '&' {
                    break;
                }
                scan += ch.len_utf8();
            }
            scan
        };
        if val_end > inner_start {
            if quote.is_some() {
                // Keep the key and quotes intact so JSON escaping stays valid.
                out.push_str(&text[cursor..inner_start]);
                out.push_str(SECRET_REDACTION);
                summary.secret_values += 1;
                changed = true;
                cursor = val_end;
            } else {
                out.push_str(&text[cursor..pos]);
                out.push_str(SECRET_REDACTION);
                summary.secret_values += 1;
                changed = true;
                cursor = val_end;
            }
        } else {
            out.push_str(&text[cursor..inner_start]);
            cursor = inner_start;
        }
    }

    if !changed {
        return None;
    }
    out.push_str(&text[cursor..]);
    Some(out)
}

fn is_secret_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

fn redact_prefixed_secrets_in_text(
    text: &str,
    summary: &mut SupportBundleRedactionSummary,
) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut i = 0usize;
    let mut changed = false;

    while i < bytes.len() {
        if !is_secret_token_byte(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_secret_token_byte(bytes[i]) {
            i += 1;
        }
        let token = &text[start..i];
        if looks_like_prefixed_secret(token) {
            // Keep consuming dotted segments of the same key (e.g. `sk-FAKE.tail.part`)
            // while leaving a trailing sentence period intact.
            while i < bytes.len() && (is_secret_token_byte(bytes[i]) || bytes[i] == b'.') {
                i += 1;
            }
            let mut end = i;
            while end > start && bytes[end - 1] == b'.' {
                end -= 1;
            }
            out.push_str(&text[cursor..start]);
            out.push_str(SECRET_REDACTION);
            summary.secret_values += 1;
            changed = true;
            cursor = end;
        }
    }

    if !changed {
        return None;
    }
    out.push_str(&text[cursor..]);
    Some(out)
}

fn looks_like_prefixed_secret(token: &str) -> bool {
    (token.starts_with("sk-") && token.len() >= 7)
        || (token.starts_with("sk_") && token.len() >= 12)
        || (token.starts_with("vck_") && token.len() >= 8)
        || (token.starts_with("vcst_") && token.len() >= 9)
        || (token.starts_with("nt_live_") && token.len() >= 12)
        || (token.starts_with("napi_") && token.len() >= 9)
        || (token.starts_with("xai-") && token.len() >= 8)
        || (token.starts_with("AIza") && token.len() >= 12)
        || (token.starts_with("gsk_") && token.len() >= 8)
        || (token.starts_with("ghp_") && token.len() >= 8)
        || (token.starts_with("xoxb-") && token.len() >= 9)
        || (token.starts_with("eyJ") && token.len() >= 10)
        || token == "ai-gateway-auth"
        || looks_like_stream_key(token)
}

/// `live_123456789_…` (Twitch) and `ab1d-efgh-…` in four or five groups of
/// four (YouTube).
fn looks_like_stream_key(token: &str) -> bool {
    if let Some(rest) = token.strip_prefix("live_") {
        return rest.len() >= 12 && rest.starts_with(|ch: char| ch.is_ascii_digit());
    }
    let groups = token.split('-');
    matches!(groups.clone().count(), 4 | 5)
        && groups
            .clone()
            .all(|group| group.len() == 4 && !group.contains('_'))
        && token.contains(|ch: char| ch.is_ascii_digit())
        && token.contains(|ch: char| ch.is_ascii_lowercase())
}

fn redact_home_path(text: &str) -> Option<String> {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()?;
    if home.is_empty() || !text.contains(&home) {
        return None;
    }
    Some(text.replace(&home, "~"))
}

#[cfg(test)]
mod tests {
    /// Plan 223 L4: an older chat-says row with the card's quotes loses
    /// them in the bundle; the count-and-class row and every other code
    /// pass through.
    #[test]
    fn a_chat_says_row_keeps_the_count_and_the_class_only() {
        assert_eq!(
            super::redact_chat_quotes(
                "watchdog-chat-says",
                "Chat says they can't hear you. 3 people in the last 2 minutes: \u{201c}no sound??\u{201d}, \u{201c}sin audio\u{201d}.".to_string()
            ),
            "Chat says they can't hear you. 3 people in the last 2 minutes."
        );
        assert_eq!(
            super::redact_chat_quotes(
                "watchdog-chat-says-cleared",
                "Chat has gone quiet about it".to_string()
            ),
            "Chat has gone quiet about it"
        );
        assert_eq!(
            super::redact_chat_quotes(
                "watchdog-chat-says",
                "Chat says they can't hear you. 3 people in the last 2 minutes (audio)."
                    .to_string()
            ),
            "Chat says they can't hear you. 3 people in the last 2 minutes (audio)."
        );
        assert_eq!(
            super::redact_chat_quotes("ffmpeg-warning", "x: \u{201c}y\u{201d}".to_string()),
            "x: \u{201c}y\u{201d}"
        );
    }

    use serde_json::json;

    use super::*;
    use crate::diagnostics::idle_diagnostics;
    use crate::entitlements::current_entitlements;
    use crate::protocol::{
        AiArtifact, AiArtifactStatus, BackendHealth, RecordingState, ToolStatus,
    };
    use crate::recording::idle_status;

    #[test]
    fn support_bundle_includes_valid_probe_and_retains_other_evidence_when_invalid() {
        let root = std::env::temp_dir().join(format!("videorc-mf-bundle-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let mut input = minimal_input(None);
        input.database_path = root.join("db");
        let path = crate::windows_mf_probe::report_path(&input.database_path);
        std::fs::write(
            &path,
            serde_json::to_vec(&crate::windows_mf_probe::test_report()).unwrap(),
        )
        .unwrap();
        let exported = export_support_bundle(input.clone()).unwrap();
        assert!(
            exported
                .included_sections
                .contains(&"windowsMfProbe".to_string())
        );
        let valid = build_support_bundle(input.clone()).unwrap();
        assert_eq!(
            valid.windows_mf_probe.unwrap()["attempts"]
                .as_array()
                .unwrap()
                .len(),
            36
        );
        std::fs::write(&path, b"{invalid json").unwrap();
        let exported = export_support_bundle(input.clone()).unwrap();
        assert!(
            exported
                .included_sections
                .contains(&"windowsMfProbe".to_string())
        );
        let invalid = build_support_bundle(input).unwrap();
        assert_eq!(invalid.windows_mf_probe.unwrap()["state"], "invalid");
        assert!(!invalid.health.is_null());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn support_bundle_redacts_secret_shaped_fields_and_urls() {
        let mut value = json!({
            "streamKey": "abc123",
            "oauthToken": "tok_live",
            "openaiApiKey": "sk-test",
            "chatToken": "chat-token-value",
            "callbackUrl": "https://user:password@example.test/callback",
            "streamUrl": "rtmp://127.0.0.1/live/plain-key",
            "secureStreamUrl": "rtmps://de.pscp.tv:443/x/plain-key"
        });
        let mut summary = SupportBundleRedactionSummary::default();

        redact_value(&mut value, &mut summary);

        assert_eq!(value["streamKey"], SECRET_REDACTION);
        assert_eq!(value["oauthToken"], SECRET_REDACTION);
        assert_eq!(value["openaiApiKey"], SECRET_REDACTION);
        assert_eq!(value["chatToken"], SECRET_REDACTION);
        assert_eq!(
            value["callbackUrl"],
            "https://<redacted:credentials>@example.test/callback"
        );
        assert_eq!(value["streamUrl"], "rtmp://<redacted:rtmp-url>");
        assert_eq!(value["secureStreamUrl"], "rtmps://<redacted:rtmp-url>");
        assert_eq!(summary.secret_values, 4);
        assert_eq!(summary.url_credentials, 3);
    }

    #[test]
    fn support_bundle_redacts_database_and_media_paths() {
        let mut value = json!({
            "databasePath": "/Users/orcdev/Library/Application Support/Videorc/videorc.sqlite3",
            "outputPath": "/Users/orcdev/Movies/Videorc/Recordings/session.mp4",
            "ffmpeg": { "path": "/opt/homebrew/bin/ffmpeg" }
        });
        let mut summary = SupportBundleRedactionSummary::default();

        redact_value(&mut value, &mut summary);

        assert_eq!(value["databasePath"], DATABASE_PATH_REDACTION);
        assert_eq!(value["outputPath"], "<redacted:path:session.mp4>");
        assert_eq!(value["ffmpeg"]["path"], "/opt/homebrew/bin/ffmpeg");
        assert_eq!(summary.database_paths, 1);
        assert_eq!(summary.media_paths, 1);
    }

    #[test]
    fn support_bundle_sessions_drop_ai_content_and_keep_media_basenames_only() {
        let session = SessionSummary {
            file_size_bytes: None,
            scene_label: None,
            id: "session-1".to_string(),
            title: "Test".to_string(),
            started_at: "2026-06-13T00:00:00Z".to_string(),
            ended_at: None,
            status: "complete".to_string(),
            mode: "recording".to_string(),
            output_path: Some("/Users/orcdev/Movies/Videorc/Recordings/raw.mkv".to_string()),
            mp4_path: Some("/Users/orcdev/Movies/Videorc/Recordings/final.mp4".to_string()),
            stream_preset: None,
            container: Some("mp4".to_string()),
            duration_ms: Some(1000),
            quality_status: Some(GateStatus::NotHundredPercent {
                path: r"C:\Users\orcdev\Videos\Videorc\Recordings\final.mp4".to_string(),
                reasons: vec!["missing audio stream".to_string()],
                needs_attention: true,
                sampled: false,
            }),
            final_diagnostics: None,
            layout: crate::protocol::default_layout_settings(),
            sources: crate::protocol::SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: None,
                microphone_id: None,
                test_pattern: true,
            },
            health_events: vec![],
            session_logs: vec![],
            ai_artifacts: vec![AiArtifact {
                id: "artifact-1".to_string(),
                session_id: "session-1".to_string(),
                kind: crate::protocol::AiArtifactKind::Transcript,
                status: AiArtifactStatus::Ready,
                content: json!({ "text": "private transcript body" }),
                file_path: Some(
                    "/Users/orcdev/Library/Application Support/Videorc/transcript.json".to_string(),
                ),
                created_at: "2026-06-13T00:00:01Z".to_string(),
            }],
            comment_count: 0,
            derived_from_session_id: None,
            source_title: None,
            processing_kind: None,
            clean_cut_of_session_id: None,
            clean_cut_mode: None,
            finalization_state: None,
            finalization_error: None,
        };

        let (sessions, summary) = redact_sessions(vec![session]);

        assert_eq!(
            sessions[0].output_file.as_deref(),
            Some("<redacted:path:raw.mkv>")
        );
        assert_eq!(
            sessions[0].mp4_file.as_deref(),
            Some("<redacted:path:final.mp4>")
        );
        assert_eq!(
            sessions[0].ai_artifacts[0].file.as_deref(),
            Some("<redacted:path:transcript.json>")
        );
        assert_eq!(
            sessions[0]
                .quality_status
                .as_ref()
                .and_then(|status| match status {
                    GateStatus::NotHundredPercent { path, .. } => Some(path.as_str()),
                    _ => None,
                }),
            Some("<redacted:path:final.mp4>")
        );
        let json = serde_json::to_string(&sessions).unwrap();
        assert!(!json.contains("private transcript body"));
        assert!(!json.contains(r"C:\Users\orcdev"));
        assert_eq!(summary.ai_artifact_bodies, 1);
        assert_eq!(summary.media_paths, 4);
    }

    #[test]
    fn support_bundle_export_writes_redacted_json() {
        let directory = std::env::temp_dir().join(format!(
            "videorc-support-bundle-test-{}",
            uuid::Uuid::new_v4()
        ));
        // Plan 216 A5: the renderer's error ring ships raw error text, which
        // can carry a home path and a credentialed URL in one line.
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_default();
        let raw_user_error = format!(
            "Live preview layout switch blocked after camera (15s): camera session never delivered a frame ({home}/Library/Logs/camera.log, https://user:password2@example.test/support)."
        );
        let input = SupportBundleExportInput {
            output_directory: Some(directory.clone()),
            // Plan 024 S2: the renderer forwards the Electron app version.
            app_version: Some("0.9.16".to_string()),
            renderer_diagnostics: Some(json!({
                "automaticSourceFallbacks": [
                    {
                        "kind": "automatic-source-fallback",
                        "sourceKind": "camera",
                        "reason": "unavailable-selected",
                        "previousName": "Cam Link 4K",
                        "nextName": "MacBook Pro Camera",
                        "occurredAt": "2026-07-07T21:01:33Z"
                    }
                ],
                "debugUrl": "https://user:password@example.test/support",
                "recentUserErrors": [
                    {
                        "at": "2026-11-03T14:51:46Z",
                        "action": "switch",
                        "object": "the scene",
                        "code": "layout-camera-not-ready",
                        "kind": "known",
                        "title": "Couldn't switch the scene",
                        "raw": raw_user_error
                    }
                ]
            })),
            database_path: directory.join("videorc.sqlite3"),
            health: BackendHealth {
                status: "ok".to_string(),
                // The backend's crate-version health field; the builder must
                // overwrite this bundle copy with the forwarded app version.
                version: "0.9.0".to_string(),
                platform: "macos".to_string(),
                ffmpeg: ToolStatus {
                    path: "/opt/homebrew/bin/ffmpeg".to_string(),
                    available: true,
                    version: Some("ffmpeg test".to_string()),
                    message: None,
                },
                database_path: "/Users/orcdev/Library/Application Support/Videorc/videorc.sqlite3"
                    .to_string(),
                secret_store_backend: "json-file".to_string(),
            },
            devices: DeviceList {
                devices: vec![],
                warnings: vec![],
            },
            displays: SupportBundleDisplays::default(),
            last_audio_meter: Some(AudioMeterSampleSnapshot {
                microphone_id: Some("microphone:coreaudio:42".to_string()),
                result: crate::protocol::AudioMeterResult {
                    status: crate::protocol::AudioMeterStatus::NoFrames,
                    level: None,
                    peak_db: None,
                    mean_db: None,
                    message: Some(
                        "This microphone opened but did not send audio frames.".to_string(),
                    ),
                },
                sampled_at: "2026-07-06T20:46:00Z".to_string(),
            }),
            entitlements: current_entitlements(),
            recording: Some(RecordingStatus {
                state: RecordingState::Idle,
                stream_url: Some("rtmp://127.0.0.1/live/plain-key".to_string()),
                ..idle_status()
            }),
            diagnostics: Some(idle_diagnostics()),
            logs: vec![BackendLogEvent {
                level: "warn".to_string(),
                message: "token sk-test appeared".to_string(),
                timestamp: "2026-06-13T00:00:00Z".to_string(),
            }],
            sessions: vec![],
            performance_check: None,
            metrics_journal: None,
            account: Some(SupportBundleAccount::from_state(
                &crate::account::signed_out_account(),
                &SessionState::SignedOut,
            )),
            live_chat: Some(SupportBundleLiveChat::default()),
            machine: None,
            export_sections: vec![],
            known_secrets: Vec::new(),
        };

        let result = export_support_bundle(input).unwrap();
        let text = std::fs::read_to_string(&result.path).unwrap();

        assert!(text.contains("\"schemaVersion\": 2"));
        // Both app.version and health.version carry the FORWARDED app version,
        // never the backend crate version (plan 024 S2).
        assert!(text.contains("\"version\": \"0.9.16\""));
        assert!(!text.contains("\"version\": \"0.9.0\""));
        assert!(text.contains(DATABASE_PATH_REDACTION));
        assert!(!text.contains("plain-key"));
        assert!(!text.contains("sk-test"));
        assert!(!text.contains("password@example"));
        assert!(text.contains("\"rendererDiagnostics\""));
        assert!(text.contains("\"recentUserErrors\""));
        assert!(text.contains("layout-camera-not-ready"));
        assert!(text.contains("Couldn't switch the scene"));
        assert!(!text.contains("password2@example"));
        if !home.is_empty() {
            assert!(!text.contains(&format!("{home}/Library/Logs")));
            assert!(text.contains("~/Library/Logs/camera.log"));
        }
        assert!(text.contains("\"cameraConnections\""));
        assert!(text.contains("Cam Link 4K"));
        assert!(text.contains("MacBook Pro Camera"));
        assert!(!text.contains("videorc.sqlite3"));
        assert!(text.contains("\"lastAudioMeter\""));
        assert!(text.contains("\"no-frames\""));
        assert!(
            result
                .included_sections
                .contains(&"diagnostics".to_string())
        );
        assert!(
            result
                .included_sections
                .contains(&"rendererDiagnostics".to_string())
        );
        assert!(result.included_sections.contains(&"devices".to_string()));
        assert!(
            result
                .included_sections
                .contains(&"lastAudioMeter".to_string())
        );
        let _ = std::fs::remove_dir_all(directory);
    }

    // Plan 024 S2: an absent/empty forwarded app version degrades to the crate
    // version — never an empty string.
    #[test]
    fn app_version_degrades_to_crate_version_when_absent() {
        for forwarded in [None, Some(String::new()), Some("   ".to_string())] {
            let bundle = build_support_bundle(minimal_input(forwarded)).unwrap();
            assert_eq!(bundle.app.version, env!("CARGO_PKG_VERSION"));
        }
        let bundle = build_support_bundle(minimal_input(Some("0.9.16".to_string()))).unwrap();
        assert_eq!(bundle.app.version, "0.9.16");
    }

    // Plan 216 D3: main's record of the Preview watchdog's decisions rides in
    // rendererDiagnostics.runtimeInfo; the bundle keeps it whole and redacts it.
    #[test]
    fn support_bundle_keeps_and_redacts_the_preview_watchdog_decisions() {
        let mut input = minimal_input(None);
        input.renderer_diagnostics = Some(json!({
            "runtimeInfo": {
                "firstFrameDecisions": [
                    {
                        "at": "2026-11-03T14:51:38.000Z",
                        "watch": "presenting-watch",
                        "decision": "heal",
                        "action": "reset-native-path",
                        "reason": "native presentation is not advancing",
                        "evidence": { "brokenTicks": 9, "nativePresenting": true, "previewHold": null }
                    },
                    {
                        "at": "2026-11-03T14:51:39.000Z",
                        "watch": "presenter",
                        "decision": "presenter-retired",
                        "reason": "Presenter module failed: https://user:hunter2@example.test/helper",
                        "evidence": { "driverKind": "helper-process", "fallbackWindowShown": true }
                    }
                ]
            }
        }));
        let bundle = serde_json::to_value(build_support_bundle(input).unwrap()).unwrap();
        let decisions = bundle["rendererDiagnostics"]["runtimeInfo"]["firstFrameDecisions"]
            .as_array()
            .expect("the decisions are kept");
        assert_eq!(decisions.len(), 2);
        assert_eq!(decisions[0]["action"], json!("reset-native-path"));
        assert_eq!(decisions[0]["evidence"]["brokenTicks"], json!(9));
        assert_eq!(
            decisions[1]["evidence"]["driverKind"],
            json!("helper-process")
        );
        let retired = decisions[1]["reason"].as_str().unwrap();
        assert!(retired.starts_with("Presenter module failed: "));
        assert!(!retired.contains("hunter2"), "{retired}");
    }

    #[test]
    fn support_bundle_carries_metrics_journal_lines_only_when_the_journal_is_on() {
        let off = serde_json::to_value(build_support_bundle(minimal_input(None)).unwrap()).unwrap();
        assert!(off.get("metricsJournal").is_none());
        let mut input = minimal_input(None);
        input.metrics_journal = Some(vec![json!({
            "schemaVersion": 1,
            "kind": "sample",
            "ts": "2026-10-12T10:00:00.000Z",
            "sessionId": "session-1"
        })]);
        let on = serde_json::to_value(build_support_bundle(input).unwrap()).unwrap();
        assert_eq!(on["metricsJournal"][0]["schemaVersion"], json!(1));
        assert_eq!(on["metricsJournal"][0]["sessionId"], json!("session-1"));
    }

    fn screen_status(source_kind: &str, source_id: &str) -> PreviewScreenStatus {
        serde_json::from_value(json!({
            "state": "live",
            "sourceId": source_id,
            "sourceKind": source_kind,
            "targetFps": 30,
            "nativeWidth": 3440,
            "nativeHeight": 1440,
            "requestedWidth": 1920,
            "requestedHeight": 804,
            "actualWidth": 1920,
            "actualHeight": 804,
            "framesCaptured": 120,
            "droppedFrames": 0,
            "includeCursor": true,
            "excludeCurrentProcessWindows": true,
            "updatedAt": "2026-11-01T10:00:00Z",
            "message": "Keynote — Secret Plans"
        }))
        .unwrap()
    }

    fn two_displays() -> Vec<DisplayFacts> {
        vec![
            DisplayFacts {
                id: 1,
                uuid: Some("37D8832A-2D66-02CA-B9F7-8F30A301B230".to_string()),
                name: Some("Built-in Retina Display".to_string()),
                frame: crate::screen_capture::DisplayFrame {
                    x: 0.0,
                    y: 0.0,
                    width: 1512.0,
                    height: 982.0,
                },
                pixel_width: 3024,
                pixel_height: 1964,
                scale: 2.0,
                main: true,
                mirrors: None,
            },
            DisplayFacts {
                id: 2,
                uuid: Some("9A1B0C3D-0000-4000-8000-00000000F213".to_string()),
                name: Some("LG ULTRAWIDE".to_string()),
                frame: crate::screen_capture::DisplayFrame {
                    x: 1512.0,
                    y: 0.0,
                    width: 3440.0,
                    height: 1440.0,
                },
                pixel_width: 3440,
                pixel_height: 1440,
                scale: 1.0,
                main: false,
                mirrors: Some(1),
            },
        ]
    }

    #[test]
    fn the_displays_section_names_each_display_and_the_captured_one_plan_213_f3() {
        let mut input = minimal_input(None);
        input.displays = SupportBundleDisplays {
            displays: two_displays(),
            captured: SupportBundleCapturedDisplay::from_status(&screen_status(
                "screen",
                "screen:screencapturekit:2",
            )),
            capture_log: vec![
                "2026-11-01T10:00:00.000Z INFO videorc_backend::preview_screen: [videorc-capture-sizing] resize=true".to_string(),
                "2026-11-01T10:00:01.000Z WARN videorc_backend::preview_screen: relay stream_key=live_abc123".to_string(),
            ],
        };

        let bundle = serde_json::to_value(build_support_bundle(input).unwrap()).unwrap();

        assert_eq!(
            bundle["displays"],
            json!({
                "displays": [
                    {
                        "id": 1,
                        "uuid": "37D8832A-2D66-02CA-B9F7-8F30A301B230",
                        "name": "Built-in Retina Display",
                        "frame": { "x": 0.0, "y": 0.0, "width": 1512.0, "height": 982.0 },
                        "pixelWidth": 3024,
                        "pixelHeight": 1964,
                        "scale": 2.0,
                        "main": true
                    },
                    {
                        "id": 2,
                        "uuid": "9A1B0C3D-0000-4000-8000-00000000F213",
                        "name": "LG ULTRAWIDE",
                        "frame": { "x": 1512.0, "y": 0.0, "width": 3440.0, "height": 1440.0 },
                        "pixelWidth": 3440,
                        "pixelHeight": 1440,
                        "scale": 1.0,
                        "main": false,
                        "mirrors": 1
                    }
                ],
                "captured": {
                    "sourceId": "screen:screencapturekit:2",
                    "displayId": 2,
                    "state": "live",
                    "nativeWidth": 3440,
                    "nativeHeight": 1440,
                    "requestedWidth": 1920,
                    "requestedHeight": 804,
                    "actualWidth": 1920,
                    "actualHeight": 804
                },
                "captureLog": [
                    "2026-11-01T10:00:00.000Z INFO videorc_backend::preview_screen: [videorc-capture-sizing] resize=true",
                    "2026-11-01T10:00:01.000Z WARN videorc_backend::preview_screen: relay <redacted:secret>"
                ]
            })
        );
        assert!(included_sections().contains(&"displays".to_string()));
    }

    #[test]
    fn a_captured_window_is_no_captured_display_plan_213_f3() {
        let window = screen_status("window", "window:screencapturekit:77");
        assert_eq!(SupportBundleCapturedDisplay::from_status(&window), None);
        let mut idle = screen_status("screen", "screen:screencapturekit:2");
        idle.source_id = None;
        assert_eq!(SupportBundleCapturedDisplay::from_status(&idle), None);
    }

    #[test]
    fn the_displays_section_adds_no_window_title_plan_213_f3() {
        let title = "Secret Plans";
        let mut input = minimal_input(None);
        input.devices.devices = vec![crate::protocol::Device {
            app: None,
            window_title: Some(title.to_string()),
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: "window:screencapturekit:77".to_string(),
            name: format!("Keynote — {title}"),
            kind: crate::protocol::DeviceKind::Window,
            status: crate::protocol::DeviceStatus::Available,
            detail: None,
            width: None,
            height: None,
        }];
        let empty = serde_json::to_string(&build_support_bundle(input.clone()).unwrap()).unwrap();
        assert!(empty.contains(title));
        input.displays = SupportBundleDisplays {
            displays: two_displays(),
            // The window's status message carries its title; the section
            // keeps sizes only.
            captured: SupportBundleCapturedDisplay::from_status(&screen_status(
                "screen",
                "screen:screencapturekit:2",
            )),
            capture_log: vec![
                "2026-11-01T10:00:00.000Z INFO videorc_backend::preview_screen: [capture-generation] source=screen source_id=window:screencapturekit:77".to_string(),
            ],
        };

        let bundle = build_support_bundle(input).unwrap();
        let displays = serde_json::to_string(&bundle.displays).unwrap();
        let full = serde_json::to_string(&bundle).unwrap();

        assert!(!displays.contains(title), "{displays}");
        assert_eq!(full.matches(title).count(), empty.matches(title).count());
    }

    fn minimal_input(app_version: Option<String>) -> SupportBundleExportInput {
        SupportBundleExportInput {
            output_directory: None,
            app_version,
            renderer_diagnostics: None,
            database_path: std::path::PathBuf::from("/tmp/videorc.sqlite3"),
            health: BackendHealth {
                status: "ok".to_string(),
                version: "0.9.0".to_string(),
                platform: "macos".to_string(),
                ffmpeg: ToolStatus {
                    path: "ffmpeg".to_string(),
                    available: true,
                    version: None,
                    message: None,
                },
                database_path: "/tmp/videorc.sqlite3".to_string(),
                secret_store_backend: "json-file".to_string(),
            },
            devices: DeviceList {
                devices: vec![],
                warnings: vec![],
            },
            displays: SupportBundleDisplays::default(),
            last_audio_meter: None,
            entitlements: current_entitlements(),
            recording: Some(idle_status()),
            diagnostics: Some(idle_diagnostics()),
            logs: vec![],
            sessions: vec![],
            performance_check: None,
            metrics_journal: None,
            account: Some(SupportBundleAccount::from_state(
                &crate::account::signed_out_account(),
                &SessionState::SignedOut,
            )),
            live_chat: Some(SupportBundleLiveChat::default()),
            machine: None,
            export_sections: vec![],
            known_secrets: Vec::new(),
        }
    }

    fn signed_in_account() -> VideorcAccountSnapshot {
        VideorcAccountSnapshot {
            status: AccountStatus::SignedIn,
            username: Some("orc_dev".to_string()),
            display_name: Some("Orc Dev".to_string()),
            email: Some("orc@videorc.com".to_string()),
            avatar_url: None,
        }
    }

    /// Plan 215 A6: the bundle says whether the app shows a signed-in
    /// account, whether a token is on disk and whether the store could be
    /// read, as booleans that survive the redactor (`tokenPresent` carries a
    /// "token" key). The streamer's case is the first row: signed in on
    /// screen, no token on disk.
    #[test]
    fn the_account_section_tells_a_shown_sign_in_from_a_stored_token_plan_215_a6() {
        let cases = [
            (
                signed_in_account(),
                SessionState::SignedOut,
                json!({ "signedIn": true, "tokenPresent": false, "storeReadable": true }),
            ),
            (
                signed_in_account(),
                SessionState::SignedIn,
                json!({ "signedIn": true, "tokenPresent": true, "storeReadable": true }),
            ),
            (
                crate::account::signed_out_account(),
                SessionState::SignedOut,
                json!({ "signedIn": false, "tokenPresent": false, "storeReadable": true }),
            ),
            (
                crate::account::signed_out_account(),
                SessionState::Unreadable(
                    "Could not read secret store /Users/orcdev/Library/videorc-secrets.json: permission denied"
                        .to_string(),
                ),
                json!({
                    "signedIn": false,
                    "tokenPresent": false,
                    "storeReadable": false,
                    "storeError": "Could not read secret store /Users/orcdev/Library/videorc-secrets.json: permission denied"
                }),
            ),
        ];
        for (account, session, expected) in cases {
            let mut input = minimal_input(None);
            input.account = Some(SupportBundleAccount::from_state(&account, &session));
            let bundle = build_support_bundle(input).unwrap();
            let mut expected = expected;
            // The redactor folds the home directory in a store error.
            if let Some(Value::String(error)) = expected.get_mut("storeError")
                && let Ok(home) = std::env::var("HOME")
                && !home.is_empty()
            {
                *error = error.replace(&home, "~");
            }
            assert_eq!(bundle.account, expected, "{session:?}");
            let text = serde_json::to_string(&bundle).unwrap();
            assert!(
                !text.contains("orc@videorc.com"),
                "no identity in the bundle"
            );
            assert!(!text.contains("orc_dev"));
        }
        assert!(included_sections().contains(&"account".to_string()));
    }

    /// Plan 215 A6: the chat provider rows ride along, with the session they
    /// belong to and never the messages; a row parked on the Videorc sign-in
    /// is readable as such.
    #[test]
    fn the_machine_section_carries_power_and_gpus_and_is_left_out_without_one() {
        use crate::machine_facts::{CpuClock, MachineFacts, MachineGpu, MachinePower, PowerSource};
        let bundle = build_support_bundle(minimal_input(None)).unwrap();
        assert!(bundle.machine.is_none());
        assert!(
            serde_json::to_value(&bundle)
                .unwrap()
                .get("machine")
                .is_none()
        );

        let mut input = minimal_input(None);
        input.machine = Some(MachineFacts {
            gpus: vec![MachineGpu {
                name: "Intel(R) Iris(R) Xe Graphics".to_string(),
                vendor_id: "0x8086".to_string(),
                driver_version: Some("31.0.101.4502".to_string()),
                ..MachineGpu::default()
            }],
            power: MachinePower {
                source: PowerSource::Battery,
                battery_percent: Some(64),
                power_mode: Some("best-power-efficiency".to_string()),
                cpu_clock: Some(CpuClock {
                    current_mhz: 1190,
                    max_mhz: 2419,
                    limit_percent: 45,
                }),
                high_qos: "opted out (speed and timer)".to_string(),
                ..MachinePower::default()
            },
            ..MachineFacts::default()
        });
        let directory =
            std::env::temp_dir().join(format!("videorc-machine-bundle-{}", uuid::Uuid::new_v4()));
        input.output_directory = Some(directory.clone());
        let exported = export_support_bundle(input).unwrap();
        assert!(exported.included_sections.contains(&"machine".to_string()));
        let written: Value =
            serde_json::from_slice(&std::fs::read(&exported.path).unwrap()).unwrap();
        let machine = &written["machine"];
        assert_eq!(machine["gpus"][0]["driverVersion"], json!("31.0.101.4502"));
        assert_eq!(machine["power"]["source"], json!("battery"));
        assert_eq!(machine["power"]["batteryPercent"], json!(64));
        assert_eq!(
            machine["power"]["powerMode"],
            json!("best-power-efficiency")
        );
        assert_eq!(machine["power"]["cpuClock"]["limitPercent"], json!(45));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn the_live_chat_section_carries_the_provider_rows_plan_215_a6() {
        use crate::live_chat::{
            CommentsReadState, CommentsWriteState, LiveChatProviderConnectionState,
        };
        use crate::streaming::StreamPlatform;

        let parked = LiveChatProviderState {
            id: "x-target".to_string(),
            platform: StreamPlatform::X,
            target_id: Some("x-target".to_string()),
            account_id: Some("742673143".to_string()),
            account_label: Some("Ram".to_string()),
            read: CommentsReadState::NeedsVideorcSignIn,
            write: CommentsWriteState::Ready,
            moderate: None,
            state: LiveChatProviderConnectionState::Waiting,
            message: crate::live_chat::X_CHAT_NEEDS_VIDEORC_SIGN_IN.to_string(),
            last_connected_at: None,
            last_message_at: None,
            last_error: None,
            retry_at: None,
        };
        let snapshot = LiveChatSnapshot {
            session_id: Some("session-1".to_string()),
            providers: vec![parked],
            messages: Vec::new(),
            unread_count: 0,
            updated_at: "2026-11-03T12:00:00Z".to_string(),
        };
        let mut input = minimal_input(None);
        input.live_chat = Some(SupportBundleLiveChat::from_snapshot(&snapshot));

        let bundle = build_support_bundle(input).unwrap();

        assert_eq!(bundle.live_chat["sessionId"], json!("session-1"));
        assert_eq!(bundle.live_chat["providers"].as_array().unwrap().len(), 1);
        let row = &bundle.live_chat["providers"][0];
        assert_eq!(row["platform"], json!("x"));
        assert_eq!(row["read"], json!("needs-videorc-sign-in"));
        assert_eq!(row["state"], json!("waiting"));
        assert_eq!(
            row["message"],
            json!(crate::live_chat::X_CHAT_NEEDS_VIDEORC_SIGN_IN)
        );
        assert!(bundle.live_chat.get("messages").is_none());
        // Between sessions: no session, the capability rows.
        let between =
            serde_json::to_value(build_support_bundle(minimal_input(None)).unwrap().live_chat)
                .unwrap();
        assert!(between.get("sessionId").is_none());
        assert_eq!(between["providers"], json!([]));
        assert!(included_sections().contains(&"liveChat".to_string()));
    }

    #[test]
    fn support_bundle_says_how_long_each_part_took_and_marks_the_missing_ones() {
        let mut input = minimal_input(None);
        input.diagnostics = None;
        input.account = None;
        input.export_sections = vec![
            ExportSection {
                name: "diagnostics",
                duration_ms: 2001,
                outcome: ExportSectionOutcome::TimedOut,
            },
            ExportSection {
                name: "account",
                duration_ms: 3,
                outcome: ExportSectionOutcome::NotRead,
            },
            ExportSection {
                name: "recording",
                duration_ms: 0,
                outcome: ExportSectionOutcome::Done,
            },
        ];
        assert_eq!(
            export_sections_summary(&input.export_sections),
            "diagnostics 2001 ms (timed out), account 3 ms (not read), recording 0 ms"
        );

        let bundle = serde_json::to_value(build_support_bundle(input).unwrap()).unwrap();

        assert_eq!(
            bundle["exportSections"],
            json!([
                { "name": "diagnostics", "durationMs": 2001, "outcome": "timed-out" },
                { "name": "account", "durationMs": 3, "outcome": "not-read" },
                { "name": "recording", "durationMs": 0, "outcome": "done" },
            ])
        );
        assert_eq!(bundle["diagnostics"], json!({ "notRead": true }));
        assert_eq!(bundle["account"], json!({ "notRead": true }));
        assert_eq!(bundle["recording"]["state"], json!("idle"));
        assert!(included_sections().contains(&"exportSections".to_string()));
    }

    /// Far longer than any answer below takes, so only a hang reaches it.
    const LONG: Duration = Duration::from_secs(60);
    const SHORT: Duration = Duration::from_millis(20);

    #[tokio::test]
    async fn a_support_bundle_section_that_blocks_its_thread_holds_nothing_else() {
        let sections = ExportSections::default();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (ended, end) = tokio::sync::oneshot::channel::<()>();
        let (stuck, other) = tokio::join!(
            sections.read("devices", SHORT, async move {
                let _ = held.recv();
                let _ = ended.send(());
                Some(1)
            }),
            sections.read("recording", LONG, async { Some(2) }),
        );
        assert_eq!((stuck, other), (None, Some(2)));
        let sections = sections.finish();
        let outcome = |name| {
            let section = sections.iter().find(|section| section.name == name);
            section.unwrap().outcome
        };
        assert_eq!(outcome("devices"), ExportSectionOutcome::TimedOut);
        assert_eq!(outcome("recording"), ExportSectionOutcome::Done);
        drop(release);
        tokio::time::timeout(LONG, end).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_support_bundle_section_that_waits_is_dropped_at_its_limit() {
        let sections = ExportSections::default();
        let (kept, dropped) = tokio::sync::oneshot::channel::<()>();
        let answer = sections.read("health.ffmpeg", SHORT, async move {
            let _kept = kept;
            std::future::pending::<Option<()>>().await
        });
        assert_eq!(answer.await, None);
        let gone = tokio::time::timeout(LONG, dropped).await.unwrap();
        assert!(gone.is_err(), "dropped, never sent");
        assert_eq!(sections.finish()[0].outcome, ExportSectionOutcome::TimedOut);
    }

    #[tokio::test]
    async fn a_support_bundle_section_that_panics_is_not_read_and_not_timed_out() {
        let sections = ExportSections::default();
        let answer = sections.read("machine", LONG, async {
            if true {
                panic!("the read broke");
            }
            Some(())
        });
        assert_eq!(answer.await, None);
        assert_eq!(sections.finish()[0].outcome, ExportSectionOutcome::NotRead);
    }

    #[test]
    fn a_support_bundle_names_no_unread_part_as_included() {
        let directory = crate::test_temp_dir::TestTempDir::new("bundle-included");
        let mut input = minimal_input(None);
        input.output_directory = Some(directory.to_path_buf());
        let part = |name, outcome| ExportSection {
            name,
            duration_ms: 1,
            outcome,
        };
        input.export_sections = vec![
            part("sessions", ExportSectionOutcome::TimedOut),
            part("lastAudioMeter", ExportSectionOutcome::NotRead),
            part("displays.captured", ExportSectionOutcome::TimedOut),
            part("devices", ExportSectionOutcome::Done),
        ];
        let included = export_support_bundle(input).unwrap().included_sections;
        let has = |name: &str| included.iter().any(|section| section == name);
        assert!(!has("sessions") && !has("lastAudioMeter"));
        assert!(has("devices") && has("displays") && has("exportSections"));
    }

    #[test]
    fn a_support_bundle_file_is_whole_or_not_there() {
        let directory = crate::test_temp_dir::TestTempDir::new("bundle-whole");
        let files = || std::fs::read_dir(&*directory).unwrap().count();
        let path = directory.join("videorc-support-bundle-1.json");
        write_whole(&path, b"{}").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"{}");
        assert_eq!(files(), 1);
        // The last step fails: no bundle, and nothing staged stays behind.
        let taken = directory.join("videorc-support-bundle-2.json");
        std::fs::create_dir(&taken).unwrap();
        assert!(write_whole(&taken, b"{}").is_err());
        assert_eq!(files(), 2);
    }

    #[tokio::test]
    async fn a_support_bundle_write_that_hangs_is_an_error_at_its_limit() {
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (ended, end) = tokio::sync::oneshot::channel::<()>();
        let error = write_within(SHORT, move || {
            let _ = held.recv();
            let _ = ended.send(());
            Ok(())
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains("was not written within"));
        drop(release);
        tokio::time::timeout(LONG, end).await.unwrap().unwrap();
        assert_eq!(write_within(LONG, || Ok(3)).await.unwrap(), 3);
    }

    fn invented_key(prefix: &str, tag: &str) -> String {
        format!("{prefix}invented_fixture_{tag}")
    }

    /// Plan 285 S1: keys from every company in the plan are redacted even when
    /// embedded inside JSON quotes, parentheses, URLs, or headers.
    #[test]
    fn support_bundle_redacts_plan_285_provider_key_shapes_in_quotes_and_urls() {
        let keys = [
            invented_key("vck_", "vercel_a"),
            invented_key("vcst_", "vercel_b"),
            invented_key("nt_live_", "neon_a"),
            invented_key("napi_", "neon_b"),
            invented_key("xai-", "xai_a"),
            invented_key("AIza", "gemini_a"),
            invented_key("gsk_", "groq_a"),
            invented_key("sk-ant-", "anthropic_a"),
            invented_key("sk-or-v1-", "openrouter_a"),
            invented_key("sk-proj-", "openai_a"),
            invented_key("sk_", "elevenlabs_a"),
        ];
        let header_only = invented_key("", "deepgram_header_only_01");
        let query_only = invented_key("", "gemini_query_only_01");

        let mut input = minimal_input(None);
        input.logs = vec![
            BackendLogEvent {
                level: "warn".to_string(),
                message: format!(
                    r#"upstream body {{"key":"{}","alt":"{}"}}"#,
                    keys[0], keys[4]
                ),
                timestamp: "2026-12-28T10:00:00Z".to_string(),
            },
            BackendLogEvent {
                level: "warn".to_string(),
                message: format!(
                    "subprotocol ai-gateway-auth.{} neon={} napi={} groq={} ant={} or={} oai={} el={}",
                    keys[1], keys[2], keys[3], keys[6], keys[7], keys[8], keys[9], keys[10]
                ),
                timestamp: "2026-12-28T10:00:01Z".to_string(),
            },
            BackendLogEvent {
                level: "warn".to_string(),
                message: format!(
                    "GET https://example.test/v1beta/models?key={}&alt=json and https://example.test/v1?api_key={}",
                    keys[5], query_only
                ),
                timestamp: "2026-12-28T10:00:02Z".to_string(),
            },
            BackendLogEvent {
                level: "warn".to_string(),
                message: format!("Authorization: Token {header_only}"),
                timestamp: "2026-12-28T10:00:03Z".to_string(),
            },
        ];

        let directory =
            std::env::temp_dir().join(format!("videorc-s1-shapes-test-{}", uuid::Uuid::new_v4()));
        input.output_directory = Some(directory.clone());
        let result = export_support_bundle(input).unwrap();
        let text = std::fs::read_to_string(&result.path).unwrap();
        let _ = std::fs::remove_dir_all(directory);

        for key in &keys {
            assert!(!text.contains(key), "key leaked into bundle: {key}");
        }
        assert!(
            !text.contains(&header_only),
            "Authorization header token leaked"
        );
        assert!(!text.contains(&query_only), "URL query secret leaked");
    }

    /// Plan 285 S1: session titles and device fields are included in the
    /// redaction pass, never skipped.
    #[test]
    fn support_bundle_redacts_keys_in_session_titles_and_devices() {
        let title_key = invented_key("xai-", "title_01");
        let device_key = invented_key("vck_", "device_01");
        let mut input = minimal_input(None);
        input.devices.devices = vec![crate::protocol::Device {
            app: None,
            window_title: Some(format!("Browser — {device_key}")),
            display_uuid: None,
            alternate_id: None,
            id: "window:test:1".to_string(),
            name: format!("Browser ({device_key})"),
            kind: crate::protocol::DeviceKind::Window,
            status: crate::protocol::DeviceStatus::Available,
            detail: Some(format!(r#"{{"token":"{device_key}"}}"#)),
            width: None,
            height: None,
            builtin: None,
            only_known_display: None,
        }];
        input.sessions = vec![SessionSummary {
            file_size_bytes: None,
            scene_label: None,
            id: "session-s1".to_string(),
            title: format!("Stream {title_key}"),
            started_at: "2026-12-28T10:00:00Z".to_string(),
            ended_at: None,
            status: "complete".to_string(),
            mode: "recording".to_string(),
            output_path: None,
            mp4_path: None,
            stream_preset: None,
            container: None,
            duration_ms: None,
            quality_status: None,
            final_diagnostics: None,
            layout: crate::protocol::default_layout_settings(),
            sources: crate::protocol::SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: None,
                microphone_id: None,
                test_pattern: true,
            },
            health_events: vec![],
            session_logs: vec![],
            ai_artifacts: vec![],
            comment_count: 0,
            derived_from_session_id: None,
            source_title: None,
            processing_kind: None,
            clean_cut_of_session_id: None,
            clean_cut_mode: None,
            finalization_state: None,
            finalization_error: None,
        }];

        let bundle = build_support_bundle(input).unwrap();
        let text = serde_json::to_string(&bundle).unwrap();
        assert!(!text.contains(&title_key), "session title leaked key");
        assert!(!text.contains(&device_key), "device field leaked key");
    }

    /// Plan 285 S1: shapeless keys (no recognizable prefix) are scrubbed by
    /// exact value, plain, JSON-escaped, and URL-encoded, across every section
    /// and the finished JSON file; values shorter than 8 bytes and ordinary
    /// text remain intact.
    #[test]
    fn support_bundle_redacts_shapeless_known_secrets_plain_url_and_json_escaped() {
        let shapeless = invented_key("", "no+prefix/value=01");
        let with_quote = format!(r#"quoted"part\{}"#, invented_key("", "esc01"));
        let url_upper = percent_encode_secret(&shapeless, true);
        let url_lower = percent_encode_secret(&shapeless, false);
        assert_ne!(shapeless, url_upper);
        assert_ne!(url_upper, url_lower);

        let mut input = minimal_input(None);
        input.known_secrets = vec!["short7!".to_string(), shapeless.clone(), with_quote.clone()];
        input.logs = vec![
            BackendLogEvent {
                level: "warn".to_string(),
                message: format!(
                    r#"plain="{shapeless}" upper={url_upper} lower={url_lower} quoted={with_quote}"#
                ),
                timestamp: "2026-12-28T10:00:00Z".to_string(),
            },
            BackendLogEvent {
                level: "info".to_string(),
                message: "ordinary short7! token status sk_id ok".to_string(),
                timestamp: "2026-12-28T10:00:01Z".to_string(),
            },
        ];
        input.last_audio_meter = Some(AudioMeterSampleSnapshot {
            microphone_id: Some(format!("mic:{shapeless}")),
            result: crate::protocol::AudioMeterResult {
                status: crate::protocol::AudioMeterStatus::NoFrames,
                level: None,
                peak_db: None,
                mean_db: None,
                message: Some(format!("echoed {url_upper}")),
            },
            sampled_at: "2026-12-28T10:00:02Z".to_string(),
        });

        let directory = std::env::temp_dir().join(format!(
            "videorc-s1-shapeless-test-{}",
            uuid::Uuid::new_v4()
        ));
        input.output_directory = Some(directory.clone());
        let result = export_support_bundle(input).unwrap();
        let text = std::fs::read_to_string(&result.path).unwrap();
        let _ = std::fs::remove_dir_all(directory);

        assert!(!text.contains(&shapeless), "raw shapeless key leaked");
        assert!(!text.contains(&url_upper), "URL-encoded (upper) key leaked");
        assert!(!text.contains(&url_lower), "URL-encoded (lower) key leaked");
        assert!(
            !text.contains("invented_fixture_esc01"),
            "JSON-escaped key leaked"
        );
        assert!(
            text.contains("ordinary short7! token status sk_id ok"),
            "short (<8) values and ordinary text must stay intact"
        );
        assert!(result.redaction_summary.secret_values >= 6);

        // Final-pass defense in depth: even a secret placed inside a JSON key
        // name or escaped inside raw JSON is scrubbed from the finished file.
        let json_escaped_quote = serde_json::to_string(&with_quote).unwrap();
        let json_escaped_inner = &json_escaped_quote[1..json_escaped_quote.len() - 1];
        let synthetic_json = format!(
            r#"{{"{shapeless}":"ok","nested":"{url_upper}","esc":"{json_escaped_inner}"}}"#
        );
        let (scrubbed, summary) =
            scrub_finished_bundle_json(&synthetic_json, &[shapeless.clone(), with_quote.clone()]);
        assert!(!scrubbed.contains(&shapeless));
        assert!(!scrubbed.contains(&url_upper));
        assert!(!scrubbed.contains("invented_fixture_esc01"));
        assert_eq!(summary.secret_values, 3);
    }

    #[test]
    fn only_a_persons_own_gateway_is_hidden_by_its_shape() {
        for (text, wanted) in [
            (
                "a br-x-1-api.ai.c-2.us-east-1.aws.neon.tech/v1, ü",
                Some("a <redacted:secret>/v1, ü"),
            ),
            ("https://console.neon.tech and neon.com/docs", None),
            ("ep-cool-1.c-2.us-east-1.aws.neon.tech", None),
            ("my-api.ai.example.com", None),
            ("…ライブ…", None),
            ("", None),
        ] {
            let mut summary = SupportBundleRedactionSummary::default();
            let redacted = redact_gateway_hosts_in_text(text, &mut summary);
            assert_eq!(redacted.as_deref(), wanted, "{text}");
            assert_eq!(summary.secret_values, u32::from(wanted.is_some()));
        }
    }

    /// Plan 285: a person's own AI key and gateway address, as the key ring
    /// hands them over, are in no spelling in the finished file. Invented keys.
    #[test]
    fn a_saved_ai_key_is_never_in_the_finished_file() {
        const DEEPGRAM: &str = "Quiet7River9Lamp3Zebra5";
        const NEON: &str = "nt_live_invented0123456789";
        const HOST: &str = "br-test-moon-123-api.ai.c-2.us-east-1.aws.neon.tech";
        const REMOVED: &str = "RemovedKey987654321";
        let ring = crate::ai_keys::AiKeyRing::sidekick_on_neon_for_tests(false, None);
        for (provider, key, address) in [
            ("deepgram", DEEPGRAM, None),
            ("neon-gateway", NEON, Some(format!("https://{HOST}"))),
        ] {
            ring.set(serde_json::json!({
                "provider": provider, "key": key, "address": address, "kept": "session"
            }))
            .unwrap();
        }
        let finished = |known_secrets: Vec<String>| {
            let mut input = minimal_input(None);
            input.known_secrets = known_secrets;
            input.logs = [
                format!("a slip: {DEEPGRAM}, {NEON} at {HOST}"),
                format!("asked https://{HOST}/v1/models?key={DEEPGRAM}"),
                format!(r#"body {{"key":"{NEON}","note":"{DEEPGRAM}"}}"#),
                // Removed or never saved: the ring can't name this one.
                format!("then https://{HOST}/v1/models?key={REMOVED}&page=2"),
                format!(
                    "and HTTPS://{}/v1/models?token={REMOVED}.",
                    HOST.to_uppercase()
                ),
                "typed Br-Test-Moon-123-Api.ai.c-2.us-east-1.aws.neon.tech.".to_string(),
                "an ordinary line stays".to_string(),
            ]
            .into_iter()
            .map(|message| BackendLogEvent {
                level: "warn".to_string(),
                message,
                timestamp: "2026-12-29T10:00:00Z".to_string(),
            })
            .collect();
            input.renderer_diagnostics = Some(serde_json::json!({
                "typed": DEEPGRAM, "address": HOST, (DEEPGRAM): "as a name"
            }));
            let directory = std::env::temp_dir()
                .join(format!("videorc-285-ai-keys-test-{}", uuid::Uuid::new_v4()));
            input.output_directory = Some(directory.clone());
            let result = export_support_bundle(input).unwrap();
            let text = std::fs::read_to_string(&result.path).unwrap();
            let _ = std::fs::remove_dir_all(directory);
            text
        };
        assert!(
            finished(Vec::new()).contains(DEEPGRAM),
            "no rule by shape knows this key, so the ring has to name it"
        );
        let text = finished(ring.known_secrets());
        for never in [DEEPGRAM, NEON, HOST, REMOVED] {
            let spelled = [never.to_string(), never.to_uppercase()];
            for never in spelled {
                assert!(!text.contains(&never), "{never} is in the support file");
            }
        }
        let lower = text.to_ascii_lowercase();
        assert!(!lower.contains("aws.neon.tech") && !lower.contains("test-moon"));
        assert!(text.contains("an ordinary line stays") && text.contains("&page=2"));
        // The address is hidden without any key saved, and nothing beside it.
        let alone = finished(Vec::new()).to_ascii_lowercase();
        assert!(!alone.contains("test-moon"));
    }

    #[test]
    fn support_bundle_handles_multibyte_utf8_characters_before_urls() {
        let cases = [
            "“https://example.test/a”",
            "ライブhttps://example.test/a",
            "Titel—https://example.test",
            "…http://x.test",
        ];
        let mut input = minimal_input(None);
        input.logs = cases
            .iter()
            .enumerate()
            .map(|(idx, line)| BackendLogEvent {
                level: "info".to_string(),
                message: (*line).to_string(),
                timestamp: format!("2026-12-28T10:00:0{idx}Z"),
            })
            .collect();
        let directory =
            std::env::temp_dir().join(format!("videorc-s1-utf8-url-test-{}", uuid::Uuid::new_v4()));
        input.output_directory = Some(directory.clone());
        let result = export_support_bundle(input).unwrap();
        let text = std::fs::read_to_string(&result.path).unwrap();
        let _ = std::fs::remove_dir_all(directory);

        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(parsed.is_object());
        for line in cases {
            assert!(
                text.contains(line),
                "expected ordinary line to stay: {line}"
            );
        }
    }

    #[test]
    fn support_bundle_cleans_quoted_fields_and_stream_addresses() {
        let lines = [
            r#"Text("{\"targetId\":\"twitch\",\"streamKey\":\"canary-1\"}")"#,
            r#"{"code":"session-start-failed","verifier":"canary-2"}"#,
            "srt://h.test:9000?streamid=canary-3&passphrase=canary-4",
            "Error opening rtmp://d.test/live/canary-7?sign=a/••••: refused",
            "Error opening rtmp://e.test/live/canary-8/••••: refused",
            "pushing live_123456789_canary5 and ab1d-efgh-ijkl-mnop-qrst",
            "https://h.test/back?code=canary-6&lang=en",
        ];
        let mut input = minimal_input(None);
        // The app's own lines and the last lines of a crash come this way.
        input.renderer_diagnostics = Some(serde_json::json!({
            "logs": lines.map(|line| serde_json::json!({ "message": line })),
            "runtimeInfo": { "backendCrashes": [{ "stderrTail": lines }] },
        }));
        let directory =
            std::env::temp_dir().join(format!("videorc-fields-test-{}", uuid::Uuid::new_v4()));
        input.output_directory = Some(directory.clone());
        let result = export_support_bundle(input).unwrap();
        let text = std::fs::read_to_string(&result.path).unwrap();
        let _ = std::fs::remove_dir_all(directory);
        for gone in ["canary", "ab1d-efgh"] {
            assert!(!text.contains(gone), "{gone}");
        }
        for kept in [
            "targetId",
            "session-start-failed",
            "srt://h.test:9000?",
            "lang=en",
        ] {
            assert!(text.contains(kept), "{kept}");
        }
    }

    #[test]
    fn support_bundle_keeps_all_previous_redactions_for_quoted_kv_urls_and_dotted_keys() {
        let known_query = invented_key("", "knownquery01");
        let lines = [
            r#"stream_key="live_FAKE_123""#,
            "api_key='FAKEshapeless1'",
            r#"stream_key=\"live_FAKE_esc\""#,
            "rtsp://cam:FAKEpass1@10.0.0.2/live",
            "srt://user:FAKEpass2@10.0.0.2:9000",
            "https://u:FAKE;pass3@h.test/",
            "rtmp://h.test/app/FAKE,key",
            "sk-FAKE.tail.part",
            "Authorization: Basic RkFLRUJBU0lD",
            "locale sk-SK, sk-SK.utf8, task-12345, Bearer of news",
            "GET https://example.test/watch?v=abc&t=10 200",
            "relay stream_key=",
            r#"relay stream_key=""#,
            "api_key='",
            r#"x api_key="FAKEunclosed1"#,
            "api_key='FAKEunclosed2",
            r#"stream_key="""#,
            r#"err: {"m":"api_key="}"#,
            "api_key='' next",
            r"C:\api_key=\",
        ];
        let mut input = minimal_input(None);
        input.known_secrets = vec![known_query.clone()];
        input.logs = lines
            .iter()
            .enumerate()
            .map(|(idx, line)| BackendLogEvent {
                level: "warn".to_string(),
                message: (*line).to_string(),
                timestamp: format!("2026-12-28T10:01:{idx:02}Z"),
            })
            .collect();
        input.logs.push(BackendLogEvent {
            level: "warn".to_string(),
            message: format!("https://h.test/?key={known_query}&token=OTHERfake99"),
            timestamp: "2026-12-28T10:01:59Z".to_string(),
        });

        let directory =
            std::env::temp_dir().join(format!("videorc-s1-compat-test-{}", uuid::Uuid::new_v4()));
        input.output_directory = Some(directory.clone());
        let result = export_support_bundle(input).unwrap();
        let text = std::fs::read_to_string(&result.path).unwrap();
        let _ = std::fs::remove_dir_all(directory);

        // Exported file must remain valid JSON after the final pass.
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(parsed.is_object());

        for forbidden in [
            "live_FAKE_123",
            "FAKEshapeless1",
            "live_FAKE_esc",
            "FAKEpass1",
            "FAKEpass2",
            "FAKE;pass3",
            "FAKE,key",
            "sk-FAKE",
            ".tail.part",
            "RkFLRUJBU0lD",
            known_query.as_str(),
            "OTHERfake99",
            "FAKEunclosed1",
            "FAKEunclosed2",
        ] {
            assert!(!text.contains(forbidden), "bundle leaked {forbidden:?}");
        }

        // Trailing key= / quote cases must survive as valid JSON strings.
        let messages: Vec<&str> = parsed["logs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|entry| entry["message"].as_str())
            .collect();
        assert!(messages.contains(&"relay stream_key="));
        assert!(messages.contains(&r#"relay stream_key=""#));
        assert!(messages.contains(&"api_key='"));

        // Ordinary text stays intact.
        assert!(text.contains("locale sk-SK, sk-SK.utf8, task-12345, Bearer of news"));
        assert!(text.contains("GET https://example.test/watch?v=abc&t=10 200"));
        // Redacted URLs keep host / scheme structure.
        assert!(text.contains("rtsp://<redacted:credentials>@10.0.0.2/live"));
        assert!(text.contains("srt://<redacted:credentials>@10.0.0.2:9000"));
        assert!(text.contains("https://<redacted:credentials>@h.test/"));
        assert!(text.contains("rtmp://<redacted:rtmp-url>"));
    }
}
