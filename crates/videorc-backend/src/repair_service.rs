//! AppState-coupled orchestration for the recording-repair commands (slice 10).
//!
//! The pure analysis/repair primitives live in [`crate::repair`]; this module wires them
//! to the WebSocket command surface: it runs the blocking FFmpeg work off the async
//! runtime, emits per-file `repair.status` events the renderer subscribes to, and shapes
//! the request/response payloads. Per-recording assess / repair / restore are here; the
//! folder batch flow reuses the same primitives.

use std::path::Path;

use serde::Serialize;

use crate::ffmpeg::{ffprobe_path_for, resolve_ffmpeg_path};
use crate::ffmpeg_work::MaintenanceDeferral;
use crate::protocol::{RepairFileParams, RepairRestoreParams};
use crate::repair::{
    GateStatus, MAINTENANCE_CANCELLED, QualityExpectations, QualityIssue, QualityThresholds,
    QualityVerdict, StillSourceEvidence, analyze_recording_cancellable, backup_path_for,
    gate_recording_cancellable, issue_reasons, probe_repair_encoder, restore_from_backup,
    select_repair_plan,
};
use crate::state::AppState;

/// A read-only quality assessment of one recording (no files are modified).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileAssessment {
    pub path: String,
    pub verdict: QualityVerdict,
    pub issues: Vec<QualityIssue>,
    /// Plain-English reasons mirroring `issues`, for the UI summary.
    pub reasons: Vec<String>,
    /// Whether an FFmpeg-only repair could be attempted.
    pub repairable: bool,
    /// Whether a hidden backup already exists (so the UI can offer "restore original").
    pub has_backup: bool,
}

/// Builds the analyzer expectations from request params, defaulting to expecting audio
/// (so a lost mic is flagged) unless the caller says otherwise.
fn expectations_from(params: &RepairFileParams) -> QualityExpectations {
    QualityExpectations {
        intended_fps: params.intended_fps,
        expect_audio: params.expect_audio.unwrap_or(true),
        // Manual/batch repair runs have no live session counters; the
        // evidence the session stored is added by `with_session_evidence`.
        pipeline_reported_freezes: false,
        pipeline_reported_audio_loss: false,
        still_source: None,
    }
}

/// Win11 grind B7: the manual Check quality and Repair read the freeze
/// evidence the recording session stored with its quality job, so they give
/// the post-recording gate's answer. A file no session recorded keeps the
/// plain exact-repeat rule.
fn with_session_evidence(
    mut expectations: QualityExpectations,
    stored: Option<(bool, Option<StillSourceEvidence>)>,
) -> QualityExpectations {
    if let Some((pipeline_reported_freezes, still_source)) = stored {
        expectations.pipeline_reported_freezes = pipeline_reported_freezes;
        expectations.still_source = still_source;
    }
    expectations
}

fn session_expectations(state: &AppState, params: &RepairFileParams) -> QualityExpectations {
    let stored = match state
        .database
        .session_freeze_evidence_for_path(&params.path)
    {
        Ok(stored) => stored,
        Err(error) => {
            state.emit_log(
                "warn",
                format!("Could not read the recording's stored freeze evidence: {error:#}"),
            );
            None
        }
    };
    with_session_evidence(expectations_from(params), stored)
}

fn emit_status(state: &AppState, path: &str, status: &str) {
    state.emit_event(
        "repair.status",
        serde_json::json!({ "path": path, "status": status }),
    );
}

fn emit_deferred_status(state: &AppState, path: &str, deferral: MaintenanceDeferral) {
    state.emit_event(
        "repair.status",
        serde_json::json!({
            "path": path,
            "status": "deferred",
            "reason": deferral.message(),
        }),
    );
}

/// The renderer status label for a finished gate verdict.
fn gate_status_label(status: &GateStatus) -> &'static str {
    match status {
        GateStatus::Ready { .. } => "ready",
        GateStatus::Repaired { .. } => "repaired",
        GateStatus::NotHundredPercent { .. } => "not-100",
        GateStatus::Failed { .. } => "failed",
    }
}

fn gate_status_path(status: &GateStatus) -> &str {
    match status {
        GateStatus::Ready { path, .. }
        | GateStatus::Repaired { path, .. }
        | GateStatus::NotHundredPercent { path, .. }
        | GateStatus::Failed { path, .. } => path,
    }
}

/// Assesses a single recording without modifying it: returns the verdict, issues, plain
/// reasons, whether a repair is possible, and whether a backup already exists.
pub async fn assess_file(
    state: AppState,
    params: RepairFileParams,
) -> Result<FileAssessment, String> {
    let path = params.path.clone();
    let ffmpeg_path = resolve_ffmpeg_path(params.ffmpeg_path.clone());
    let expectations = session_expectations(&state, &params);
    let _maintenance = match state.ffmpeg_work.try_begin_maintenance() {
        Ok(permit) => permit,
        Err(deferral) => {
            emit_deferred_status(&state, &path, deferral);
            return Err(deferral.message().to_string());
        }
    };
    let cancel_token = _maintenance.cancel_token();

    let probe_path = path.clone();
    let cancel_on_drop = cancel_token.cancel_on_drop();
    let worker = cancel_token.worker();
    let assessment = tokio::task::spawn_blocking(move || {
        let _worker = worker;
        let ffprobe_path = ffprobe_path_for(&ffmpeg_path);
        let is_cancelled = || cancel_token.is_cancelled();
        let (probe, report) = analyze_recording_cancellable(
            &ffmpeg_path,
            &ffprobe_path,
            &probe_path,
            &QualityThresholds::default(),
            &expectations,
            &is_cancelled,
        )?;
        let encoder = probe_repair_encoder(&ffmpeg_path);
        let repairable = select_repair_plan(&report, &probe, &expectations, encoder).is_some();
        Ok::<_, String>((report, repairable))
    })
    .await;
    cancel_on_drop.disarm();
    let assessment = assessment.map_err(|error| format!("assess task failed: {error}"))?;
    let (report, repairable) = match assessment {
        Ok(result) => result,
        Err(error) if error.contains(MAINTENANCE_CANCELLED) => {
            emit_deferred_status(&state, &path, MaintenanceDeferral::CaptureActive);
            return Err(MaintenanceDeferral::CaptureActive.message().to_string());
        }
        Err(error) => return Err(error),
    };

    let has_backup = backup_path_for(Path::new(&path))
        .map(|backup| backup.exists())
        .unwrap_or(false);

    Ok(FileAssessment {
        path,
        reasons: issue_reasons(&report.issues),
        verdict: report.verdict,
        issues: report.issues,
        repairable,
        has_backup,
    })
}

/// Repairs a single recording in place (backup-then-validate). Emits `repair.status`
/// events (`checking` → `repairing` → final) so the UI can show live progress, and
/// returns the full gate verdict.
pub async fn repair_file(state: AppState, params: RepairFileParams) -> Result<GateStatus, String> {
    let path = params.path.clone();
    let ffmpeg_path = resolve_ffmpeg_path(params.ffmpeg_path.clone());
    let expectations = session_expectations(&state, &params);
    let _maintenance = match state.ffmpeg_work.try_begin_maintenance() {
        Ok(permit) => permit,
        Err(deferral) => {
            emit_deferred_status(&state, &path, deferral);
            return Err(deferral.message().to_string());
        }
    };
    let cancel_token = _maintenance.cancel_token();

    emit_status(&state, &path, "checking");
    emit_status(&state, &path, "repairing");

    let gate_path = path.clone();
    // Plan 200 C6: a dropped request kills the repair's FFmpeg, and quit
    // waits for the thread to exit.
    let cancel_on_drop = cancel_token.cancel_on_drop();
    let worker = cancel_token.worker();
    let status = tokio::task::spawn_blocking(move || {
        let _worker = worker;
        let ffprobe_path = ffprobe_path_for(&ffmpeg_path);
        let is_cancelled = || cancel_token.is_cancelled();
        gate_recording_cancellable(
            &ffmpeg_path,
            &ffprobe_path,
            &gate_path,
            &QualityThresholds::default(),
            &expectations,
            &is_cancelled,
        )
    })
    .await;
    cancel_on_drop.disarm();
    let status = status.map_err(|error| format!("repair task failed: {error}"))?;

    if matches!(&status, GateStatus::Failed { reason, .. } if reason.contains(MAINTENANCE_CANCELLED))
    {
        emit_deferred_status(&state, &path, MaintenanceDeferral::CaptureActive);
        return Err(MaintenanceDeferral::CaptureActive.message().to_string());
    }

    emit_status(
        &state,
        gate_status_path(&status),
        gate_status_label(&status),
    );
    Ok(status)
}

/// Restores a recording from its hidden backup, returning whether a backup was found.
/// Restoration is a recording-file mutation just like repair, so it owns the
/// maintenance permit that Library deletion cancels and drains before moving
/// the exact recording into its durable quarantine.
pub async fn restore_file(state: AppState, params: RepairRestoreParams) -> Result<bool, String> {
    let path = params.path.clone();
    let _maintenance = match state.ffmpeg_work.try_begin_maintenance() {
        Ok(permit) => permit,
        Err(deferral) => {
            emit_deferred_status(&state, &path, deferral);
            return Err(deferral.message().to_string());
        }
    };
    let cancel_token = _maintenance.cancel_token();
    tokio::task::spawn_blocking(move || {
        if cancel_token.is_cancelled() {
            return Err(MAINTENANCE_CANCELLED.to_string());
        }
        restore_from_backup(Path::new(&path)).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("restore task failed: {error}"))?
}

/// Plan 200 C6: how far back the startup sweep looks for recording folders.
const REPAIR_TEMP_SWEEP_DAYS: i64 = 90;

/// Startup sweep, before the repair service resumes: deletes leftover
/// `.<stem>.videorc-repair.<ext>` temps in the default recordings folder and
/// in every folder sessions of the last 90 days recorded into. It holds the
/// maintenance permit, so no repair can write a temp while it runs.
pub async fn sweep_leftover_repair_temps(state: &AppState) {
    let since = (chrono::Utc::now() - chrono::Duration::days(REPAIR_TEMP_SWEEP_DAYS)).to_rfc3339();
    let mut directories = vec![crate::recording::default_recordings_dir()];
    match state.database.session_media_directories_since(&since) {
        Ok(found) => directories.extend(found),
        Err(error) => state.emit_log(
            "warn",
            format!("Could not list recording folders for the repair-temp sweep: {error:#}"),
        ),
    }
    let _maintenance = state.ffmpeg_work.begin_maintenance_when_idle().await;
    let sweep =
        match tokio::task::spawn_blocking(move || crate::repair::sweep_repair_temps(&directories))
            .await
        {
            Ok(sweep) => sweep,
            Err(error) => {
                state.emit_log("warn", format!("Repair-temp sweep failed: {error}"));
                return;
            }
        };
    if sweep.removed > 0 {
        state.emit_log(
            "info",
            format!(
                "Removed {} leftover repair temp file(s) ({} bytes).",
                sweep.removed, sweep.bytes
            ),
        );
    }
    for error in sweep.errors {
        state.emit_log("warn", format!("Could not remove a repair temp: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expectations_default_to_expecting_audio() {
        let params = RepairFileParams {
            path: "/m/a.mp4".to_string(),
            ffmpeg_path: None,
            expect_audio: None,
            intended_fps: Some(30.0),
        };
        let expectations = expectations_from(&params);
        assert!(expectations.expect_audio);
        assert_eq!(expectations.intended_fps, Some(30.0));
    }

    #[test]
    fn b7_stored_session_evidence_reaches_the_manual_check() {
        let params = RepairFileParams {
            path: "/m/a.mp4".to_string(),
            ffmpeg_path: None,
            expect_audio: None,
            intended_fps: Some(30.0),
        };
        let evidence = StillSourceEvidence {
            camera_in_scene: false,
            screen_held_frames: 700,
        };
        let expectations =
            with_session_evidence(expectations_from(&params), Some((false, Some(evidence))));
        assert_eq!(expectations.still_source, Some(evidence));
        assert!(!expectations.pipeline_reported_freezes);
        assert!(crate::repair::still_screen_explains_repeats(
            &expectations,
            700
        ));

        // The session's own freeze report reaches it too, and wins.
        let expectations =
            with_session_evidence(expectations_from(&params), Some((true, Some(evidence))));
        assert!(expectations.pipeline_reported_freezes);
        assert!(!crate::repair::still_screen_explains_repeats(
            &expectations,
            1
        ));

        // A file no session recorded: no evidence, the plain rule.
        let expectations = with_session_evidence(expectations_from(&params), None);
        assert_eq!(expectations.still_source, None);
        assert!(!crate::repair::still_screen_explains_repeats(
            &expectations,
            1
        ));
    }

    #[test]
    fn expectations_honor_explicit_no_audio() {
        let params = RepairFileParams {
            path: "/m/a.mp4".to_string(),
            ffmpeg_path: None,
            expect_audio: Some(false),
            intended_fps: None,
        };
        assert!(!expectations_from(&params).expect_audio);
    }

    #[test]
    fn gate_status_labels_match_renderer_statuses() {
        assert_eq!(
            gate_status_label(&GateStatus::Ready {
                path: "/m/a.mp4".to_string(),
                sampled: false,
            }),
            "ready"
        );
        assert_eq!(
            gate_status_label(&GateStatus::Repaired {
                path: "/m/a.mp4".to_string(),
                interpolated: true,
            }),
            "repaired"
        );
        assert_eq!(
            gate_status_label(&GateStatus::NotHundredPercent {
                path: "/m/a.mp4".to_string(),
                reasons: vec!["bad".to_string()],
                needs_attention: false,
                sampled: false,
            }),
            "not-100"
        );
        assert_eq!(
            gate_status_label(&GateStatus::Failed {
                path: "/m/a.mp4".to_string(),
                reason: "boom".to_string(),
            }),
            "failed"
        );
    }
}
