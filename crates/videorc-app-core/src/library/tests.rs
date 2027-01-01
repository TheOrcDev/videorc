//! `library-view.test.ts`, `session-finalization.test.ts` and
//! `separate-source-recordings-view.test.ts`'s cases.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use videorc_protocol::repair::GateStatus;
use videorc_protocol::{
    RecordingFinalizationEvent, RecordingFinalizationState, RecordingState, RecordingStatus,
    SessionListItem, SessionLogEntry,
};

use std::sync::{Arc, Mutex};

use super::markers::{MarkersState, SessionMarker};
use super::page::*;
use super::view::*;
use super::*;
use crate::client::{BackendEvent, RpcError};
use videorc_protocol::BackendConnection;

fn session(overrides: Value) -> SessionListItem {
    let mut base = json!({
        "id": "id",
        "title": "Weekly Dev Update",
        "startedAt": "2026-07-01T10:00:00Z",
        "status": "completed",
        "mode": "record",
        "healthEventCount": 0,
        "sessionLogCount": 0,
        "aiArtifactCount": 0,
        "commentCount": 0
    });
    for (key, value) in overrides.as_object().unwrap() {
        base[key] = value.clone();
    }
    serde_json::from_value(base).unwrap()
}

fn ids(rows: &[&SessionListItem]) -> Vec<String> {
    rows.iter().map(|row| row.id.clone()).collect()
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[test]
fn filters_by_mode_family_and_searches_titles() {
    let sessions = vec![
        session(json!({"id": "a", "mode": "record", "title": "Weekly Dev Update"})),
        session(json!({"id": "b", "mode": "stream", "title": "Community Q&A"})),
        session(json!({"id": "c", "mode": "record+stream", "title": "Behind the Build"})),
        session(json!({"id": "d", "mode": "imported", "title": "Conference Talk"})),
    ];
    assert_eq!(
        ids(&filter_sessions(&sessions, LibraryFilter::Recordings, "")),
        ["a", "c", "d"]
    );
    assert_eq!(
        ids(&filter_sessions(&sessions, LibraryFilter::Streams, "")),
        ["b", "c"]
    );
    assert_eq!(filter_sessions(&sessions, LibraryFilter::All, "").len(), 4);
    assert_eq!(
        ids(&filter_sessions(&sessions, LibraryFilter::All, "community")),
        ["b"]
    );
    assert_eq!(
        ids(&filter_sessions(
            &sessions,
            LibraryFilter::Recordings,
            "BUILD"
        )),
        ["c"]
    );
    let older = vec![
        session(json!({"id": "old-recording", "mode": "recording"})),
        session(json!({"id": "old-stream", "mode": "streaming"})),
    ];
    assert_eq!(
        ids(&filter_sessions(&older, LibraryFilter::Recordings, "")),
        ["old-recording"]
    );
    assert_eq!(
        ids(&filter_sessions(&older, LibraryFilter::Streams, "")),
        ["old-stream"]
    );
}

#[test]
fn sorts_by_start_both_ways() {
    let rows = [
        session(json!({"id": "old", "startedAt": "2026-06-01T00:00:00Z"})),
        session(json!({"id": "new", "startedAt": "2026-07-01T00:00:00Z"})),
    ];
    let all: Vec<&SessionListItem> = rows.iter().collect();
    assert_eq!(sort_sessions(all.clone(), LibrarySort::Newest)[0].id, "new");
    assert_eq!(sort_sessions(all, LibrarySort::Oldest)[0].id, "old");
}

#[test]
fn names_the_visible_file_and_builds_the_poster_path() {
    assert_eq!(
        session_format_label(&session(json!({"mp4Path": "/x.mp4"}))).as_deref(),
        Some("MP4")
    );
    assert_eq!(
        session_format_label(&session(json!({"container": "mkv"}))).as_deref(),
        Some("MKV")
    );
    assert_eq!(
        session_format_label(&session(json!({"container": "tee"}))).as_deref(),
        Some("MKV + stream")
    );
    assert_eq!(session_format_label(&session(json!({}))), None);
    let path = poster_path("ab/12", "tok", Some(9000));
    assert!(path.starts_with("/sessions/ab%2F12/poster?"), "{path}");
    assert!(path.contains("token=tok"));
    assert!(path.contains("v=9000"));
}

#[test]
fn toggles_one_id_and_select_all_over_the_visible_set() {
    assert_eq!(toggle_selection(&[], "a"), ["a"]);
    assert!(toggle_selection(&strings(&["a"]), "a").is_empty());
    assert_eq!(toggle_all_selection(&[], &strings(&["a", "b"])), ["a", "b"]);
    assert!(toggle_all_selection(&strings(&["a", "b"]), &strings(&["a", "b"])).is_empty());
    assert_eq!(
        toggle_all_selection(&strings(&["a"]), &strings(&["a", "b"])),
        ["a", "b"]
    );
    assert!(toggle_all_selection(&strings(&["a"]), &[]).is_empty());
}

fn status(state: RecordingState, session_id: Option<&str>) -> RecordingStatus {
    serde_json::from_value(json!({
        "state": match state {
            RecordingState::Idle => "idle",
            RecordingState::Starting => "starting",
            RecordingState::Recording => "recording",
            RecordingState::Streaming => "streaming",
            RecordingState::Stopping => "stopping",
            RecordingState::Failed => "failed",
        },
        "sessionId": session_id,
    }))
    .unwrap()
}

#[test]
fn is_live_only_for_the_running_row_of_the_active_capture() {
    let row = session(json!({"id": "live-1", "status": "running"}));
    for state in [
        RecordingState::Recording,
        RecordingState::Streaming,
        RecordingState::Stopping,
    ] {
        assert!(is_live_session(&row, &status(state, Some("live-1"))));
    }
    assert!(!is_live_session(
        &row,
        &status(RecordingState::Recording, Some("other"))
    ));
    assert!(!is_live_session(
        &row,
        &status(RecordingState::Idle, Some("live-1"))
    ));
    assert!(!is_live_session(
        &session(json!({"id": "live-1", "status": "completed"})),
        &status(RecordingState::Recording, Some("live-1"))
    ));
}

#[test]
fn states_real_totals_and_free_space() {
    let gib = 1024_i64.pow(3);
    assert_eq!(
        storage_label(32, 175 * gib, Some(500 * gib)),
        "32 recordings · 175 GB · 500 GB free"
    );
    assert_eq!(storage_label(1, 0, None), "1 recording · 0 B");
    assert_eq!(format_bytes(Some(269_312.0)), "263 KB");
    assert_eq!(format_bytes(Some((1023 * 1024 + 1000) as f64)), "1 MB");
    assert_eq!(format_bytes(None), "-");
    assert_eq!(duration_ms_label(Some(3_400)), "0:03");
    assert_eq!(duration_ms_label(None), "–");
    assert_eq!(plural(1204, "viewer", None), "1,204 viewers");
}

#[test]
fn what_the_list_shows() {
    assert_eq!(list_state(0, false, true), ListState::Loading);
    assert_eq!(list_state(0, false, false), ListState::Offline);
    assert_eq!(list_state(0, true, false), ListState::Offline);
    assert_eq!(list_state(0, true, true), ListState::Empty);
    assert_eq!(list_state(3, false, false), ListState::Rows);
    let notice = |query: &str, filter, sort, more| partial_notice(50, more, filter, query, sort);
    assert_eq!(
        notice("", LibraryFilter::All, LibrarySort::Newest, true),
        None
    );
    assert_eq!(
        notice("rust", LibraryFilter::All, LibrarySort::Newest, true).as_deref(),
        Some("Searched the 50 newest recordings.")
    );
    assert_eq!(
        notice("", LibraryFilter::Streams, LibrarySort::Newest, true).as_deref(),
        Some("Filtered the 50 newest recordings.")
    );
    assert_eq!(
        notice("", LibraryFilter::All, LibrarySort::Oldest, true).as_deref(),
        Some("Sorted the 50 newest recordings.")
    );
    assert_eq!(
        notice("rust", LibraryFilter::All, LibrarySort::Newest, false),
        None
    );
    assert_eq!(
        notice("   ", LibraryFilter::All, LibrarySort::Newest, true),
        None
    );
    assert_eq!(clear_label(LibraryFilter::All, "rust"), "Clear search");
    assert_eq!(clear_label(LibraryFilter::Streams, ""), "Clear filter");
    assert_eq!(
        clear_label(LibraryFilter::Streams, "rust"),
        "Clear search and filter"
    );
    assert_eq!(library_title("  "), "Untitled recording");
    assert_eq!(library_title("Rust tutorial"), "Rust tutorial");
}

#[test]
fn desktop_selection_picks_moves_and_keys() {
    let ordered = strings(&["a", "b", "c", "d", "e"]);
    let selectable: BTreeSet<String> = strings(&["a", "b", "d", "e"]).into_iter().collect();
    let pick = |selected: &[&str], anchor: Option<&str>, id: &str, modifier| {
        pick_row(
            &Selection {
                selected: strings(selected),
                anchor: anchor.map(str::to_string),
            },
            id,
            modifier,
            &ordered,
            &selectable,
        )
    };
    let replace = pick(&["a", "b"], Some("a"), "d", PickModifier::Replace);
    assert_eq!(replace.selected, ["d"]);
    assert_eq!(replace.anchor.as_deref(), Some("d"));
    let locked = pick(&["a"], Some("a"), "c", PickModifier::Replace);
    assert!(locked.selected.is_empty());
    assert_eq!(locked.anchor.as_deref(), Some("c"));
    assert_eq!(
        pick(&["a"], Some("a"), "d", PickModifier::Toggle).selected,
        ["a", "d"]
    );
    assert_eq!(
        pick(&["a", "d"], Some("d"), "a", PickModifier::Toggle).selected,
        ["d"]
    );
    assert_eq!(
        pick(&["a"], Some("a"), "c", PickModifier::Toggle).selected,
        ["a"]
    );
    assert_eq!(
        pick(&["a"], Some("a"), "e", PickModifier::Range).selected,
        ["a", "b", "d", "e"]
    );
    assert_eq!(
        pick(&[], Some("e"), "b", PickModifier::Range).selected,
        ["b", "d", "e"]
    );
    let first = pick(&[], None, "b", PickModifier::Range);
    assert_eq!(first.selected, ["b"]);
    assert_eq!(first.anchor.as_deref(), Some("b"));
    assert_eq!(pick_modifier(false, false), PickModifier::Replace);
    assert_eq!(pick_modifier(false, true), PickModifier::Toggle);
    assert_eq!(pick_modifier(true, true), PickModifier::Range);

    let step = |active: Option<&str>, step| row_after_move(&ordered, active, step);
    assert_eq!(step(Some("b"), RowMove::Next).as_deref(), Some("c"));
    assert_eq!(step(Some("b"), RowMove::Previous).as_deref(), Some("a"));
    assert_eq!(step(Some("a"), RowMove::Previous).as_deref(), Some("a"));
    assert_eq!(step(Some("e"), RowMove::Next).as_deref(), Some("e"));
    assert_eq!(step(Some("c"), RowMove::First).as_deref(), Some("a"));
    assert_eq!(step(Some("c"), RowMove::Last).as_deref(), Some("e"));
    assert_eq!(step(None, RowMove::Next).as_deref(), Some("a"));
    assert_eq!(row_after_move(&[], Some("a"), RowMove::Next), None);

    assert_eq!(
        key_command("ArrowDown", false, false, false),
        Some(KeyCommand::Move {
            step: RowMove::Next,
            extend: false
        })
    );
    assert_eq!(
        key_command("ArrowUp", true, false, false),
        Some(KeyCommand::Move {
            step: RowMove::Previous,
            extend: true
        })
    );
    assert_eq!(
        key_command(" ", false, false, false),
        Some(KeyCommand::Toggle)
    );
    assert_eq!(
        key_command("Enter", false, false, false),
        Some(KeyCommand::Rename)
    );
    assert_eq!(
        key_command("Escape", false, false, false),
        Some(KeyCommand::Clear)
    );
    assert_eq!(
        key_command("Backspace", false, true, false),
        Some(KeyCommand::Delete)
    );
    assert_eq!(
        key_command("Delete", false, false, false),
        Some(KeyCommand::Delete)
    );
    assert_eq!(key_command("Backspace", false, false, false), None);
    assert_eq!(
        key_command("a", false, true, false),
        Some(KeyCommand::SelectAll)
    );
    assert_eq!(key_command("ArrowDown", false, false, true), None);
    assert_eq!(key_command("k", false, false, false), None);

    let in_view: BTreeSet<String> = strings(&["a", "b"]).into_iter().collect();
    assert_eq!(
        prune_selection(&strings(&["a", "x", "b"]), &in_view),
        ["a", "b"]
    );
    assert_eq!(
        select_all_state(&[], &strings(&["a", "b"])),
        SelectAllState::None
    );
    assert_eq!(
        select_all_state(&strings(&["a"]), &strings(&["a", "b"])),
        SelectAllState::Some
    );
    assert_eq!(
        select_all_state(&strings(&["b", "a"]), &strings(&["a", "b"])),
        SelectAllState::All
    );
    let titles = strings(&["One", "Two", "", "Four", "Five", "Six", "Seven"]);
    let (names, more) = delete_names(&titles);
    assert_eq!(names, ["One", "Two", "Untitled recording", "Four", "Five"]);
    assert_eq!(more, 2);
}

#[test]
fn the_quality_chip_is_quiet_when_fine() {
    assert_eq!(quality_chip(None), None);
    assert_eq!(
        quality_chip(Some(&GateStatus::Ready {
            path: "/x.mp4".into(),
            sampled: true
        })),
        None
    );
    assert_eq!(
        quality_chip(Some(&GateStatus::Repaired {
            path: "/x.mp4".into(),
            interpolated: false
        })),
        None
    );
    let issues = |sampled| {
        quality_chip(Some(&GateStatus::NotHundredPercent {
            path: "/x.mp4".into(),
            reasons: vec!["frames".into()],
            needs_attention: false,
            sampled,
        }))
        .unwrap()
    };
    assert_eq!(issues(false).label, "Quality issues");
    assert!(issues(true).detail.contains("Quick check (long recording)"));
    assert!(!issues(false).detail.contains("Quick check"));
    let failed = quality_chip(Some(&GateStatus::Failed {
        path: "/x.mp4".into(),
        reason: "ffprobe: EOF".into(),
    }))
    .unwrap();
    assert_eq!(failed.label, "Not checked");
    assert!(!failed.detail.contains("ffprobe"));
}

fn finalization(session_id: &str, state: RecordingFinalizationState) -> RecordingFinalizationEvent {
    RecordingFinalizationEvent {
        session_id: session_id.to_string(),
        state,
        progress_percent: None,
        mp4_path: None,
        output_path: None,
        duration_ms: None,
        file_size_bytes: None,
        error: None,
        interruption_recovery: None,
        updated_at: "2026-11-12T10:00:00Z".to_string(),
    }
}

/// W424.
#[test]
fn a_take_says_how_much_sound_is_missing() {
    let line =
        |ms: Value| sound_missing_line(&session(json!({"id": "take", "soundMissingMs": ms})));
    assert_eq!(
        line(json!(1_200)).as_deref(),
        Some("About 1 second of sound is missing, because your computer was too busy.")
    );
    assert_eq!(
        line(json!(3_200)).as_deref(),
        Some("About 3 seconds of sound are missing, because your computer was too busy.")
    );
    assert_eq!(line(json!(null)), None);
}

/// W135.
#[test]
fn a_file_that_ended_early_says_where_and_calls_the_main_recording_complete_only_when_it_is() {
    let row = |overrides: Value| {
        let mut base = json!({
            "id": "take-camera",
            "takeId": "take",
            "recordingRole": "camera",
            "finalizationState": "finalized",
            "durationMs": 4900,
            "endedEarly": {"mainRecordingComplete": true},
        });
        base.as_object_mut()
            .unwrap()
            .extend(overrides.as_object().unwrap().clone());
        separate_file_ended_early(&session(base))
    };
    assert_eq!(
        row(json!({})).as_deref(),
        Some(
            "Ended early, at 0:04. Your computer couldn't keep up. The main recording is complete."
        )
    );
    assert_eq!(
        row(json!({"endedEarly": {"mainRecordingComplete": false}})).as_deref(),
        Some("Ended early, at 0:04. Your computer couldn't keep up.")
    );
    assert_eq!(row(json!({"endedEarly": null})), None);
    // A file that stopped on an error says that instead.
    assert_eq!(
        row(json!({
            "finalizationState": "failed",
            "finalizationError": "Camera muxer exited with exit status: 1",
        })),
        None
    );
}

#[test]
fn finalization_patches_rows_and_journals_late_pages() {
    let finalizing =
        session(json!({"finalizationState": "finalizing", "finalizationProgressPercent": 40}));
    assert!(is_finalizing(&finalizing));
    assert_eq!(finalizing_badge_label(Some(40)), "Saving MP4 · 40%");
    assert_eq!(finalizing_badge_label(None), "Saving MP4…");
    assert_eq!(finalizing_badge_label(Some(100)), "Saving MP4…");

    let mut rows = vec![session(
        json!({"id": "s1", "outputPath": "/a.mkv", "finalizationState": "finalizing"}),
    )];
    let mut done = finalization("s1", RecordingFinalizationState::Finalized);
    done.mp4_path = Some("/a.mp4".into());
    done.file_size_bytes = Some(4096);
    done.duration_ms = Some(3000);
    done.interruption_recovery = Some("recovered".into());
    assert!(apply_finalization_event(&mut rows, &done));
    assert_eq!(rows[0].mp4_path.as_deref(), Some("/a.mp4"));
    assert_eq!(rows[0].file_size_bytes, Some(4096));
    assert_eq!(rows[0].finalization_progress_percent, None);
    assert_eq!(interrupted_take_badge(&rows[0]).unwrap().label, "Recovered");
    assert!(!apply_finalization_event(
        &mut rows,
        &finalization("other", RecordingFinalizationState::Finalized)
    ));
    assert!(finalization_event_needs_refresh(
        &rows,
        &finalization("other", RecordingFinalizationState::Finalized)
    ));
    assert!(!finalization_event_needs_refresh(
        &rows,
        &finalization("other", RecordingFinalizationState::Finalizing)
    ));
    // One file of a take: its other files' rows speak about it (W135).
    let take = [
        session(json!({"id": "take"})),
        session(json!({"id": "take-screen", "takeId": "take", "recordingRole": "screen"})),
    ];
    for id in ["take", "take-screen"] {
        assert!(finalization_event_needs_refresh(
            &take,
            &finalization(id, RecordingFinalizationState::Finalized)
        ));
    }
    assert!(!finalization_event_needs_refresh(
        &take,
        &finalization("take", RecordingFinalizationState::Failed)
    ));

    // A page asked for before the event lands after it: the event wins.
    let mut journal = FinalizationJournal::default();
    let checkpoint = journal.checkpoint();
    journal.record(&done);
    let mut late = vec![session(
        json!({"id": "s1", "outputPath": "/a.mkv", "finalizationState": "finalizing"}),
    )];
    journal.reconcile(&mut late, checkpoint);
    assert_eq!(late[0].mp4_path.as_deref(), Some("/a.mp4"));
    let mut later = vec![session(
        json!({"id": "s1", "finalizationState": "finalizing"}),
    )];
    journal.reconcile(&mut later, journal.checkpoint());
    assert!(is_finalizing(&later[0]));
}

#[test]
fn the_finalization_journal_keeps_only_the_newest_takes() {
    // One event per take used to stay for the life of the app.
    let mut journal = FinalizationJournal::default();
    for take in 0..1000 {
        journal.record(&finalization(
            &format!("s{take}"),
            RecordingFinalizationState::Finalized,
        ));
    }
    assert_eq!(journal.len(), FINALIZATION_JOURNAL_CAP);
    // A page asked for before the newest take still gets its event.
    let checkpoint = journal.checkpoint() - 1;
    let mut done = finalization("s1000", RecordingFinalizationState::Finalized);
    done.mp4_path = Some("/new.mp4".into());
    journal.record(&done);
    let mut late = vec![session(
        json!({"id": "s1000", "outputPath": "/new.mkv", "finalizationState": "finalizing"}),
    )];
    journal.reconcile(&mut late, checkpoint);
    assert_eq!(late[0].mp4_path.as_deref(), Some("/new.mp4"));
    assert_eq!(journal.len(), FINALIZATION_JOURNAL_CAP);
}

fn log(code: &str, message: &str) -> SessionLogEntry {
    serde_json::from_value(json!({
        "id": "l1", "sessionId": "s1", "level": "error", "code": code,
        "message": message, "sourceId": null, "permissionPane": null,
        "createdAt": "2026-11-12T10:00:00Z"
    }))
    .unwrap()
}

#[test]
fn a_refused_record_badges_its_row_from_its_log() {
    let row = session(json!({"status": "failed", "sessionLogCount": 2}));
    assert!(may_be_start_failed(&row));
    assert_eq!(start_failed_badge(&row, None), None);
    let badge = start_failed_badge(
        &row,
        Some(&[log(
            "session-start-failed",
            "Record was refused; the session was marked failed: No screen chosen.",
        )]),
    )
    .unwrap();
    assert_eq!(badge.label, "Didn't start");
    assert_eq!(
        badge.detail,
        "This recording stopped before it started, so there is no file. No screen chosen."
    );
    let plain = start_failed_badge(&row, Some(&[log("session-start-failed", "refused")])).unwrap();
    assert_eq!(
        plain.detail,
        "This recording stopped before it started, so there is no file."
    );
    assert_eq!(start_failed_badge(&row, Some(&[log("other", "x")])), None);
    let with_file = session(json!({"status": "failed", "sessionLogCount": 2, "mp4Path": "/x.mp4"}));
    assert!(!may_be_start_failed(&with_file));
}

#[test]
fn a_stopped_separate_file_says_what_it_kept() {
    let row = |overrides: Value| {
        let mut base = json!({
            "recordingRole": "camera",
            "finalizationState": "failed",
            "finalizationError": "camera capture failed after source recovery",
            "durationMs": 61_000,
            "status": "completed",
            "outputPath": "/c.mkv"
        });
        for (key, value) in overrides.as_object().unwrap() {
            base[key] = value.clone();
        }
        session(base)
    };
    let stopped = separate_file_stopped(&row(json!({}))).unwrap();
    assert_eq!(stopped.label, "Stopped early");
    assert_eq!(
        stopped.detail,
        "The camera stopped sending video and couldn't be restarted. The first 1:01 is kept."
    );
    assert!(stopped.exportable);
    assert!(can_export_mp4(&row(json!({}))));
    let short = separate_file_stopped(&row(json!({"durationMs": 400}))).unwrap();
    assert!(!short.exportable);
    assert!(!can_export_mp4(&row(json!({"durationMs": 400}))));
    let missing = separate_file_stopped(&row(
        json!({"finalizationError": "the file was missing after stop"}),
    ))
    .unwrap();
    assert_eq!(missing.label, "Not saved");
    assert_eq!(
        separate_file_stopped(&row(json!({"recordingRole": "combined"}))),
        None
    );
    assert_eq!(recording_role_label("screen"), Some("Screen"));
    assert_eq!(
        recording_role_row_note("camera"),
        Some("camera, microphone track")
    );
}

/// Electron since the `videorc-rust` sync: cloud shows and cloud recordings
/// count (efa5872ea, d3f6a6dcb); an imported .mov reads MOV and an imported
/// .MKV exports MP4 (57dbfabb1).
#[test]
fn cloud_modes_mov_imports_and_upper_case_mkv() {
    assert!(session_mode_streamed("cloud-stream"));
    assert!(session_mode_recorded("cloud-recording"));
    assert!(!session_mode_recorded("cloud-stream"));
    let show = session(json!({"mode": "cloud-stream", "streamPreset": "1080p30"}));
    assert_eq!(
        session_format_label(&show).as_deref(),
        Some("Cloud show · 1080p30")
    );
    let room = session(json!({"mode": "cloud-room"}));
    assert_eq!(session_format_label(&room).as_deref(), Some("Cloud show"));
    let mov = session(json!({"mode": "imported", "mp4Path": "/m/Clip.MOV"}));
    assert_eq!(session_format_label(&mov).as_deref(), Some("MOV"));
    let mkv = session(json!({"mode": "imported", "outputPath": "/m/Take.MKV"}));
    assert!(can_export_mp4(&mkv));
}

// ── The Library against a scripted backend ──────────────────────────────

#[derive(Default)]
struct Script {
    calls: Vec<String>,
    answers: BTreeMap<String, Result<Value, RpcError>>,
}

#[derive(Default)]
struct Fake(Mutex<Script>);

impl Fake {
    fn answer(&self, method: &str, value: Value) {
        self.0
            .lock()
            .unwrap()
            .answers
            .insert(method.to_string(), Ok(value));
    }
    fn refuse(&self, method: &str, error: RpcError) {
        self.0
            .lock()
            .unwrap()
            .answers
            .insert(method.to_string(), Err(error));
    }
    fn calls(&self) -> Vec<String> {
        self.0.lock().unwrap().calls.clone()
    }
}

impl LibraryBackend for Fake {
    async fn library_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        let mut script = self.0.lock().unwrap();
        script.calls.push(format!("{method} {params}"));
        script
            .answers
            .get(method)
            .cloned()
            .unwrap_or(Ok(Value::Null))
    }
}

#[derive(Default)]
struct Trash {
    moved: Mutex<Vec<String>>,
    fail: Mutex<usize>,
}

impl LibraryFiles for Trash {
    async fn trash_session_deletion(&self, operation_id: &str) -> Result<TrashOutcome, String> {
        self.moved.lock().unwrap().push(operation_id.to_string());
        Ok(TrashOutcome {
            deleted: true,
            failed_count: *self.fail.lock().unwrap(),
            session_id: String::new(),
        })
    }
}

fn library() -> (Arc<Library<Fake, Trash>>, Arc<Fake>, Arc<Trash>) {
    let fake = Arc::new(Fake::default());
    let trash = Arc::new(Trash::default());
    fake.answer(
        "sessions.list",
        json!({"items": [
            {"id": "s1", "title": "First", "startedAt": "2026-11-01T10:00:00Z", "status": "completed",
             "mode": "record", "healthEventCount": 0, "sessionLogCount": 0, "aiArtifactCount": 0,
             "commentCount": 0, "outputPath": "/r/s1.mkv", "finalizationState": "finalizing"},
            {"id": "s2", "title": "Second", "startedAt": "2026-11-02T10:00:00Z", "status": "failed",
             "mode": "record", "healthEventCount": 0, "sessionLogCount": 1, "aiArtifactCount": 0,
             "commentCount": 0}
        ], "nextCursor": "c1"}),
    );
    fake.answer("sessions.storage", json!({"count": 2, "totalBytes": 2048}));
    fake.answer("sessions.delete.pending", json!([]));
    fake.answer(
        "sessions.logs.list",
        json!({"entries": [{"id": "l", "sessionId": "s2", "level": "error",
            "code": "session-start-failed", "message": "reason=No screen chosen.",
            "sourceId": null, "permissionPane": null, "createdAt": "2026-11-02T10:00:00Z"}]}),
    );
    (
        Arc::new(Library::new(fake.clone(), trash.clone())),
        fake,
        trash,
    )
}

#[tokio::test]
async fn refresh_reads_the_first_page_the_totals_and_the_refused_rows_logs() {
    let (library, fake, _) = library();
    library.refresh().await.unwrap();
    let data = library.data();
    assert!(data.loaded);
    assert_eq!(data.sessions.len(), 2);
    assert_eq!(data.next_cursor.as_deref(), Some("c1"));
    assert_eq!(data.totals, Some((2, 2048)));
    assert_eq!(data.logs.get("s2").map(Vec::len), Some(1));
    let calls = fake.calls();
    assert!(calls[0].starts_with("sessions.delete.pending"));
    assert!(
        calls
            .iter()
            .any(|call| call == "sessions.list {\"limit\":50}")
    );
    // Asked once only.
    library.refresh().await.unwrap();
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|call| call.starts_with("sessions.logs.list"))
            .count(),
        1
    );
}

#[tokio::test]
async fn a_refused_rows_logs_go_when_the_row_leaves_the_list() {
    let (library, fake, _) = library();
    library.refresh().await.unwrap();
    assert!(library.data().logs.contains_key("s2"));
    // s2 deleted: the next first page lists s1 only.
    fake.answer(
        "sessions.list",
        json!({"items": [
            {"id": "s1", "title": "First", "startedAt": "2026-11-01T10:00:00Z", "status": "completed",
             "mode": "record", "healthEventCount": 0, "sessionLogCount": 0, "aiArtifactCount": 0,
             "commentCount": 0, "outputPath": "/r/s1.mkv"}
        ], "nextCursor": null}),
    );
    library.refresh().await.unwrap();
    assert!(library.data().logs.is_empty());
    assert!(library.lock().logs_asked.is_empty());
}

#[tokio::test]
async fn load_more_appends_the_next_page_once() {
    let (library, fake, _) = library();
    library.refresh().await.unwrap();
    fake.answer(
        "sessions.list",
        json!({"items": [
            {"id": "s2", "title": "Second", "startedAt": "2026-11-02T10:00:00Z", "status": "failed",
             "mode": "record", "healthEventCount": 0, "sessionLogCount": 1, "aiArtifactCount": 0, "commentCount": 0},
            {"id": "s3", "title": "Third", "startedAt": "2026-10-02T10:00:00Z", "status": "completed",
             "mode": "stream", "healthEventCount": 0, "sessionLogCount": 0, "aiArtifactCount": 0, "commentCount": 0}
        ]}),
    );
    library.load_more().await.unwrap();
    let data = library.data();
    assert_eq!(
        data.sessions
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>(),
        ["s1", "s2", "s3"]
    );
    assert_eq!(data.next_cursor, None);
    assert!(
        fake.calls()
            .iter()
            .any(|call| call == "sessions.list {\"cursor\":\"c1\",\"limit\":50}")
    );
}

/// A backend that pages `rows` as the real one does (`list_session_items_page`):
/// newest first by start and id, each cursor its page's last row, at most 200.
#[derive(Default)]
struct Paged {
    rows: Mutex<Vec<SessionListItem>>,
    /// Each answers one `sessions.list` late: read at once, handed over when
    /// the test says so.
    held: Mutex<Vec<tokio::sync::oneshot::Receiver<()>>>,
    lists: Mutex<Vec<Value>>,
}

impl Paged {
    /// `rec-<number>`: the higher, the newer.
    fn add(&self, numbers: impl IntoIterator<Item = usize>) {
        let mut rows = self.rows.lock().unwrap();
        rows.extend(numbers.into_iter().map(|number| {
            session(json!({
                "id": format!("rec-{number}"),
                "startedAt": format!("2026-07-01T10:{:02}:{:02}Z", number / 60, number % 60),
            }))
        }));
        rows.sort_by(|a, b| (&b.started_at, &b.id).cmp(&(&a.started_at, &a.id)));
    }
    fn remove(&self, numbers: std::ops::RangeInclusive<usize>) {
        let gone: Vec<String> = numbers.map(|number| format!("rec-{number}")).collect();
        self.rows
            .lock()
            .unwrap()
            .retain(|row| !gone.contains(&row.id));
    }
    /// Holds the next list answer back until the sender is used.
    fn hold(&self) -> tokio::sync::oneshot::Sender<()> {
        let (release, held) = tokio::sync::oneshot::channel();
        self.held.lock().unwrap().push(held);
        release
    }
    async fn asked(&self, lists: usize) {
        while self.lists.lock().unwrap().len() < lists {
            tokio::task::yield_now().await;
        }
    }
}

impl LibraryBackend for Paged {
    async fn library_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        if method != "sessions.list" {
            return Ok(Value::Null);
        }
        let answer = {
            let rows = self.rows.lock().unwrap();
            let after = params["cursor"].as_str();
            let from = after.map_or(0, |after| {
                rows.partition_point(|row| {
                    format!("{}|{}", row.started_at, row.id).as_str() >= after
                })
            });
            let limit = (params["limit"].as_u64().unwrap() as usize).clamp(1, 200);
            let items: Vec<_> = rows[from..].iter().take(limit).collect();
            let next = (from + items.len() < rows.len()).then(|| {
                items
                    .last()
                    .map(|row| format!("{}|{}", row.started_at, row.id))
            });
            json!({ "items": items, "nextCursor": next })
        };
        let held = self.held.lock().unwrap().pop();
        self.lists.lock().unwrap().push(params);
        if let Some(held) = held {
            let _ = held.await;
        }
        Ok(answer)
    }
}

/// A Library over `rec-1` to `rec-<count>`, with `pages` of them loaded.
async fn paged(count: usize, pages: usize) -> (Arc<Library<Paged, Trash>>, Arc<Paged>) {
    let backend = Arc::new(Paged::default());
    backend.add(1..=count);
    let library = Arc::new(Library::new(backend.clone(), Arc::new(Trash::default())));
    library.refresh().await.unwrap();
    for _ in 1..pages {
        library.load_more().await.unwrap();
    }
    backend.lists.lock().unwrap().clear();
    (library, backend)
}

/// The loaded rows' numbers, as listed.
fn listed<B: LibraryBackend, F: LibraryFiles>(library: &Library<B, F>) -> Vec<usize> {
    let number = |row: &SessionListItem| row.id["rec-".len()..].parse().unwrap();
    library.data().sessions.iter().map(number).collect()
}

fn down(from: usize, to: usize) -> Vec<usize> {
    (to..=from).rev().collect()
}

#[tokio::test]
async fn a_refresh_keeps_the_rows_load_more_brought_in() {
    let (library, backend) = paged(400, 5).await;
    assert_eq!(listed(&library), down(400, 151));
    // A new take, a deleted one and a new name, far down the list.
    backend.add([401]);
    backend.remove(300..=300);
    backend.rows.lock().unwrap()[230].title = "Renamed".into();
    library.refresh().await.unwrap();
    let mut wanted = down(401, 151);
    wanted.retain(|number| *number != 300);
    assert_eq!(listed(&library), wanted);
    assert_eq!(library.data().sessions[230].title, "Renamed");
    // Nothing is skipped or listed twice by the next page.
    library.load_more().await.unwrap();
    wanted.extend(down(150, 101));
    assert_eq!(listed(&library), wanted);
    assert!(!library.data().loading_more);
}

#[tokio::test]
async fn a_refresh_with_nothing_new_loads_no_further_rows() {
    let (library, backend) = paged(400, 1).await;
    for _ in 0..3 {
        library.refresh().await.unwrap();
    }
    assert_eq!(listed(&library), down(400, 351));
    assert_eq!(backend.lists.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn a_list_loaded_to_its_end_stays_whole() {
    let (library, backend) = paged(120, 3).await;
    assert_eq!(library.data().next_cursor, None);
    // An import can be older than every recording.
    backend.add([0, 121]);
    library.refresh().await.unwrap();
    assert_eq!(listed(&library), down(121, 0));
    assert_eq!(library.data().next_cursor, None);
}

#[tokio::test]
async fn deleting_every_loaded_row_brings_in_the_next_ones() {
    let (library, backend) = paged(400, 2).await;
    backend.remove(301..=400);
    library.refresh().await.unwrap();
    assert_eq!(listed(&library)[..50], down(300, 251));
    assert!(library.data().next_cursor.is_some());
}

#[tokio::test]
async fn load_more_and_a_refresh_at_the_same_time_both_count() {
    // The page lands while the refresh is still reading.
    let (library, backend) = paged(400, 1).await;
    let release = backend.hold();
    let refresh = tokio::spawn({
        let library = library.clone();
        async move { library.refresh().await }
    });
    backend.asked(1).await;
    library.load_more().await.unwrap();
    release.send(()).unwrap();
    refresh.await.unwrap().unwrap();
    assert_eq!(listed(&library), down(400, 301));

    // The refresh lands while the page is still being read: the list's end
    // stands, then it has moved.
    for (new, gone) in [(401, None), (402, Some(301))] {
        let from = listed(&library).len();
        let release = backend.hold();
        backend.lists.lock().unwrap().clear();
        let more = tokio::spawn({
            let library = library.clone();
            async move { library.load_more().await }
        });
        backend.asked(1).await;
        assert!(library.data().loading_more);
        backend.add([new]);
        if let Some(gone) = gone {
            backend.remove(gone..=gone);
            // The list's last row goes too, and with it the place it ended.
            let last = *listed(&library).last().unwrap();
            backend.remove(last..=last);
        }
        library.refresh().await.unwrap();
        assert!(library.data().loading_more, "still on its way");
        release.send(()).unwrap();
        more.await.unwrap().unwrap();
        let rows = listed(&library);
        assert!(!library.data().loading_more);
        assert!(rows.len() >= from + 49, "{from} rows, then {}", rows.len());
        let all: Vec<usize> = backend
            .rows
            .lock()
            .unwrap()
            .iter()
            .map(|row| row.id["rec-".len()..].parse().unwrap())
            .collect();
        assert_eq!(rows, all[..rows.len()], "no gap and no row twice");
    }
}

#[tokio::test]
async fn a_page_that_could_not_be_read_leaves_the_list_as_it_was() {
    let (library, fake, _) = library();
    library.refresh().await.unwrap();
    fake.refuse(
        "sessions.list",
        RpcError::new("sessions.list", "closed", "gone"),
    );
    assert!(library.refresh().await.is_err());
    assert!(library.load_more().await.is_err());
    let data = library.data();
    assert_eq!(data.sessions.len(), 2);
    assert_eq!(data.next_cursor.as_deref(), Some("c1"));
    assert!(!data.loading_more);
}

#[tokio::test]
async fn rows_follow_the_export_and_a_finished_take_rereads_the_totals() {
    let (library, fake, _) = library();
    library.refresh().await.unwrap();
    let mut done = finalization("s1", RecordingFinalizationState::Finalized);
    done.mp4_path = Some("/r/s1.mp4".into());
    fake.answer("sessions.storage", json!({"count": 2, "totalBytes": 4096}));
    library.on_event(BackendEvent::RecordingFinalization(Box::new(done)));
    let data = library.data();
    assert_eq!(data.sessions[0].mp4_path.as_deref(), Some("/r/s1.mp4"));
    for _ in 0..50 {
        if library.data().totals == Some((2, 4096)) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(library.data().totals, Some((2, 4096)));
}

#[tokio::test]
async fn a_delete_moves_each_operations_files_and_keeps_what_would_not_move() {
    let (library, fake, trash) = library();
    fake.answer(
        "sessions.delete",
        json!([{"operationId": "op-1", "sessionId": "s1", "pathCount": 1, "blockedPathCount": 0}]),
    );
    library.delete(&["s1".to_string()]).await.unwrap();
    assert_eq!(*trash.moved.lock().unwrap(), ["op-1"]);
    assert!(
        fake.calls()
            .iter()
            .any(|call| call == "sessions.delete {\"sessionIds\":[\"s1\"]}")
    );
    *trash.fail.lock().unwrap() = 1;
    assert_eq!(
        library.delete(&["s1".to_string()]).await,
        Err(DeleteError::FilesKept(
            if cfg!(target_os = "windows") {
                "1 file couldn't be moved to the Recycle Bin, so its recording was kept."
            } else {
                "1 file couldn't be moved to the Trash, so its recording was kept."
            }
            .into()
        ))
    );
    fake.refuse(
        "sessions.delete",
        RpcError::new("sessions.delete", "noise-cleanup-mutation-blocked", "busy"),
    );
    assert!(matches!(
        library.delete(&["s1".to_string()]).await,
        Err(DeleteError::Rpc(_))
    ));
}

#[tokio::test]
async fn rename_duplicate_import_and_markers_ask_the_backend_by_name() {
    let (library, fake, _) = library();
    library.rename("s1", "New name").await.unwrap();
    fake.answer("sessions.duplicate", json!({"sessionId": "s1-copy"}));
    assert_eq!(
        library.duplicate("s1").await.unwrap().as_deref(),
        Some("s1-copy")
    );
    fake.answer("sessions.import", json!({"sessionId": "imported"}));
    assert_eq!(
        library.import("resource:1", None).await.unwrap().as_deref(),
        Some("imported")
    );
    fake.answer(
        "session.markers.list",
        json!({"markers": [{"id": "m1", "sessionId": "s1", "atSeconds": 12.5, "label": "Intro",
            "source": "manual", "createdAt": "2026-11-01T10:00:12Z", "revision": 1}], "nextCursor": "n"}),
    );
    let (markers, cursor) = library.markers("s1", None).await.unwrap();
    assert_eq!(markers[0].label.as_deref(), Some("Intro"));
    assert_eq!(cursor.as_deref(), Some("n"));
    library.rename_marker("s1", "m1", None).await.unwrap();
    // Compared as JSON values, not strings: serde_json's key order depends
    // on whether a crate in the build turns on `preserve_order`.
    let calls = fake.calls();
    let asked: Vec<(&str, serde_json::Value)> = calls
        .iter()
        .filter_map(|call| {
            let (method, params) = call.split_once(' ')?;
            Some((method, serde_json::from_str(params).ok()?))
        })
        .collect();
    for (method, params) in [
        (
            "sessions.rename",
            json!({"sessionId": "s1", "title": "New name"}),
        ),
        ("sessions.duplicate", json!({"sessionId": "s1"})),
        ("sessions.import", json!({"sourceCapability": "resource:1"})),
        (
            "session.marker.rename",
            json!({"markerId": "m1", "sessionId": "s1"}),
        ),
    ] {
        assert!(
            asked
                .iter()
                .any(|(asked, sent)| *asked == method && *sent == params),
            "{method} {params} in {calls:?}"
        );
    }
}

#[tokio::test]
async fn a_capture_start_and_end_read_the_list_again_and_marker_news_is_counted() {
    let (library, fake, _) = library();
    library.on_event(BackendEvent::Ready(BackendConnection {
        host: "127.0.0.1".into(),
        port: 4620,
        token: "tok".into(),
        pid: 1,
        parent_pid: None,
    }));
    let lists = || {
        fake.calls()
            .iter()
            .filter(|call| call.starts_with("sessions.list"))
            .count()
    };
    for _ in 0..50 {
        if lists() >= 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(library.data().server, Some((4620, "tok".into())));
    assert!(library.data().online);
    library.on_event(BackendEvent::RecordingStatus(Box::new(status(
        RecordingState::Recording,
        Some("s9"),
    ))));
    // A tick that repeats the state reads nothing.
    library.on_event(BackendEvent::RecordingStatus(Box::new(status(
        RecordingState::Recording,
        Some("s9"),
    ))));
    library.on_event(BackendEvent::RecordingStatus(Box::new(status(
        RecordingState::Idle,
        Some("s9"),
    ))));
    for _ in 0..50 {
        if lists() >= 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert_eq!(lists(), 3);
    library.on_event(BackendEvent::Untyped {
        event: MARKER_CREATED_EVENT.into(),
        payload: json!({"sessionId": "s1"}),
    });
    assert!(library.data().marker_changes.contains_key("s1"));
    library.on_event(BackendEvent::ConnectionClosed {
        reason: "gone".into(),
    });
    assert!(!library.data().online);
}

#[tokio::test]
async fn noise_cleanup_and_cloud_download_events_reach_the_page_and_the_bell() {
    let (library, fake, _) = library();
    let mut notices = library.notices();
    library.on_event(BackendEvent::Untyped {
        event: noise::STATUS_EVENT.into(),
        payload: json!({
            "id": "cleanup-1", "sourceSessionId": "s1", "status": "completed",
            "progressPercent": 100, "preset": "speech-v1", "outputSessionId": "s1-clean",
            "createdAt": "2026-11-01T10:00:00Z", "updatedAt": "2026-11-01T10:05:00Z"
        }),
    });
    assert_eq!(library.data().noise_jobs.len(), 1);
    assert_eq!(
        notices.try_recv().unwrap(),
        LibraryNotice::NoiseCleanupCompleted(noise::CompletedNotice {
            key: "noise-cleanup:cleanup-1".into(),
            job_id: "cleanup-1".into(),
            output_session_id: "s1-clean".into(),
        })
    );
    // A finished copy is a new recording: the list is read again.
    for _ in 0..50 {
        if fake
            .calls()
            .iter()
            .any(|call| call.starts_with("sessions.list"))
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        fake.calls()
            .iter()
            .any(|call| call.starts_with("sessions.list"))
    );

    // A download that finishes with no Cloud tab open goes to the bell; with
    // one open, the row says it.
    let done = json!({"jobId": "j1", "recordingId": "r1", "state": "done"});
    library.on_event(BackendEvent::Untyped {
        event: cloud::CLOUD_DOWNLOAD_EVENT.into(),
        payload: done.clone(),
    });
    assert!(library.data().cloud_downloads.contains_key("r1"));
    assert!(matches!(
        notices.try_recv().unwrap(),
        LibraryNotice::CloudDownload(cloud::CloudDownloadNotice::Saved { .. })
    ));
    library.cloud_view_shown(true);
    library.on_event(BackendEvent::Untyped {
        event: cloud::CLOUD_DOWNLOAD_EVENT.into(),
        payload: done,
    });
    assert!(notices.try_recv().is_err());
    library.cloud_view_shown(false);
    assert_eq!(LIBRARY_EVENTS.len(), 6);
}

// ── The page as one value ───────────────────────────────────────────────

/// The Studio idle and connected: the pill reads Ready.
struct IdleStudio(RecordingStatus);

impl LibrarySession for IdleStudio {
    fn status(&self) -> &RecordingStatus {
        &self.0
    }
    fn status_pill(&self) -> (&'static str, StatusTone) {
        ("Ready", StatusTone::Good)
    }
}

/// No Clean cut job runs and no recording is eligible.
struct NoCleanCut;

impl CleanCutRules for NoCleanCut {
    fn is_active(&self, _job: &videorc_protocol::CleanCutJob) -> bool {
        false
    }
    fn is_eligible(&self, _session: &SessionListItem) -> bool {
        false
    }
    fn status_label(
        &self,
        _job: &videorc_protocol::CleanCutJob,
        _capture: CleanCutCapture,
    ) -> String {
        String::new()
    }
}

#[test]
fn the_page_view_reads_rows_menus_and_the_questions() {
    let sessions = vec![
        session(
            json!({"id": "a", "title": "Alpha", "startedAt": "2026-11-01T10:00:00Z",
            "mp4Path": "/a.mp4", "durationMs": 3000, "fileSizeBytes": 269312, "sceneLabel": "Screen only"}),
        ),
        session(
            json!({"id": "b", "title": "Beta", "startedAt": "2026-11-02T10:00:00Z",
            "outputPath": "/b.mkv", "finalizationState": "failed", "finalizationError": "ffmpeg died",
            "commentCount": 3}),
        ),
    ];
    let logs = BTreeMap::new();
    let mut ui = LibraryUi::default();
    ui.selection.selected = strings(&["a"]);
    ui.delete = Some(DeleteState {
        ids: strings(&["a", "b"]),
        titles: strings(&["Alpha", "Beta"]),
        pending: false,
    });
    let session_view = IdleStudio(status(RecordingState::Idle, None));
    let input = ViewInput {
        data: DataFacts {
            sessions: &sessions,
            has_more: false,
            loading_more: false,
            loaded: true,
            online: true,
            totals: Some((2, 269312)),
            logs: &logs,
        },
        session: &session_view,
        clean_cut: &NoCleanCut,
        ui: &ui,
        free_bytes: None,
        now: chrono::Utc::now(),
        clean_cuts: &[],
        noise_jobs: &[],
        noise_premium_locked: None,
    };
    let page = library_view(&input);
    assert_eq!(page.list_state, ListState::Rows);
    assert_eq!(page.footer.as_deref(), Some("2 recordings · 263 KB"));
    // Newest first: Beta, then Alpha.
    assert_eq!(page.rows[0].id, "b");
    assert!(page.rows[0].active);
    let beta = &page.rows[0];
    assert_eq!(
        beta.file,
        FileCell::Problem {
            label: "MP4 failed".into(),
            detail: "ffmpeg died".into()
        }
    );
    let labels: Vec<&str> = beta.menu.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Play",
            "Markers",
            reveal_in_file_manager_label(),
            "Reduce noise",
            "Retry MP4 export",
            "Open in Stream Manager",
            "Rename…",
            "Duplicate",
            "Check quality",
            "Delete"
        ]
    );
    let alpha = &page.rows[1];
    assert!(alpha.selected);
    assert_eq!(alpha.size, "263 KB");
    assert_eq!(alpha.duration, "0:03");
    assert_eq!(alpha.file, FileCell::Format("MP4".into()));
    assert_eq!(alpha.scene.as_ref().unwrap().text, "Screen only");
    assert_eq!(
        alpha.poster,
        PosterView::Picture {
            version: Some(3000)
        }
    );
    assert!(
        alpha
            .menu
            .iter()
            .find(|i| i.id == MenuId::StreamManager)
            .unwrap()
            .disabled
    );
    assert_eq!(page.selected_count, 1);
    assert_eq!(page.select_all, SelectAllState::Some);
    let delete = page.delete.unwrap();
    let (title, confirm_label) = if cfg!(target_os = "windows") {
        (
            "Move 2 recordings to the Recycle Bin?",
            "Move to Recycle Bin",
        )
    } else {
        ("Move 2 recordings to the Trash?", "Move to Trash")
    };
    assert_eq!(delete.title, title);
    assert_eq!(delete.names, ["Alpha", "Beta"]);
    assert_eq!(delete.confirm_label, confirm_label);

    // W50: a voice take (camera and screen off) shows a waveform, not the
    // still background as its poster; it is still an MP4 that plays.
    let voice = vec![session(
        json!({"id": "v", "title": "Voice", "startedAt": "2026-11-03T10:00:00Z",
        "mp4Path": "/v.mp4", "durationMs": 4000, "sceneLabel": "Voice only", "voiceOnly": true}),
    )];
    let voice_input = ViewInput {
        data: DataFacts {
            sessions: &voice,
            ..input.data
        },
        ..input
    };
    let page = library_view(&voice_input);
    let row = &page.rows[0];
    assert_eq!(row.poster, PosterView::Voice);
    assert_eq!(row.file, FileCell::Format("MP4".into()));
    assert_eq!(row.scene.as_ref().unwrap().text, "Voice only");
}

#[test]
fn the_markers_dialog_hides_a_delete_until_its_toast_closes() {
    let recording = session(json!({"id": "s1", "title": "Show", "mp4Path": "/s.mp4"}));
    let mut state = MarkersState::open(&recording);
    let generation = state.begin_load();
    let marker = |id: &str, label: Option<&str>| SessionMarker {
        id: id.into(),
        session_id: "s1".into(),
        at_seconds: 65.0,
        label: label.map(str::to_string),
        source: "voice".into(),
        created_at: String::new(),
        revision: 1,
    };
    state.loaded(
        generation,
        false,
        vec![marker("m1", Some("Intro")), marker("m2", None)],
        None,
    );
    let view = state.view(
        std::slice::from_ref(&recording),
        &status(RecordingState::Idle, None),
        true,
    );
    assert_eq!(view.title, "Markers · Show");
    assert_eq!(view.line, None);
    assert_eq!(view.rows[0].time, "1:05");
    assert_eq!(view.rows[0].context, "Voice");
    assert_eq!(view.rows[1].name, "Untitled marker");
    assert_eq!(view.rows[1].rename_label, "Rename marker");
    assert!(state.hide("m1").is_some());
    assert!(state.hide("m1").is_none());
    // A reload while the Undo waits keeps it hidden.
    let generation = state.begin_load();
    state.loaded(
        generation,
        false,
        vec![marker("m1", Some("Intro")), marker("m2", None)],
        None,
    );
    assert_eq!(state.markers.len(), 1);
    // A stale load is dropped.
    state.loaded(generation - 1, false, Vec::new(), None);
    assert_eq!(state.markers.len(), 1);
    let none = session(json!({"id": "s1", "title": "Show"}));
    let view = state.view(
        std::slice::from_ref(&none),
        &status(RecordingState::Idle, None),
        true,
    );
    assert_eq!(
        view.line,
        Some("This recording has no video file. Its marker times are still saved.")
    );
}

/// `library-view.test.ts`, `session-finalization.test.ts`,
/// `separate-source-recordings{,-view}.test.ts`: the helpers part 6 adds.
#[test]
fn a_finished_cleanup_shows_only_when_nothing_hides_it() {
    assert!(reveals_finished_cleanup(LibraryFilter::All, ""));
    assert!(!reveals_finished_cleanup(LibraryFilter::All, "rust"));
    assert!(!reveals_finished_cleanup(LibraryFilter::Recordings, ""));
}

#[test]
fn saving_mp4_comes_back_after_a_relaunch_and_ready_is_said_once() {
    let finalizing = |percent: u8| {
        session(json!({"id": "s-1", "finalizationState": "finalizing",
            "finalizationProgressPercent": percent}))
    };
    let finalized = session(json!({"id": "s-1", "finalizationState": "finalized"}));
    let (mut active, mut announced) = (BTreeSet::new(), BTreeSet::new());
    assert_eq!(
        finalization_notices_for_rows(&[finalizing(40)], &mut active, &mut announced),
        [FinalizationNotice::Finalizing {
            session_id: "s-1".into(),
            label: "Saving MP4 · 40%".into()
        }]
    );
    let rows = [finalized.clone()];
    assert_eq!(
        finalization_notices_for_rows(&rows, &mut active, &mut announced),
        [FinalizationNotice::Ready {
            session_id: "s-1".into()
        }]
    );
    assert!(finalization_notices_for_rows(&rows, &mut active, &mut announced).is_empty());

    // A stale finalizing row after the finalized event never reopens it.
    let mut active = BTreeSet::from(["s-1".to_string()]);
    let mut announced = BTreeSet::from(["s-1".to_string()]);
    assert!(
        finalization_notices_for_rows(&[finalizing(98)], &mut active, &mut announced).is_empty()
    );
    assert!(finalization_notices_for_rows(&rows, &mut active, &mut announced).is_empty());
    assert!(!active.contains("s-1"));

    // A failed export a row opened, with its error.
    let mut active = BTreeSet::from(["s-1".to_string()]);
    let failed = session(json!({"id": "s-1", "finalizationState": "failed",
        "finalizationError": "disk full"}));
    assert_eq!(
        finalization_notices_for_rows(&[failed], &mut active, &mut BTreeSet::new()),
        [FinalizationNotice::Failed {
            session_id: "s-1".into(),
            error: Some("disk full".into())
        }]
    );
    assert!(active.is_empty());
}

#[test]
fn a_takes_siblings_and_the_separate_file_toast() {
    let rows = [
        session(json!({"id": "take-camera", "takeId": "take", "recordingRole": "camera"})),
        session(json!({"id": "other"})),
        session(json!({"id": "take", "takeId": "take", "recordingRole": "combined"})),
        session(json!({"id": "take-screen", "takeId": "take", "recordingRole": "screen"})),
    ];
    assert_eq!(
        ids(&take_siblings(&rows[2], &rows)),
        strings(&["take-screen", "take-camera"])
    );
    assert!(take_siblings(&rows[1], &rows).is_empty());

    assert_eq!(
        separate_file_role_from_message("Screen muxer exited before Stop (exit status: 0)"),
        Some("screen")
    );
    assert_eq!(
        separate_file_role_from_message("Camera file: Audio teardown failed: x"),
        Some("camera")
    );
    assert_eq!(
        separate_file_role_from_message("Encoder writer could not be reaped"),
        None
    );
    assert_eq!(separate_file_role_from_message("Screenshot failed"), None);

    let toast = |message: &str, running| {
        let (title, description) = separate_file_failed_toast(message, running);
        (title, description)
    };
    assert_eq!(
        toast("Screen capture failed after source recovery", true),
        (
            "Screen file stopped".to_string(),
            "The screen stopped sending video and couldn't be restarted. Your Combined recording keeps going.".to_string()
        )
    );
    assert_eq!(
        toast("Camera file: Encoder writer could not be reaped", false),
        (
            "Camera file stopped early".to_string(),
            "Videorc couldn't keep encoding this file.".to_string()
        )
    );
    assert_eq!(
        toast("Screen file was missing after Stop.", false),
        (
            "Screen file wasn't saved".to_string(),
            "This file wasn't there when you stopped recording.".to_string()
        )
    );
    let (title, description) = toast("Screen file: something new happened", true);
    assert_eq!(title, "Screen file stopped");
    assert!(!description.contains("something new"), "{description}");
    assert_eq!(
        toast("Camera (Desk) muxer failed: x", true).0,
        "Desk file stopped"
    );
}

fn noise_job(source: &str, status: &str) -> videorc_protocol::NoiseCleanupJob {
    serde_json::from_value(json!({
        "id": format!("cleanup-{source}"), "sourceSessionId": source, "status": status,
        "progressPercent": 40, "preset": "speech-v1",
        "createdAt": "2026-11-01T10:00:00Z", "updatedAt": "2026-11-01T10:00:01Z"
    }))
    .unwrap()
}

/// `library-tab.tsx`'s noise cleanup wiring: the hold, the menu item, the
/// row's button, the bulk lock, and a cloud stream's file-less menu.
#[test]
fn noise_cleanup_holds_file_actions_and_locks_the_row() {
    let sessions = vec![
        session(
            json!({"id": "a", "title": "Alpha", "startedAt": "2026-11-01T10:00:00Z",
            "mp4Path": "/a.mp4"}),
        ),
        session(
            json!({"id": "b", "title": "Beta", "startedAt": "2026-11-02T10:00:00Z",
            "mp4Path": "/b.mp4"}),
        ),
        session(
            json!({"id": "c", "title": "Gamma", "startedAt": "2026-11-03T10:00:00Z",
            "mode": "cloud-stream"}),
        ),
    ];
    let logs = BTreeMap::new();
    let mut ui = LibraryUi::default();
    ui.selection.selected = strings(&["a"]);
    let session_view = IdleStudio(status(RecordingState::Idle, None));
    let jobs = vec![noise_job("a", "processing")];
    let page = library_view(&ViewInput {
        data: DataFacts {
            sessions: &sessions,
            has_more: false,
            loading_more: false,
            loaded: true,
            online: true,
            totals: Some((3, 0)),
            logs: &logs,
        },
        session: &session_view,
        clean_cut: &NoCleanCut,
        ui: &ui,
        free_bytes: None,
        now: chrono::Utc::now(),
        clean_cuts: &[],
        noise_jobs: &jobs,
        noise_premium_locked: Some("Noise cleanup is part of Videorc Premium."),
    });
    let row = |id: &str| page.rows.iter().find(|row| row.id == id).unwrap();
    let item = |id: &str, menu: MenuId| row(id).menu.iter().find(|item| item.id == menu).cloned();

    // Alpha is being cleaned: its file actions wait and say why.
    let alpha = row("a");
    assert!(!alpha.selectable);
    assert!(!alpha.can_delete);
    let delete = item("a", MenuId::Delete).unwrap();
    assert!(delete.disabled);
    assert_eq!(
        delete.reason.as_deref(),
        Some(copy::NOISE_CLEANUP_HOLD_REASON)
    );
    let cleanup = item("a", MenuId::NoiseCleanup).unwrap();
    assert_eq!(cleanup.label, "Cancel cleanup · 40%");
    assert!(!cleanup.disabled);
    assert_eq!(
        alpha.noise.as_ref().unwrap().direct_label.as_deref(),
        Some("Cleaning 40%")
    );
    assert_eq!(page.bulk_hold, Some(copy::NOISE_CLEANUP_HOLD_REASON));

    // Beta is free; Premium is locked, so its item is the upgrade.
    let beta = row("b");
    assert!(beta.selectable);
    let upgrade = item("b", MenuId::NoiseCleanup).unwrap();
    assert_eq!(upgrade.label, "Reduce noise · Premium");
    assert_eq!(upgrade.icon, "lock");
    assert!(!item("b", MenuId::Delete).unwrap().disabled);

    // A cloud stream has no file here: no Play, Reveal, export, duplicate,
    // check or cleanup.
    for hidden in [
        MenuId::Play,
        MenuId::Reveal,
        MenuId::ExportMp4,
        MenuId::Duplicate,
        MenuId::Check,
        MenuId::NoiseCleanup,
    ] {
        assert!(item("c", hidden).is_none(), "{hidden:?}");
    }
    assert!(item("c", MenuId::Rename).is_some());
    assert_eq!(MenuId::parse("noise-cleanup"), Some(MenuId::NoiseCleanup));
}

/// The page with nothing picked: these Clean cut and noise cleanup jobs,
/// under this capture status.
fn hold_page(
    sessions: &[SessionListItem],
    clean_cuts: &[videorc_protocol::CleanCutJob],
    noise_jobs: &[videorc_protocol::NoiseCleanupJob],
    capture: RecordingStatus,
) -> LibraryView {
    let logs = BTreeMap::new();
    let ui = LibraryUi::default();
    let session_view = IdleStudio(capture);
    library_view(&ViewInput {
        data: DataFacts {
            sessions,
            has_more: false,
            loading_more: false,
            loaded: true,
            online: true,
            totals: None,
            logs: &logs,
        },
        session: &session_view,
        clean_cut: &crate::buddy::clean_cut_view::Rules,
        ui: &ui,
        free_bytes: None,
        now: chrono::Utc::now(),
        clean_cuts,
        noise_jobs,
        noise_premium_locked: None,
    })
}

/// W190: a held row's checkbox says the row's own hold, the ⋯ menu's
/// words, with nothing picked (the selection bar's `bulk_hold` is `None`
/// then): noise cleanup, Clean cut, the capture; a free row has none.
#[test]
fn a_held_row_names_its_own_hold_with_nothing_picked() {
    let sessions = vec![
        session(json!({"id": "a", "startedAt": "2026-11-01T10:00:00Z",
            "mp4Path": "/r/a.mp4", "durationMs": 60_000})),
        session(json!({"id": "b", "startedAt": "2026-11-02T10:00:00Z",
            "mp4Path": "/r/b.mp4", "durationMs": 60_000})),
        session(json!({"id": "c", "startedAt": "2026-11-03T10:00:00Z",
            "mp4Path": "/r/c.mp4", "durationMs": 60_000})),
    ];
    let idle = || status(RecordingState::Idle, None);
    let hold = |page: &LibraryView, id: &str| {
        let row = page.rows.iter().find(|row| row.id == id).unwrap();
        (row.selectable, row.hold)
    };

    // Noise cleanup on `a`, Clean cut on `b`, `c` free.
    let page = hold_page(
        &sessions,
        &[clean_cut_job("job-b", "b", "clean", "transcribing")],
        &[noise_job("a", "processing")],
        idle(),
    );
    assert_eq!(page.selected_count, 0);
    assert_eq!(page.bulk_hold, None);
    assert_eq!(
        hold(&page, "a"),
        (false, Some(copy::NOISE_CLEANUP_HOLD_REASON))
    );
    assert_eq!(hold(&page, "b"), (false, Some(copy::CLEAN_CUT_HOLD_REASON)));
    assert_eq!(hold(&page, "c"), (true, None));
    // The ⋯ menu says the same.
    for id in ["a", "b"] {
        assert_eq!(
            menu_item(&page, id, MenuId::Delete)
                .unwrap()
                .reason
                .as_deref(),
            hold(&page, id).1,
            "{id}"
        );
    }

    // A capture runs (another take): every row waits for it.
    let page = hold_page(
        &sessions,
        &[],
        &[],
        status(RecordingState::Recording, Some("live-take")),
    );
    for id in ["a", "b", "c"] {
        assert_eq!(
            hold(&page, id),
            (false, Some(copy::CAPTURE_HOLD_REASON)),
            "{id}"
        );
    }

    // During a capture, a row's own work still names itself first, as
    // its ⋯ menu does.
    let page = hold_page(
        &sessions,
        &[],
        &[noise_job("a", "processing")],
        status(RecordingState::Recording, Some("live-take")),
    );
    assert_eq!(
        hold(&page, "a"),
        (false, Some(copy::NOISE_CLEANUP_HOLD_REASON))
    );
}

// ── W184: the ⋯ menu's Clean cut and noise cleanup (P1341, P1344) ────────

fn clean_cut_job(id: &str, source: &str, mode: &str, state: &str) -> videorc_protocol::CleanCutJob {
    serde_json::from_value(json!({
        "id": id, "sourceSessionId": source, "mode": mode, "state": state,
        "progress": 0.5, "edlRevision": 0,
        "createdAt": "2026-11-01T10:00:00Z", "updatedAt": "2026-11-01T10:00:01Z"
    }))
    .unwrap()
}

/// The page with Clean cut's real rules (`buddy::clean_cut_view::Rules`),
/// these jobs, and noise cleanup locked (`Some(reason)`) or allowed.
fn menu_page(
    sessions: &[SessionListItem],
    clean_cuts: &[videorc_protocol::CleanCutJob],
    noise_locked: Option<&str>,
) -> LibraryView {
    let logs = BTreeMap::new();
    let ui = LibraryUi::default();
    let session_view = IdleStudio(status(RecordingState::Idle, None));
    library_view(&ViewInput {
        data: DataFacts {
            sessions,
            has_more: false,
            loading_more: false,
            loaded: true,
            online: true,
            totals: None,
            logs: &logs,
        },
        session: &session_view,
        clean_cut: &crate::buddy::clean_cut_view::Rules,
        ui: &ui,
        free_bytes: None,
        now: chrono::Utc::now(),
        clean_cuts,
        noise_jobs: &[],
        noise_premium_locked: noise_locked,
    })
}

fn menu_item(page: &LibraryView, row: &str, id: MenuId) -> Option<MenuItem> {
    page.rows
        .iter()
        .find(|r| r.id == row)
        .unwrap()
        .menu
        .iter()
        .find(|item| item.id == id)
        .cloned()
}

/// `library-tab.tsx:1488-1517`: an eligible recording offers "Make a clean
/// cut…"; a recording with a finished cut (its job, or its cut copy) offers
/// "Review clean cut" in that cut's mode; a short take, a cut copy and a
/// streamed-only session offer neither. A cut in flight holds the row's
/// file actions.
#[test]
fn the_menu_offers_clean_cut_on_eligible_rows_and_review_on_finished_cuts() {
    let sessions = vec![
        // Eligible: a finished recording, a minute long, with its MP4.
        session(json!({"id": "a", "startedAt": "2026-11-01T10:00:00Z",
            "mp4Path": "/r/a.mp4", "durationMs": 60_000})),
        // Too short to cut, but it has a cut copy (`e`).
        session(json!({"id": "b", "startedAt": "2026-11-02T10:00:00Z",
            "mp4Path": "/r/b.mp4", "durationMs": 3_000})),
        // Eligible, with a finished Condensed cut.
        session(json!({"id": "c", "startedAt": "2026-11-03T10:00:00Z",
            "mp4Path": "/r/c.mp4", "durationMs": 1_800_000})),
        // Streamed without recording.
        session(json!({"id": "d", "startedAt": "2026-11-04T10:00:00Z",
            "mode": "stream", "mp4Path": "/r/d.mp4", "durationMs": 60_000})),
        // The cut copy of `b`.
        session(json!({"id": "e", "startedAt": "2026-11-05T10:00:00Z",
            "mp4Path": "/r/e.mp4", "durationMs": 60_000,
            "cleanCutOfSessionId": "b", "cleanCutMode": "clean", "sourceTitle": "B"})),
        // Eligible, with a cut in flight.
        session(json!({"id": "f", "startedAt": "2026-11-06T10:00:00Z",
            "mp4Path": "/r/f.mp4", "durationMs": 60_000})),
    ];
    let jobs = vec![
        clean_cut_job("job-c", "c", "condensed", "completed"),
        clean_cut_job("job-f", "f", "clean", "transcribing"),
    ];
    let page = menu_page(&sessions, &jobs, None);
    let row = |id: &str| page.rows.iter().find(|r| r.id == id).unwrap();

    let make = menu_item(&page, "a", MenuId::CleanCut).expect("Make a clean cut…");
    assert_eq!(make.label, "Make a clean cut…");
    assert!(!make.disabled);
    assert!(menu_item(&page, "a", MenuId::ReviewCleanCut).is_none());
    assert_eq!(row("a").clean_cut_review, None);

    assert!(menu_item(&page, "b", MenuId::CleanCut).is_none());
    let review = menu_item(&page, "b", MenuId::ReviewCleanCut).expect("Review clean cut");
    assert_eq!(review.label, "Review clean cut");
    assert!(!review.disabled);
    assert_eq!(
        row("b").clean_cut_review,
        Some(videorc_protocol::CleanCutMode::Clean)
    );

    assert!(menu_item(&page, "c", MenuId::CleanCut).is_some());
    assert!(menu_item(&page, "c", MenuId::ReviewCleanCut).is_some());
    assert_eq!(
        row("c").clean_cut_review,
        Some(videorc_protocol::CleanCutMode::Condensed)
    );

    for neither in ["d", "e"] {
        assert!(
            menu_item(&page, neither, MenuId::CleanCut).is_none(),
            "{neither}"
        );
        assert!(
            menu_item(&page, neither, MenuId::ReviewCleanCut).is_none(),
            "{neither}"
        );
    }

    // The cut in flight: its chip shows and its file actions wait.
    let cutting = row("f");
    assert!(cutting.clean_cut.is_some());
    assert!(!cutting.selectable);
    let delete = menu_item(&page, "f", MenuId::Delete).unwrap();
    assert!(delete.disabled);
    assert_eq!(delete.reason.as_deref(), Some(copy::CLEAN_CUT_HOLD_REASON));

    // Both items open, in the menu's open group, before Markers.
    let labels: Vec<&str> = row("c").menu.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(
        &labels[..4],
        ["Play", "Make a clean cut…", "Review clean cut", "Markers"]
    );
    assert_eq!(MenuId::parse("clean-cut"), Some(MenuId::CleanCut));
    assert_eq!(
        MenuId::parse("review-clean-cut"),
        Some(MenuId::ReviewCleanCut)
    );
}

/// `library-tab.tsx:1530-1541` with the account's gate: a Basic account's
/// item is the Premium upgrade (lock icon, Electron's words); Premium's runs
/// the cleanup (the same action as the row's button). A cleaned copy's item
/// shows its source, with no button on the row.
#[test]
fn the_noise_cleanup_item_follows_the_premium_gate() {
    let sessions = vec![
        session(json!({"id": "a", "startedAt": "2026-11-01T10:00:00Z",
            "mp4Path": "/r/a.mp4", "durationMs": 60_000})),
        session(json!({"id": "a-clean", "startedAt": "2026-11-02T10:00:00Z",
            "mp4Path": "/r/a-clean.mp4", "processingKind": "noise-cleanup",
            "derivedFromSessionId": "a", "sourceTitle": "A"})),
    ];
    let reason = crate::account::entitlements::copy::NOISE_CLEANUP_REASON;

    let basic = menu_page(&sessions, &[], Some(reason));
    let locked = menu_item(&basic, "a", MenuId::NoiseCleanup).unwrap();
    assert_eq!(locked.label, "Reduce noise · Premium");
    assert_eq!(locked.icon, "lock");
    assert!(!locked.disabled);
    let row = basic.rows.iter().find(|r| r.id == "a").unwrap();
    assert_eq!(row.noise_menu, Some(noise::NoiseCleanupAction::Upgrade));
    assert_eq!(row.noise.as_ref().unwrap().detail.as_deref(), Some(reason));

    let premium = menu_page(&sessions, &[], None);
    let start = menu_item(&premium, "a", MenuId::NoiseCleanup).unwrap();
    assert_eq!(start.label, "Reduce noise");
    assert_eq!(start.icon, "waveform-muted");
    assert!(!start.disabled);
    let row = premium.rows.iter().find(|r| r.id == "a").unwrap();
    assert_eq!(row.noise_menu, Some(noise::NoiseCleanupAction::Start));
    assert_eq!(
        row.noise.as_ref().unwrap().direct_action,
        row.noise_menu,
        "the menu runs what the row's button runs"
    );

    let copy_row = premium.rows.iter().find(|r| r.id == "a-clean").unwrap();
    assert!(copy_row.noise.is_none());
    assert_eq!(
        copy_row.noise_menu,
        Some(noise::NoiseCleanupAction::ShowSource)
    );
    assert!(
        !menu_item(&premium, "a-clean", MenuId::NoiseCleanup)
            .unwrap()
            .disabled
    );
}

/// The Library reads Clean cut's jobs (`cleanCut.list`, no parameters) and
/// follows `cleanCut.status`: a stale update never replaces a newer one, and
/// a finished cut reads the list again (its copy is a new row).
#[tokio::test]
async fn the_library_follows_clean_cut_jobs() {
    let (library, fake, _) = library();
    fake.answer(
        CLEAN_CUT_LIST,
        json!([{
            "id": "job-1", "sourceSessionId": "s1", "mode": "clean", "state": "analyzing",
            "progress": 0.4, "edlRevision": 0,
            "createdAt": "2026-11-01T10:00:00Z", "updatedAt": "2026-11-01T10:01:00Z"
        }]),
    );
    library.refresh_clean_cuts().await.unwrap();
    assert!(fake.calls().contains(&"cleanCut.list null".to_string()));
    let jobs = library.data().clean_cuts;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].state, videorc_protocol::CleanCutJobState::Analyzing);

    // An older update is dropped.
    library.on_event(BackendEvent::Untyped {
        event: CLEAN_CUT_STATUS_EVENT.into(),
        payload: json!({
            "id": "job-1", "sourceSessionId": "s1", "mode": "clean", "state": "queued",
            "progress": 0.0, "edlRevision": 0,
            "createdAt": "2026-11-01T10:00:00Z", "updatedAt": "2026-11-01T10:00:30Z"
        }),
    });
    assert_eq!(
        library.data().clean_cuts[0].state,
        videorc_protocol::CleanCutJobState::Analyzing
    );

    // The finished cut lands, and the list is read again.
    library.on_event(BackendEvent::Untyped {
        event: CLEAN_CUT_STATUS_EVENT.into(),
        payload: json!({
            "id": "job-1", "sourceSessionId": "s1", "mode": "clean", "state": "completed",
            "progress": 1.0, "edlRevision": 1, "outputSessionId": "s1-cut",
            "createdAt": "2026-11-01T10:00:00Z", "updatedAt": "2026-11-01T10:05:00Z"
        }),
    });
    assert_eq!(
        library.data().clean_cuts[0].state,
        videorc_protocol::CleanCutJobState::Completed
    );
    for _ in 0..50 {
        if fake
            .calls()
            .iter()
            .any(|call| call.starts_with("sessions.list"))
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        fake.calls()
            .iter()
            .any(|call| call.starts_with("sessions.list"))
    );
    assert!(LIBRARY_EVENTS.contains(&CLEAN_CUT_STATUS_EVENT));
}

/// U18: a take nobody renamed shows its moment once.
#[test]
fn an_automatic_title_is_recognised_and_a_chosen_one_is_kept() {
    assert!(is_automatic_title("Session 2026-12-12 18:49"));
    assert!(is_automatic_title(" Session 2026-12-12 18:49 "));
    assert!(!is_automatic_title("Session with Theo"));
    assert!(!is_automatic_title("Session 2026-12-12"));
    assert!(!is_automatic_title("My take 2026-12-12 18:49"));
    assert!(!is_automatic_title(""));
}

/// U18 review: an automatic name shows its moment once, the rename field
/// starts from the stored name (saving unchanged keeps the automatic one),
/// Open in Stream Manager still gets the start, and search matches what the
/// row says as well as the stored name. The Stream Manager's history gets
/// the stored start and no name for an automatic take.
#[test]
fn an_automatic_name_shows_once_and_renames_and_searches_by_what_is_stored_and_shown() {
    let sessions = vec![
        session(
            json!({"id": "auto", "title": "Session 2026-07-01 12:00", "mp4Path": "/r/a.mp4", "durationMs": 60_000}),
        ),
        session(
            json!({"id": "named", "title": "Weekly Dev Update", "mp4Path": "/r/b.mp4", "durationMs": 60_000}),
        ),
    ];
    let page = hold_page(&sessions, &[], &[], status(RecordingState::Idle, None));
    let row = |id: &str| page.rows.iter().find(|row| row.id == id).unwrap();
    let day = crate::format::day_label("2026-07-01T10:00:00Z");

    let auto = row("auto");
    assert_eq!(auto.title, day);
    assert_eq!(auto.stored_title, "Session 2026-07-01 12:00");
    assert_eq!(auto.started, day);
    assert!(!auto.meta.contains(&day), "the day once: {:?}", auto.meta);
    // The Stream Manager's history: the raw start for its Session cell, and
    // no name beside the start, so the bar says it once.
    assert_eq!(auto.started_at, "2026-07-01T10:00:00Z");
    assert_eq!(auto.history_title, "");

    let named = row("named");
    assert_eq!(named.title, "Weekly Dev Update");
    assert_eq!(named.stored_title, "Weekly Dev Update");
    assert!(named.meta.starts_with(&day));
    assert_eq!(named.started, day);
    assert_eq!(named.history_title, "Weekly Dev Update");

    // Search: the stored name, and the day the row shows.
    let found = |query: &str| ids(&filter_sessions(&sessions, LibraryFilter::All, query));
    assert_eq!(found("session 2026"), ["auto"]);
    let shown_word = day.split_whitespace().next().unwrap().to_string();
    assert!(
        found(&shown_word).contains(&"auto".to_string()),
        "{shown_word}"
    );
    assert_eq!(found("weekly"), ["named"]);
}

/// Bug hunt 2026-12-19 record 3.1: Cloud -> Separate files reads each
/// show and the journal, follows `cloud.iso.import` (a Library event), sends
/// the import with its show, and cancels with the backend's real method.
#[tokio::test]
async fn cloud_separate_files_load_import_follow_and_cancel() {
    let (library, fake, _) = library();
    assert!(LIBRARY_EVENTS.contains(&cloud_iso::IMPORT_EVENT));
    fake.answer(
        cloud_iso::STATUS,
        json!({ "availability": {}, "iso": { "takes": [] } }),
    );
    fake.answer(
        cloud_iso::IMPORTS,
        json!([{ "showId": "sh_1", "takeId": "tk_1", "programRecordingId": "rec_1", "records": [] }]),
    );
    fake.answer(cloud_iso::IMPORT, json!({ "jobId": "job_1" }));
    fake.answer(cloud_iso::CANCEL_IMPORT, json!({ "ok": true }));

    library.load_cloud_iso_shows(&["sh_1".into()], 42).await;
    assert!(library.data().cloud_iso_by_show.contains_key("sh_1"));
    assert_eq!(library.data().cloud_iso_checked_ms, 42);
    library.reconcile_cloud_iso_imports().await;
    assert_eq!(library.data().cloud_iso_journals.len(), 1);

    library
        .start_cloud_iso_import("sh_1", "tk_1", Some("cap-1"))
        .await
        .unwrap();
    let sent: Value = fake
        .calls()
        .iter()
        .find_map(|call| call.strip_prefix("cloud.iso.import "))
        .map(|params| serde_json::from_str(params).unwrap())
        .expect("cloud.iso.import was sent");
    assert_eq!(
        sent,
        json!({ "showId": "sh_1", "takeId": "tk_1", "outputDirectoryCapability": "cap-1" })
    );
    assert_eq!(
        library.data().cloud_iso_imports["tk_1"].job_id.as_deref(),
        Some("job_1")
    );

    library.on_event(BackendEvent::Untyped {
        event: cloud_iso::IMPORT_EVENT.into(),
        payload: json!({
            "jobId": "job_1", "showId": "sh_1", "takeId": "tk_1",
            "entryId": "host/host-microphone/g1", "state": "downloading", "bytes": 5
        }),
    });
    let file = &library.data().cloud_iso_imports["tk_1"].files["host/host-microphone/g1"];
    assert_eq!(file.bytes, Some(5));

    library.cancel_cloud_iso_import("job_1").await.unwrap();
    assert!(
        fake.calls()
            .iter()
            .any(|call| call == "cloud.iso.cancelImport {\"jobId\":\"job_1\"}")
    );
    assert!(
        !fake
            .calls()
            .iter()
            .any(|call| call.starts_with("cloud.iso.import.cancel"))
    );

    // A refused import gives the take its Import back.
    fake.refuse(
        cloud_iso::IMPORT,
        RpcError::new(cloud_iso::IMPORT, "cloud-iso-import-failed", "boom"),
    );
    assert!(
        library
            .start_cloud_iso_import("sh_1", "tk_2", None)
            .await
            .is_err()
    );
    let take = &library.data().cloud_iso_imports["tk_2"];
    assert!(take.failed && !take.starting);
}
