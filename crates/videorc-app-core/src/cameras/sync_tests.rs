use videorc_protocol::cameras::{CameraSyncMiss, CamerasStatus};

use super::super::entries;
use super::*;

const NOW: &str = "2026-12-24T12:14:00.000Z";
const CHECKED: &str = "2026-12-24T12:00:00.000Z";
const SLOW_IPHONE: &str = "iPhone camera is too slow to line up. Videorc holds the other cameras back by 250 ms at most, so your voice may not match after a cut to it.";

fn now_ms() -> i64 {
    chrono::DateTime::parse_from_rfc3339(NOW)
        .unwrap()
        .timestamp_millis()
}

/// Ready cameras by name, each with whether it sends pictures.
fn cameras(all: &[(&str, bool)]) -> Vec<CameraEntry> {
    let cameras: Vec<_> = all
        .iter()
        .map(|(name, running)| {
            json!({
                "cameraId": name, "name": format!("{name} camera"), "main": false,
                "state": if *running { "running" } else { "paused" },
                "ready": true, "onStream": false,
            })
        })
        .collect();
    let status: CamerasStatus =
        serde_json::from_value(json!({ "revision": 1, "cameras": cameras })).unwrap();
    entries(&status, &[])
}

fn three() -> Vec<CameraEntry> {
    cameras(&[("Desk", true), ("Overhead", true), ("iPhone", true)])
}

fn studio(saved: Value) -> StudioSettings {
    let doc = json!({ "cameraSync": saved }).to_string();
    StudioSettings::load(Some(&Value::String(doc)))
}

fn checked(all: &[(&str, i32, i32)]) -> CameraSyncs {
    let saved: serde_json::Map<_, _> = all
        .iter()
        .map(|(id, delay, trim)| {
            let sync = json!({ "delayMs": delay, "checkedAt": CHECKED, "trimMs": trim });
            (id.to_string(), sync)
        })
        .collect();
    CameraSyncs::of(&studio(Value::Object(saved)))
}

fn found(id: &str, delay_ms: i32) -> CameraSyncResult {
    CameraSyncResult {
        camera_id: id.into(),
        delay_ms: Some(delay_ms),
        miss: None,
    }
}

fn missed(id: &str, miss: CameraSyncMiss) -> CameraSyncResult {
    CameraSyncResult {
        camera_id: id.into(),
        delay_ms: None,
        miss: Some(miss),
    }
}

fn needs() -> CheckNeeds {
    CheckNeeds {
        connected: true,
        microphone: Some(CheckMicrophone {
            id: "mic".into(),
            name: "Studio mic".into(),
            allowed: true,
        }),
        ..CheckNeeds::default()
    }
}

fn view(stage: CheckStage, all: &[CameraEntry], syncs: &CameraSyncs) -> CheckView {
    check_view(&stage, &needs(), all, syncs, &[])
}

fn lines(view: &CheckView) -> Vec<&str> {
    let lines = view.cameras.iter();
    lines
        .map(|camera| camera.line.as_deref().unwrap_or(""))
        .collect()
}

fn buttons(view: &CheckView) -> [Option<&'static str>; 2] {
    [&view.secondary, &view.primary].map(|button| button.as_ref().map(|button| button.label))
}

#[test]
fn each_row_says_how_late_its_camera_is_and_how_long_it_waits() {
    let syncs = checked(&[("Desk", 40, 0), ("Overhead", 120, 0), ("iPhone", 410, 0)]);
    let rows = rows(&three(), &syncs, &[], now_ms());
    let words: Vec<_> = rows.iter().map(|row| row.line.as_str()).collect();
    assert_eq!(
        words,
        [
            "40 ms late · held back 80 ms · checked 14 min ago",
            "120 ms late · checked 14 min ago",
            "410 ms late · not lined up · checked 14 min ago",
        ]
    );
    let slow: Vec<_> = rows.iter().map(|row| row.too_slow.as_deref()).collect();
    assert_eq!(slow, [None, None, Some(SLOW_IPHONE)]);
}

#[test]
fn a_camera_nobody_checked_says_so_and_one_alone_shows_nothing() {
    let row = |all: &[CameraEntry], syncs| rows(all, &syncs, &[], now_ms());
    let fresh = row(&three(), CameraSyncs::default());
    assert!(fresh.iter().all(|row| row.line == "Not checked yet"));
    let alone = cameras(&[("Desk", true)]);
    assert!(row(&alone, checked(&[("Desk", 40, 0)])).is_empty());
    // A paused one is still ready.
    let paused = cameras(&[("Desk", true), ("Overhead", false)]);
    assert_eq!(row(&paused, CameraSyncs::default()).len(), 2);
}

#[test]
fn a_trim_shows_in_what_the_camera_waits() {
    let syncs = checked(&[("Desk", 40, 20), ("Overhead", 120, 0)]);
    let all = cameras(&[("Desk", true), ("Overhead", true)]);
    let rows = rows(&all, &syncs, &[], now_ms());
    assert_eq!(rows[0].trim_ms, 20);
    assert!(rows[0].line.starts_with("40 ms late · held back 100 ms · "));
    let written = [20, 0, -20].map(words::signed_ms);
    assert_eq!(written, ["+20 ms", "0 ms", "−20 ms"]);
}

#[test]
fn what_is_saved_reads_back_in_range() {
    let mut studio = studio(json!({
        "a": { "delayMs": 40.4, "checkedAt": CHECKED, "trimMs": 900 },
        "b": { "checkedAt": CHECKED }, "c": 3,
    }));
    let read = |studio: &StudioSettings, id| CameraSyncs::of(studio).get(&[], id);
    let a = read(&studio, "a");
    assert_eq!((a.delay_ms, a.trim_ms), (Some(40), 250));
    assert_eq!(read(&studio, "b"), CameraSync::default());
    assert_eq!(read(&studio, "c"), CameraSync::default());

    // A camera the check missed or couldn't measure keeps its time, and every
    // one its trim.
    let unclear = [missed("a", CameraSyncMiss::Unclear)];
    save_results(&mut studio, &[], &unclear, NOW);
    let a = read(&studio, "a");
    assert_eq!((a.delay_ms, a.trim_ms), (Some(40), 250));
    assert_eq!(a.checked_at.as_deref(), Some(CHECKED));
    let results = [
        found("a", 90),
        missed("d", CameraSyncMiss::Unseen),
        found("e", 10),
    ];
    save_results(&mut studio, &[], &results, NOW);
    let a = read(&studio, "a");
    assert_eq!((a.delay_ms, a.trim_ms), (Some(90), 250));
    assert_eq!(a.checked_at.as_deref(), Some(NOW));
    assert_eq!(read(&studio, "d"), CameraSync::default());
    assert_eq!(read(&studio, "e").delay_ms, Some(10));

    save_trim(&mut studio, &[], "d", -300);
    assert_eq!(read(&studio, "d").trim_ms, -250);
    save_trim(&mut studio, &[], "d", 0);
    // Nothing left to say about it.
    assert!(studio.get(SYNC_KEY).unwrap().get("d").is_none());
}

#[test]
fn a_camera_under_its_other_id_keeps_its_time() {
    let device: Device = serde_json::from_value(json!({
        "id": "camera:new", "alternateId": "camera:old", "name": "Desk camera",
        "kind": "camera", "status": "available",
    }))
    .unwrap();
    let devices = [device];
    let mut studio = studio(json!({ "camera:old": { "delayMs": 40, "checkedAt": CHECKED } }));
    let mut params = json!({ "cameras": [{ "cameraId": "camera:new" }, { "cameraId": "x" }] });
    put_on_ready(&mut params, &studio, &devices);
    assert_eq!(params["cameras"][0]["delayMs"], 40);
    assert_eq!(params["cameras"][0].get("trimMs"), None);
    assert_eq!(params["cameras"][1], json!({ "cameraId": "x" }));

    save_trim(&mut studio, &devices, "camera:new", 30);
    let all = studio.get(SYNC_KEY).unwrap().as_object().unwrap();
    assert_eq!(all.keys().collect::<Vec<_>>(), ["camera:new"]);
    assert_eq!(all["camera:new"]["delayMs"], 40);
}

#[test]
fn the_check_sets_the_microphone_only_while_cameras_are_lined_up() {
    let ready = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
    let syncs = checked(&[("Desk", 40, 0), ("Overhead", 120, 0), ("iPhone", 410, 0)]);
    let microphone = |ids: &[&str]| microphone_ms(&ready(ids), &syncs, &[]);
    assert_eq!(microphone(&["Desk", "Overhead"]), Some(120));
    assert_eq!(microphone(&["Desk", "Overhead", "iPhone"]), Some(120));
    assert_eq!(microphone(&["Desk"]), None);
    assert_eq!(microphone(&["New", "Newer"]), None);
    // The one that was checked can't be lined up with the other.
    assert_eq!(microphone(&["New", "iPhone"]), None);
}

#[test]
fn a_check_that_cannot_start_says_why() {
    let locked = |change: fn(&mut CheckNeeds)| {
        let mut needs = needs();
        change(&mut needs);
        needs.locked()
    };
    assert_eq!(locked(|_| {}), None);
    assert_eq!(
        locked(|needs| needs.recording_or_live = true),
        Some("Locked while you're recording or live.")
    );
    assert_eq!(
        locked(|needs| needs.room_open = true),
        Some("Locked while the room is open.")
    );
    assert_eq!(
        locked(|needs| needs.microphone = None),
        Some("Choose a microphone first.")
    );
    assert_eq!(
        locked(|needs| needs.muted = true),
        Some("Your microphone is muted. Unmute it to check sync.")
    );
    assert_eq!(
        locked(|needs| *needs = CheckNeeds::default()),
        Some("Videorc is reconnecting. Try again in a moment.")
    );
}

#[test]
fn the_dialog_starts_with_what_to_do() {
    let start = view(CheckStage::Start, &three(), &CameraSyncs::default());
    assert_eq!(start.title, "Check camera sync");
    assert_eq!(
        start.text.as_deref(),
        Some(
            "Stand where every camera sees your hands. Then clap three times, about a second apart."
        )
    );
    assert_eq!(
        start.note.as_deref(),
        Some("Videorc listens through Studio mic during the check. Nothing is recorded or sent.")
    );
    assert_eq!(buttons(&start), [Some("Cancel"), Some("Start")]);
    assert_eq!(start.primary.unwrap().disabled, None);

    let one = cameras(&[("Desk", true), ("Overhead", false)]);
    let one = view(CheckStage::Start, &one, &CameraSyncs::default());
    assert_eq!(lines(&one), ["", "No picture, so it's left out"]);
    assert_eq!(
        one.primary.unwrap().disabled,
        Some("At least two cameras need a picture.")
    );
}

#[test]
fn it_counts_the_claps_and_then_measures() {
    let running = |phase, claps| {
        let status = CameraSyncCheckStatus {
            check: 1,
            phase,
            claps,
            ..CameraSyncCheckStatus::default()
        };
        let stage = CheckStage::of(&status, &needs());
        assert!(stage.is_running());
        view(stage, &three(), &CameraSyncs::default())
    };
    let notes = [0, 1, 2, 3].map(|claps| running(CameraSyncPhase::Listening, claps).note.unwrap());
    assert_eq!(
        notes,
        ["Clap 1 of 3", "Clap 2 of 3", "Clap 3 of 3", "Clap 3 of 3"]
    );
    let listening = running(CameraSyncPhase::Listening, 1);
    assert_eq!(listening.title, "Clap three times");
    assert_eq!(buttons(&listening), [Some("Cancel"), None]);
    assert!(running(CameraSyncPhase::Measuring, 3).measuring);
}

#[test]
fn a_finished_check_says_what_each_camera_does_now() {
    // A trim from before, and an older time that no longer counts.
    let before = checked(&[("Desk", 200, 0), ("Overhead", 10, 0)]);
    let results = vec![
        found("Desk", 40),
        found("Overhead", 120),
        found("iPhone", 90),
    ];
    let done = view(CheckStage::Done(results), &three(), &before);
    assert_eq!(done.title, "Your cameras are in sync");
    assert_eq!(
        lines(&done),
        [
            "40 ms late · held back 80 ms",
            "120 ms late",
            "90 ms late · held back 30 ms"
        ]
    );
    assert!(done.alerts.is_empty());
    assert_eq!(buttons(&done), [Some("Check again"), Some("Done")]);
}

#[test]
fn a_camera_that_missed_the_claps_is_named_with_what_to_do() {
    let done = |miss| {
        let results = vec![
            found("Desk", 40),
            missed("Overhead", miss),
            found("iPhone", 90),
        ];
        view(CheckStage::Done(results), &three(), &CameraSyncs::default())
    };
    let unseen = done(CameraSyncMiss::Unseen);
    assert_eq!(unseen.title, "Some cameras missed your claps");
    assert_eq!(lines(&unseen)[1], "Didn't see your claps");
    assert_eq!(
        unseen.alerts,
        [
            "Overhead camera didn't see your claps. Move your hands into its picture and check again. The other cameras are lined up."
        ]
    );
    let unclear = done(CameraSyncMiss::Unclear);
    assert_eq!(unclear.title, "Some cameras couldn't be measured");
    assert_eq!(lines(&unclear)[1], "Couldn't measure your claps");
    assert_eq!(
        unclear.alerts,
        [
            "Videorc couldn't measure your claps with Overhead camera. Clap firmly, about a second apart, away from other sounds and movement, and check again. The other cameras are lined up."
        ]
    );
    for done in [unseen, unclear] {
        assert_eq!(buttons(&done), [Some("Done"), Some("Check again")]);
    }
    // One camera alone is lined up with nothing.
    let results = vec![
        found("Desk", 40),
        missed("Overhead", CameraSyncMiss::Unseen),
        missed("iPhone", CameraSyncMiss::Unseen),
    ];
    let done = view(CheckStage::Done(results), &three(), &CameraSyncs::default());
    assert_eq!(
        done.alerts,
        [
            "Overhead camera and iPhone camera didn't see your claps. Move your hands into their pictures and check again."
        ]
    );
}

#[test]
fn a_camera_too_slow_to_line_up_is_named() {
    let results = vec![
        found("Desk", 40),
        found("Overhead", 120),
        found("iPhone", 410),
    ];
    let done = view(CheckStage::Done(results), &three(), &CameraSyncs::default());
    assert_eq!(done.title, "Some cameras can't be lined up");
    assert_eq!(lines(&done)[2], "410 ms late · not lined up");
    assert_eq!(done.alerts, [SLOW_IPHONE]);
    assert_eq!(buttons(&done), [Some("Check again"), Some("Done")]);
}

#[test]
fn a_failed_check_says_what_happened_and_what_to_try() {
    let failed = |failure, allowed| {
        let status = CameraSyncCheckStatus {
            check: 1,
            phase: CameraSyncPhase::Failed,
            failure: Some(failure),
            ..CameraSyncCheckStatus::default()
        };
        let mut needs = needs();
        needs.microphone.as_mut().unwrap().allowed = allowed;
        let stage = CheckStage::of(&status, &needs);
        let view = view(stage, &three(), &CameraSyncs::default());
        (view.title.clone(), view.alerts.join(" "), buttons(&view))
    };
    let try_again = [Some("Cancel"), Some("Try again")];
    let microphone = || CameraSyncFailure::Microphone { detail: None };
    let cases = [
        (
            failed(CameraSyncFailure::TooFewClaps, true),
            "Couldn't hear three claps",
            "Clap louder or closer to Studio mic, then try again.",
            try_again,
        ),
        (
            failed(CameraSyncFailure::Unseen, true),
            "No camera saw your claps",
            "Move your hands into the cameras' pictures, then try again.",
            try_again,
        ),
        (
            failed(CameraSyncFailure::Unclear, true),
            "Couldn't measure your claps",
            "Clap firmly, about a second apart, away from other sounds and movement, then try again.",
            try_again,
        ),
        (
            failed(microphone(), false),
            "Couldn't use the microphone",
            "Videorc isn't allowed to use the microphone. Allow it in Settings → Permissions.",
            try_again,
        ),
        (
            failed(microphone(), true),
            "Couldn't open Studio mic",
            "Try again. If it keeps happening, export a support bundle from Health.",
            try_again,
        ),
        (
            failed(CameraSyncFailure::SessionStarted, true),
            "The check stopped",
            "A recording or livestream started. Check again when it ends.",
            [None, Some("Close")],
        ),
    ];
    for ((title, text, buttons), expected_title, expected_text, expected_buttons) in cases {
        assert_eq!(
            (title.as_str(), text.as_str()),
            (expected_title, expected_text)
        );
        assert_eq!(buttons, expected_buttons, "{title}");
    }
    let cancelled = failed(CameraSyncFailure::Cancelled, true);
    assert_eq!(cancelled.0, "Check camera sync");
}

#[test]
fn a_refused_start_is_said_in_the_dialog() {
    let refused = CheckStage::refused;
    assert_eq!(
        refused(SYNC_CHECK_BUSY_CODE),
        CheckStage::Failed(CheckFailure::SessionStarted)
    );
    assert_eq!(refused(SYNC_CHECK_TOO_FEW_CAMERAS_CODE), CheckStage::Start);
    assert_eq!(
        refused("not-connected"),
        CheckStage::Failed(CheckFailure::Reconnecting)
    );
}

#[test]
fn the_sent_list_says_what_the_backend_does_to_the_microphone() {
    let sent = |cameras: &[(Option<i32>, i32)]| {
        let cameras: Vec<_> = cameras
            .iter()
            .map(|(delay, trim)| match delay {
                Some(delay) => json!({ "cameraId": "c", "delayMs": delay, "trimMs": trim }),
                None => json!({ "cameraId": "c", "trimMs": trim }),
            })
            .collect();
        microphone_sent(&json!({ "cameras": cameras }))
    };
    assert_eq!(microphone_sent(&json!({})), MicrophoneMove::By(0));
    assert_eq!(sent(&[(Some(120), 0)]), MicrophoneMove::By(0));
    assert_eq!(sent(&[(None, 0), (None, 20)]), MicrophoneMove::By(0));
    assert_eq!(sent(&[(None, -40), (None, 0)]), MicrophoneMove::By(40));
    assert_eq!(sent(&[(None, 20), (None, 40)]), MicrophoneMove::By(-20));
    assert_eq!(
        sent(&[(Some(40), 0), (Some(120), 0)]),
        MicrophoneMove::To(120)
    );
}
