//! The inspector's derivations, case for case with the renderer's tests
//! (`studio-session-view.test.ts`, `live-session-view.test.ts`,
//! `stream-health-attribution.test.ts`, `agents-view.test.ts`,
//! `session-output-video.test.ts`, `format-video.test.ts`,
//! `session-runtime-alert.test.ts`) where they cover what part 6a ports.

use std::time::{Duration, Instant};

use chrono::TimeZone;
use serde_json::json;
use videorc_protocol::{RecordingStatus, VideoPreset};

use super::*;
use crate::notices::{AudioIssue, MICROPHONE_SILENT_CODE, RuntimeActivity};
use crate::studio::health::DIAGNOSTICS_STATS_EVENT;
use crate::studio::remote::ProgramOverlays;
use crate::studio::session::{
    RecordingFailedNotice, SessionActivity, SessionStartFailure, SessionStartFailureKind,
    initial_status,
};
use crate::studio::source_selection::source_off_copy;
use crate::studio::test_support::{
    destination, health, ready_snapshot, set_destinations, set_status,
};
use crate::studio::{Connection, HealthSummary};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 10, 12, 0, 0).unwrap()
}

fn status(state: RecordingState, stream: bool) -> RecordingStatus {
    RecordingStatus {
        state,
        session_id: Some("s1".to_string()),
        stream_url: stream.then(|| "rtmp://127.0.0.1/live".to_string()),
        ..initial_status()
    }
}

fn idle() -> StudioSnapshot {
    ready_snapshot()
}

fn with_status(status: RecordingStatus) -> StudioSnapshot {
    let mut snapshot = ready_snapshot();
    set_status(&mut snapshot, status);
    snapshot
}

fn none() -> StartGates {
    StartGates::default()
}

fn video(width: u32, height: u32, fps: u32) -> VideoSettings {
    VideoSettings {
        preset: VideoPreset::Custom,
        width,
        height,
        fps,
        bitrate_kbps: 6_000,
    }
}

#[test]
fn going_live_needs_an_enabled_destination_that_is_ready() {
    let mut nothing_on = idle();
    set_destinations(&mut nothing_on, vec![destination("a", "Twitch", false)]);
    assert_eq!(
        live_stream_blocked_reason(&nothing_on, &none()).as_deref(),
        Some("Turn on a destination in Destinations before you go live.")
    );
    assert_eq!(
        record_blocked_reason(&nothing_on, &none()),
        None,
        "recording never needs one"
    );
    let mut no_streaming = idle();
    no_streaming.settings.capture.streaming = None;
    assert_eq!(
        live_stream_blocked_reason(&no_streaming, &none()).as_deref(),
        Some("Turn on a destination in Destinations before you go live.")
    );

    let not_ready = StartGates {
        destination_not_ready: true,
        ..none()
    };
    assert_eq!(
        live_stream_blocked_reason(&idle(), &not_ready).as_deref(),
        Some("Finish setting up your destination in Destinations before you go live.")
    );
    assert_eq!(live_stream_blocked_reason(&idle(), &none()), None);
}

#[test]
fn a_start_waits_for_the_engine_a_running_session_and_the_recorder() {
    let ready = idle();
    assert_eq!(record_blocked_reason(&ready, &none()), None);
    assert_eq!(live_stream_blocked_reason(&ready, &none()), None);
    assert_eq!(visible_start_blocked_reason(&ready, &none()), None);
    assert_eq!(blocked_jump(&ready, &none()), None);

    let mut waiting = idle();
    waiting.connection = Connection::Waiting;
    assert_eq!(
        record_blocked_reason(&waiting, &none()).as_deref(),
        Some("Starting Videorc's capture engine…")
    );
    assert_eq!(
        blocked_jump(&waiting, &none()),
        None,
        "no jump while connecting"
    );
    let mut away = idle();
    away.connection = Connection::Disconnected {
        reason: "x".to_string(),
    };
    assert_eq!(
        record_blocked_reason(&away, &none()).as_deref(),
        Some("Videorc is reconnecting. Try again in a moment.")
    );

    let mut checking = idle();
    checking.health = HealthSummary::default();
    assert_eq!(
        record_blocked_reason(&checking, &none()).as_deref(),
        Some("Checking the recorder…")
    );
    assert_eq!(
        visible_start_blocked_reason(&checking, &none()).as_deref(),
        Some("Checking the recorder…")
    );
    assert_eq!(blocked_jump(&checking, &none()), None);

    let mut missing = idle();
    missing.health = health(false);
    assert_eq!(
        record_blocked_reason(&missing, &none()).as_deref(),
        Some("Videorc's recorder isn't available. Export a support bundle from Health.")
    );
    assert_eq!(
        blocked_jump(&missing, &none()),
        Some(BlockedJump {
            label: "Open Health",
            page: PageId::Diagnostics
        }),
        "the recorder is fixed in Health"
    );

    let running = with_status(status(RecordingState::Recording, false));
    assert_eq!(
        record_blocked_reason(&running, &none()).as_deref(),
        Some("A recording or livestream is already running.")
    );
    assert_eq!(
        visible_start_blocked_reason(&running, &none()),
        None,
        "no line while a session runs"
    );
    let mut ring = status(RecordingState::Recording, false);
    ring.replay_only = true;
    assert_eq!(
        record_blocked_reason(&with_status(ring), &none()),
        None,
        "the Clips ring alone leaves Record free"
    );
    let mut pending = idle();
    pending.session.start_pending = true;
    assert_eq!(
        record_blocked_reason(&pending, &none()).as_deref(),
        Some("A recording or livestream is already running.")
    );
    assert_eq!(visible_start_blocked_reason(&pending, &none()), None);
    let mut stopping = idle();
    stopping.session.stop_pending = true;
    assert_eq!(
        record_blocked_reason(&stopping, &none()).as_deref(),
        Some("A recording or livestream is already running.")
    );

    assert_eq!(
        start_blocked_reason_for(
            &ready,
            &none(),
            SessionStartIntent {
                record: false,
                stream: false
            }
        )
        .as_deref(),
        Some("Turn on Save local recording in Output, or go live.")
    );
}

/// W50 (owner, 2026-12-21): camera and screen both off is a voice take.
/// Record records the microphone and needs one; Go Live waits, and the line
/// under the buttons says both, with no jump to Destinations.
#[test]
fn camera_and_screen_off_is_a_voice_take() {
    let mut off = idle();
    off.settings.capture_doc["layout"] = json!({ "layoutPreset": "screen-camera" });
    off.settings.capture_doc["sources"] = json!({ "captureOff": true, "cameraOff": true });
    // No microphone either: nothing to record.
    assert_eq!(
        record_blocked_reason(&off, &none()).as_deref(),
        Some(start_blocked_copy::NOTHING_TO_RECORD)
    );
    assert_eq!(
        live_stream_blocked_reason(&off, &none()).as_deref(),
        Some(start_blocked_copy::VOICE_TAKE_NO_LIVE)
    );
    assert_eq!(blocked_jump(&off, &none()), None);
    // With a microphone, Record records the voice, on every preset.
    for preset in [
        "screen-camera",
        "side-by-side",
        "camera-only",
        "screen-only",
    ] {
        off.settings.capture_doc["layout"] = json!({ "layoutPreset": preset });
        off.settings.capture_doc["sources"] = json!({
            "captureOff": true, "cameraOff": true, "microphoneId": "microphone:1"
        });
        assert_eq!(record_blocked_reason(&off, &none()), None, "{preset}");
        assert_eq!(
            live_stream_blocked_reason(&off, &none()).as_deref(),
            Some(start_blocked_copy::VOICE_TAKE_NO_LIVE),
            "{preset}"
        );
        assert_eq!(
            visible_start_blocked_reason(&off, &none()).as_deref(),
            Some(start_blocked_copy::VOICE_TAKE_NO_LIVE),
            "{preset}"
        );
        assert_eq!(blocked_jump(&off, &none()), None, "{preset}");
    }
    // The test pattern stands in for the screen: not a voice take.
    off.settings.capture_doc["layout"] = json!({ "layoutPreset": "screen-camera" });
    off.settings.capture_doc["sources"] = json!({
        "captureOff": true, "cameraOff": true, "testPattern": true, "microphoneId": "microphone:1"
    });
    assert_ne!(
        live_stream_blocked_reason(&off, &none()).as_deref(),
        Some(start_blocked_copy::VOICE_TAKE_NO_LIVE)
    );
}

/// 0.39.11 on a PC without a camera: nobody ever picked Off there, so Screen
/// set to None kept Record blocked and asked for a screen. No camera in use is
/// a voice take however it came about, on every preset.
#[test]
fn no_camera_and_screen_off_is_a_voice_take_without_picking_off() {
    let mut none_there = idle();
    for sources in [
        // No camera was ever connected.
        json!({ "captureOff": true }),
        json!({ "captureOff": true, "cameraOff": false, "cameraId": "" }),
        // The saved camera is unplugged.
        json!({ "captureOff": true, "wantedCameraId": "camera:1", "wantedCameraName": "Cam" }),
    ] {
        for preset in [
            "screen-camera",
            "side-by-side",
            "camera-only",
            "screen-only",
        ] {
            none_there.settings.capture_doc["layout"] = json!({ "layoutPreset": preset });
            none_there.settings.capture_doc["sources"] = sources.clone();
            assert_eq!(
                record_blocked_reason(&none_there, &none()).as_deref(),
                Some(start_blocked_copy::NOTHING_TO_RECORD),
                "{preset} {sources}"
            );
            none_there.settings.capture_doc["sources"]["microphoneId"] = json!("microphone:1");
            assert_eq!(
                record_blocked_reason(&none_there, &none()),
                None,
                "{preset} {sources}"
            );
            assert_eq!(
                live_stream_blocked_reason(&none_there, &none()).as_deref(),
                Some(start_blocked_copy::VOICE_TAKE_NO_LIVE),
                "{preset} {sources}"
            );
        }
    }
    // Before Screen is set to None, nothing chosen is still not a voice take.
    none_there.settings.capture_doc["sources"] = json!({ "microphoneId": "microphone:1" });
    assert_ne!(
        live_stream_blocked_reason(&none_there, &none()).as_deref(),
        Some(start_blocked_copy::VOICE_TAKE_NO_LIVE)
    );
}

/// W50: Camera off on a layout that shows a screen records the screen, as
/// the Preview shows it; Record and Go Live are both free.
#[test]
fn camera_off_with_a_screen_records_the_screen() {
    let mut off = idle();
    // A chosen screen wins over a stale Off (`usingVisualSources`).
    off.settings.capture_doc["sources"] = json!({
        "captureOff": true, "screenId": "screen:screencapturekit:1", "cameraOff": true
    });
    for preset in ["screen-camera", "side-by-side"] {
        off.settings.capture_doc["layout"] = json!({ "layoutPreset": preset });
        assert_eq!(record_blocked_reason(&off, &none()), None, "{preset}");
        assert_eq!(live_stream_blocked_reason(&off, &none()), None, "{preset}");
    }
    // A camera-only layout would draw nothing: it still says why.
    off.settings.capture_doc["layout"] = json!({ "layoutPreset": "camera-only" });
    assert_eq!(
        record_blocked_reason(&off, &none()).as_deref(),
        Some(source_off_copy::CAMERA)
    );
    // Screen set to None with the camera on still blocks, as before.
    off.settings.capture_doc["layout"] = json!({ "layoutPreset": "screen-camera" });
    off.settings.capture_doc["sources"] = json!({
        "captureOff": true, "cameraId": "camera:1"
    });
    assert_eq!(
        record_blocked_reason(&off, &none()).as_deref(),
        Some(source_off_copy::SCREEN)
    );
}

/// A chosen Windows screen that is unplugged stops a start only where Screen
/// set to None already does: in a scene that shows it. Camera-only takes, voice
/// takes, app scenes and the test pattern need no screen.
#[test]
fn a_missing_windows_screen_blocks_only_a_scene_that_shows_it() {
    const GONE: &str = "Your screen isn't connected. Reconnect it or choose another.";
    let missing = json!({
        "wantedScreenId": "screen:dxgi:monitor:00112233445566778899aabbccddeeff",
        "wantedScreenName": "Acme 27",
        "cameraId": "camera:1",
        "microphoneId": "microphone:1"
    });
    let mut state = idle();
    let mut blocked = |layout: &Value, sources: &Value| {
        state.settings.capture_doc["layout"] = layout.clone();
        state.settings.capture_doc["sources"] = sources.clone();
        [
            record_blocked_reason(&state, &none()),
            live_stream_blocked_reason(&state, &none()),
        ]
    };
    let with = |changes: Value| {
        let mut sources = missing.clone();
        for (key, value) in changes.as_object().unwrap() {
            sources[key] = value.clone();
        }
        sources
    };
    let screen_none = json!({
        "captureOff": true, "cameraId": "camera:1", "microphoneId": "microphone:1"
    });

    let mut shows_screen = 0;
    for layout in [
        json!({ "layoutPreset": "screen-only" }),
        json!({ "layoutPreset": "screen-camera" }),
        json!({ "layoutPreset": "side-by-side" }),
        json!({ "layoutPreset": "camera-only" }),
        json!({ "layoutPreset": "vertical-screen-only" }),
        json!({ "layoutPreset": "vertical-screen-camera" }),
        json!({ "layoutPreset": "vertical-camera-top" }),
        json!({ "layoutPreset": "vertical-camera-bottom" }),
        json!({ "layoutPreset": "vertical-split" }),
        json!({ "layoutPreset": "screen-camera", "arrangementMode": "freeform" }),
    ] {
        let none_blocks = blocked(&layout, &screen_none)[0].is_some();
        shows_screen += usize::from(none_blocks);
        let expected = none_blocks.then(|| GONE.to_string());
        assert_eq!(
            blocked(&layout, &missing),
            [expected.clone(), expected],
            "{layout}"
        );
    }
    assert_eq!(shows_screen, 9, "every one but camera-only");

    let camera_only = json!({ "layoutPreset": "camera-only" });
    let screen_camera = json!({ "layoutPreset": "screen-camera" });
    assert_eq!(blocked(&camera_only, &missing), [None, None]);
    // Voice only: Screen and Camera off, whatever screen was used before.
    let voice = with(json!({ "captureOff": true, "cameraOff": true, "cameraId": "" }));
    for layout in [&screen_camera, &camera_only] {
        assert_eq!(blocked(layout, &voice)[0], None, "{layout}");
    }
    // The test pattern is in the screen's place.
    let pattern = with(json!({ "testPattern": true }));
    assert_eq!(blocked(&screen_camera, &pattern), [None, None]);
}

/// W50 review: Camera off before any screen was chosen is not "Camera off
/// with a screen": nothing would be recorded or streamed, so both starts
/// keep saying why. A window, the test pattern or an app scene fills the
/// screen slot as a screen does.
#[test]
fn camera_off_with_no_screen_chosen_still_blocks() {
    let mut off = idle();
    for preset in ["screen-camera", "side-by-side"] {
        off.settings.capture_doc["layout"] = json!({ "layoutPreset": preset });
        off.settings.capture_doc["sources"] = json!({ "cameraOff": true });
        assert_eq!(
            record_blocked_reason(&off, &none()).as_deref(),
            Some(source_off_copy::CAMERA),
            "{preset}"
        );
        assert_eq!(
            live_stream_blocked_reason(&off, &none()).as_deref(),
            Some(source_off_copy::CAMERA),
            "{preset}"
        );
        for chosen in [
            json!({ "cameraOff": true, "windowId": "window:1" }),
            json!({ "cameraOff": true, "testPattern": true }),
        ] {
            off.settings.capture_doc["sources"] = chosen.clone();
            assert_eq!(
                record_blocked_reason(&off, &none()),
                None,
                "{preset} {chosen}"
            );
            assert_eq!(
                live_stream_blocked_reason(&off, &none()),
                None,
                "{preset} {chosen}"
            );
        }
    }
}

/// W50 review: an app scene on stream whose window is missing keeps its own
/// words; it is never read as a voice take.
#[test]
fn an_app_scene_with_camera_off_is_not_a_voice_take() {
    let mut off = idle();
    off.settings.capture_doc["layout"] = json!({ "layoutPreset": "screen-camera" });
    off.settings.capture_doc["sources"] = json!({
        "captureOff": true, "cameraOff": true, "microphoneId": "microphone:1"
    });
    assert_eq!(record_blocked_reason(&off, &none()), None);
    off.scenes.scenes = vec![SavedScene {
        id: "scene:figma".to_string(),
        name: "Figma".to_string(),
        created_at: String::new(),
        updated_at: String::new(),
        visual: json!({ "sources": { "app": { "bundleId": "com.figma.Desktop", "name": "Figma" } } }),
        audio: None,
        cloud: None,
    }];
    off.scenes.on_stream_id = Some("scene:figma".to_string());
    let reason = record_blocked_reason(&off, &none()).expect("the app scene says why");
    assert!(reason.contains("Figma"), "{reason}");
    assert_ne!(
        live_stream_blocked_reason(&off, &none()).as_deref(),
        Some(start_blocked_copy::VOICE_TAKE_NO_LIVE)
    );
}

/// Nothing past the scene: both lists read, no takeover, no banner.
fn no_overlays() -> ProgramOverlays {
    ProgramOverlays {
        known: true,
        ..ProgramOverlays::default()
    }
}

fn all_off(preset: &str) -> StudioSnapshot {
    let mut off = idle();
    off.settings.capture_doc["layout"] = json!({ "layoutPreset": preset });
    off.settings.capture_doc["sources"] = json!({ "captureOff": true, "cameraOff": true });
    off
}

/// Audit U20: the empty Preview says why only while nothing the layout
/// shows is on, never over a picture and never while a session runs.
#[test]
fn the_empty_preview_says_why_only_when_the_scene_shows_nothing() {
    let clear = no_overlays();
    let mut off = all_off("screen-camera");
    assert_eq!(
        preview_empty_reason(&off, clear).as_deref(),
        Some(start_blocked_copy::NOTHING_TO_RECORD)
    );
    // W50: with a microphone the card says Record saves the voice.
    off.settings.capture_doc["sources"]["microphoneId"] = json!("microphone:1");
    assert_eq!(
        preview_empty_reason(&off, clear).as_deref(),
        Some(start_blocked_copy::VOICE_TAKE_NO_LIVE)
    );
    // The same card on a computer with no camera, where nobody picked Off.
    off.settings.capture_doc["sources"] =
        json!({ "captureOff": true, "microphoneId": "microphone:1" });
    assert_eq!(
        preview_empty_reason(&off, clear).as_deref(),
        Some(start_blocked_copy::VOICE_TAKE_NO_LIVE)
    );
    // Screen only, with Screen set to None and a camera on: nothing to show
    // either.
    off.settings.capture_doc["layout"] = json!({ "layoutPreset": "screen-only" });
    off.settings.capture_doc["sources"] = json!({ "captureOff": true, "cameraId": "camera:1" });
    assert_eq!(
        preview_empty_reason(&off, clear).as_deref(),
        Some(source_off_copy::SCREEN)
    );
    // Camera only, with the camera off.
    off.settings.capture_doc["layout"] = json!({ "layoutPreset": "camera-only" });
    off.settings.capture_doc["sources"] = json!({ "cameraOff": true });
    assert_eq!(
        preview_empty_reason(&off, clear).as_deref(),
        Some(source_off_copy::CAMERA)
    );

    // Screen + camera with a screen still chosen: the camera is off, but
    // the screen is a picture, so the Preview keeps it (and Record records
    // it, W50).
    let mut screen_on = idle();
    screen_on.settings.capture_doc["layout"] = json!({ "layoutPreset": "screen-camera" });
    screen_on.settings.capture_doc["sources"] = json!({
        "captureOff": true, "screenId": "screen:screencapturekit:1", "cameraOff": true
    });
    assert_eq!(record_blocked_reason(&screen_on, &none()), None);
    assert_eq!(preview_empty_reason(&screen_on, clear), None);

    // Nothing turned off: no empty state.
    assert_eq!(preview_empty_reason(&idle(), clear), None);

    // A session running or on its way always shows the program.
    let mut running = with_status(status(RecordingState::Recording, false));
    running.settings.capture_doc["layout"] = json!({ "layoutPreset": "screen-camera" });
    running.settings.capture_doc["sources"] = json!({ "captureOff": true, "cameraOff": true });
    assert_eq!(preview_empty_reason(&running, clear), None);
    let mut starting = all_off("screen-camera");
    starting.session.start_pending = true;
    assert_eq!(preview_empty_reason(&starting, clear), None);

    // The engine away: the startup card speaks, not the empty state.
    let mut away = all_off("screen-camera");
    away.connection = Connection::Waiting;
    assert_eq!(preview_empty_reason(&away, clear), None);
}

/// Review of #3227: with every source off the compositor still draws the
/// scene's background and the banners, so a scene with either shows them,
/// never the card. A takeover covers the scene, and lists not read yet
/// count as drawn.
#[test]
fn the_empty_preview_never_covers_a_background_a_banner_or_a_takeover() {
    let background = json!({ "assetId": "aurora", "fit": "fill" });
    // Background only, as the last commit drew it.
    let mut committed = all_off("screen-camera");
    committed.scenes.working_background = Some(background.clone());
    assert_eq!(preview_empty_reason(&committed, no_overlays()), None);
    // Background only, in the working look.
    let mut working = all_off("screen-camera");
    working.scenes.working_visual = Some(json!({ "background": background.clone() }));
    assert_eq!(preview_empty_reason(&working, no_overlays()), None);
    // Background only, in the capture config.
    let mut config = all_off("screen-camera");
    config.settings.capture_doc["background"] = background;
    assert_eq!(preview_empty_reason(&config, no_overlays()), None);
    // A null background is no background.
    let mut null = all_off("screen-camera");
    null.scenes.working_visual = Some(json!({ "background": null }));
    null.settings.capture_doc["background"] = serde_json::Value::Null;
    assert_eq!(
        preview_empty_reason(&null, no_overlays()).as_deref(),
        Some(start_blocked_copy::NOTHING_TO_RECORD)
    );

    let off = all_off("screen-camera");
    // Banner only.
    let banner = ProgramOverlays {
        banner_shown: true,
        ..no_overlays()
    };
    assert_eq!(preview_empty_reason(&off, banner), None);
    // A takeover on air.
    let takeover = ProgramOverlays {
        takeover_on_air: true,
        ..no_overlays()
    };
    assert_eq!(preview_empty_reason(&off, takeover), None);
    // The lists not read yet (or a read failed): unknown counts as drawn.
    assert_eq!(preview_empty_reason(&off, ProgramOverlays::default()), None);
}

/// Review of #3227 (Neon): the compositor's idle run draws the avatar, the
/// chat box and a highlighted message with Screen and Camera off, so the card
/// stands only when nothing at all draws.
#[test]
fn the_empty_preview_never_covers_the_avatar_the_chat_box_or_a_highlight() {
    let off = all_off("screen-camera");
    assert_eq!(
        preview_empty_reason(&off, no_overlays()).as_deref(),
        Some(start_blocked_copy::NOTHING_TO_RECORD),
        "nothing at all draws"
    );
    for drawn in [
        ProgramOverlays {
            avatar_shown: true,
            ..no_overlays()
        },
        ProgramOverlays {
            chat_box_shown: true,
            ..no_overlays()
        },
        ProgramOverlays {
            highlight_shown: true,
            ..no_overlays()
        },
    ] {
        assert_eq!(preview_empty_reason(&off, drawn), None, "{drawn:?}");
    }
}

#[test]
fn the_gates_block_in_the_renderers_order() {
    let ready = idle();
    let reason = |text: &str| Some(text.to_string());
    // Record: the recording profile, then its compatibility.
    let gates = StartGates {
        recording_profile: reason("7680 × 4320 · 30 fps exceeds the recording limit."),
        record_compatibility: reason("Windows can't encode this."),
        ..none()
    };
    assert_eq!(
        record_blocked_reason(&ready, &gates).as_deref(),
        Some("7680 × 4320 · 30 fps exceeds the recording limit.")
    );
    assert_eq!(
        visible_start_blocked_reason(&ready, &gates).as_deref(),
        Some("7680 × 4320 · 30 fps exceeds the recording limit."),
        "Record's reason first"
    );
    assert_eq!(
        blocked_jump(&ready, &gates),
        None,
        "studioBlocker has no jump for a quality over the plan"
    );
    let gates = StartGates {
        record_compatibility: reason("Windows can't encode this."),
        ..none()
    };
    assert_eq!(
        record_blocked_reason(&ready, &gates).as_deref(),
        Some("Windows can't encode this.")
    );
    assert_eq!(
        live_stream_blocked_reason(&ready, &gates),
        None,
        "each start reads its own compatibility"
    );

    // Go Live (recording too, as the Output page says): the recording
    // profile, the streaming profile, the compatibility, livestreaming,
    // the destination cap, then the destinations.
    let mut records = ready.clone();
    records.settings.capture.record_enabled = true;
    let all = StartGates {
        recording_profile: reason("recording profile"),
        streaming_profile: reason("streaming profile"),
        live_compatibility: reason("live compatibility"),
        livestreaming: reason("Livestreaming requires Videorc Premium."),
        go_live: reason("You can stream to up to 5 destinations at once."),
        destination_not_ready: true,
        stream_split: reason("split"),
        ..none()
    };
    let mut order = Vec::new();
    let mut gates = all.clone();
    while let Some(next) = live_stream_blocked_reason(&records, &gates) {
        order.push(next.clone());
        match next.as_str() {
            "recording profile" => gates.recording_profile = None,
            "streaming profile" => gates.streaming_profile = None,
            "live compatibility" => gates.live_compatibility = None,
            "Livestreaming requires Videorc Premium." => gates.livestreaming = None,
            "You can stream to up to 5 destinations at once." => gates.go_live = None,
            "Finish setting up your destination in Destinations before you go live." => {
                gates.destination_not_ready = false
            }
            "split" => gates.stream_split = None,
            other => panic!("unexpected reason {other}"),
        }
    }
    assert_eq!(
        order,
        [
            "recording profile",
            "streaming profile",
            "live compatibility",
            "Livestreaming requires Videorc Premium.",
            "You can stream to up to 5 destinations at once.",
            "Finish setting up your destination in Destinations before you go live.",
            "split",
        ]
    );
    // Record never reads the livestream's gates.
    let live_only = StartGates {
        recording_profile: None,
        ..all.clone()
    };
    assert_eq!(record_blocked_reason(&ready, &live_only), None);
    // The recorder comes before the topology verdict.
    let mut checking = records.clone();
    checking.health = HealthSummary::default();
    let split = StartGates {
        stream_split: reason("split"),
        ..none()
    };
    assert_eq!(
        live_stream_blocked_reason(&checking, &split).as_deref(),
        Some("Checking the recorder…")
    );
    // The connection and a running session still come first.
    let mut waiting = records;
    waiting.connection = Connection::Waiting;
    assert_eq!(
        live_stream_blocked_reason(&waiting, &all).as_deref(),
        Some("Starting Videorc's capture engine…")
    );
}

// ── The entitlement gates (`StartGates::of_snapshot`) ─────────────────────

/// An account's plan (signed cache, no expiry), Basic's shape, with `edit`
/// laid over it.
fn plan(edit: impl FnOnce(&mut videorc_protocol::EntitlementsSnapshot)) -> StudioSnapshot {
    let mut snapshot = idle();
    let mut entitlements = crate::account::entitlements::default_basic_entitlements();
    entitlements.source = videorc_protocol::EntitlementSource::SignedCache;
    edit(&mut entitlements);
    snapshot.entitlements = Some(entitlements);
    snapshot
}

fn gates_of(snapshot: &StudioSnapshot) -> StartGates {
    StartGates::of_snapshot(snapshot)
}

/// I15 (review 2026-11-28): no plan read yet gates as Basic
/// (`DEFAULT_BASIC_ENTITLEMENTS`, Electron's `entitlements ?? Basic`), never
/// as nothing: what Basic allows starts, and Basic's own caps block.
#[test]
fn no_plan_read_yet_gates_as_basic() {
    let snapshot = idle();
    assert!(snapshot.entitlements.is_none());
    let gates = gates_of(&snapshot);
    assert_eq!(gates.recording_profile, None);
    assert_eq!(gates.streaming_profile, None);
    assert_eq!(gates.livestreaming, None);
    assert_eq!(gates.go_live, None);
    assert_eq!(record_blocked_reason(&snapshot, &gates), None);
    assert_eq!(live_stream_blocked_reason(&snapshot, &gates), None);
}

#[test]
fn the_recording_profile_gate_follows_the_plans_recording_limit() {
    // The saved video is 1080p30; the plan records at most 720p.
    let snapshot = plan(|e| {
        e.limits.recording.max_width = 1280;
        e.limits.recording.max_height = 720;
    });
    let gates = gates_of(&snapshot);
    let reason = gates.recording_profile.clone().expect("a recording gate");
    assert!(reason.contains("exceeds the recording limit"), "{reason}");
    // Record is blocked by it; Go Live too (it records by default, and the
    // streaming profile is its own gate, off here).
    assert_eq!(
        record_blocked_reason(&snapshot, &gates).as_deref(),
        Some(reason.as_str())
    );
    assert_eq!(gates.streaming_profile, None);
}

#[test]
fn the_streaming_profile_gate_follows_the_plans_streaming_limit() {
    // The destinations resolve to a 1080p stream; the plan streams at most 720p.
    let snapshot = plan(|e| {
        e.limits.streaming.max_width = 1280;
        e.limits.streaming.max_height = 720;
    });
    let gates = gates_of(&snapshot);
    let reason = gates.streaming_profile.clone().expect("a streaming gate");
    assert!(reason.contains("exceeds the streaming limit"), "{reason}");
    assert_eq!(
        live_stream_blocked_reason(&snapshot, &gates).as_deref(),
        Some(reason.as_str())
    );
    // Record never streams: it is free.
    assert_eq!(record_blocked_reason(&snapshot, &gates), None);
    assert_eq!(gates.recording_profile, None);
}

/// W284 (review 6374274103): a 9:16 Studio streams its presets upright, and
/// the streaming profile gate lets that through on the default and on a
/// signed plan. Before, the upright 1080x1920 read as "above 1080p" and Go
/// Live was blocked for every 9:16 Studio.
#[test]
fn a_nine_sixteen_studio_passes_the_streaming_profile_gate() {
    let vertical = |mut snapshot: StudioSnapshot| {
        snapshot.settings.capture.video = video(1080, 1920, 30);
        let doc = &mut snapshot.settings.capture_doc;
        doc["layout"] = json!({ "layoutPreset": "vertical-camera-only" });
        doc["video"] = json!({ "preset": "custom", "width": 1080, "height": 1920, "fps": 30, "bitrateKbps": 6000 });
        doc["streaming"]["enabled"] = json!(true);
        doc["streaming"]["defaultOutputPreset"] = json!("stream-youtube-1080p30");
        doc["streaming"]["defaultBitrateKbps"] = json!(10000);
        snapshot
    };
    for snapshot in [vertical(idle()), vertical(plan(|_| {}))] {
        let gates = gates_of(&snapshot);
        assert_eq!(gates.streaming_profile, None, "{gates:?}");
        assert_eq!(gates.recording_profile, None, "{gates:?}");
    }
}

#[test]
fn the_livestreaming_gate_follows_the_plans_capability() {
    let snapshot = plan(|e| {
        for capability in &mut e.capabilities {
            if capability.feature_id == videorc_protocol::FeatureId::Livestreaming {
                capability.state = videorc_protocol::EntitlementState::Disabled;
                capability.reason = Some("Livestreaming is part of Videorc Premium.".to_string());
            }
        }
    });
    let gates = gates_of(&snapshot);
    assert_eq!(
        gates.livestreaming.as_deref(),
        Some("Livestreaming is part of Videorc Premium.")
    );
    // The go-live gate says the same words (livestreaming comes first), and
    // the jump goes to Destinations. Record stays free.
    assert_eq!(gates.go_live, gates.livestreaming);
    assert_eq!(record_blocked_reason(&snapshot, &gates), None);
    assert_eq!(
        live_stream_blocked_reason(&snapshot, &gates).as_deref(),
        Some("Livestreaming is part of Videorc Premium.")
    );
    assert_eq!(
        blocked_jump(&snapshot, &gates),
        Some(BlockedJump {
            label: "Open Destinations",
            page: PageId::Live,
        })
    );
}

#[test]
fn the_go_live_gate_follows_the_destinations_cap() {
    // Six destinations on, each ready; the known plan's cap is five.
    let mut snapshot = plan(|_| {});
    let six: Vec<_> = (0..6)
        .map(|n| destination(&format!("custom-{n}"), "Custom RTMP", true))
        .collect();
    set_destinations(&mut snapshot, six);
    let gates = gates_of(&snapshot);
    assert!(!gates.destination_not_ready);
    assert_eq!(
        gates.go_live.as_deref(),
        Some("You can stream to up to 5 destinations at once.")
    );
    assert_eq!(
        live_stream_blocked_reason(&snapshot, &gates).as_deref(),
        Some("You can stream to up to 5 destinations at once.")
    );
    assert_eq!(
        blocked_jump(&snapshot, &gates),
        Some(BlockedJump {
            label: "Open Destinations",
            page: PageId::Live,
        })
    );
    assert_eq!(record_blocked_reason(&snapshot, &gates), None);
    // A plan that allows six leaves it open.
    snapshot
        .entitlements
        .as_mut()
        .expect("a plan")
        .limits
        .streaming
        .max_destinations = 6;
    assert_eq!(gates_of(&snapshot).go_live, None);
}

/// A snapshot that is over EVERY limit of its plan: six destinations on, a
/// plan with no livestreaming, and recording and streaming limits of 720p
/// under a 1080p30 recording. Whatever the plan's source or expiry, it
/// blocks all of it.
fn over_every_limit(
    edit: impl FnOnce(&mut videorc_protocol::EntitlementsSnapshot),
) -> StudioSnapshot {
    let mut snapshot = plan(|e| {
        e.limits.recording.max_width = 1280;
        e.limits.recording.max_height = 720;
        e.limits.streaming.max_width = 1280;
        e.limits.streaming.max_height = 720;
        for capability in &mut e.capabilities {
            if capability.feature_id == videorc_protocol::FeatureId::Livestreaming {
                capability.state = videorc_protocol::EntitlementState::Disabled;
                capability.reason = Some("Livestreaming is part of Videorc Premium.".to_string());
            }
        }
        edit(e);
    });
    let six: Vec<_> = (0..6)
        .map(|n| destination(&format!("custom-{n}"), "Custom RTMP", true))
        .collect();
    set_destinations(&mut snapshot, six);
    snapshot
}

/// Every gate of [`over_every_limit`] blocks, in the plan's own words.
fn blocks_all_of_it(snapshot: &StudioSnapshot) {
    let gates = gates_of(snapshot);
    assert!(gates.recording_profile.is_some(), "{gates:?}");
    assert!(gates.streaming_profile.is_some(), "{gates:?}");
    assert_eq!(
        gates.livestreaming.as_deref(),
        Some("Livestreaming is part of Videorc Premium.")
    );
    assert_eq!(gates.go_live, gates.livestreaming);
    assert_eq!(
        record_blocked_reason(snapshot, &gates),
        gates.recording_profile
    );
    assert!(live_stream_blocked_reason(snapshot, &gates).is_some());
}

#[test]
fn an_accounts_plan_over_its_limits_blocks() {
    blocks_all_of_it(&over_every_limit(|_| {}));
    // An expiry still ahead, and a developer build's override, the same.
    blocks_all_of_it(&over_every_limit(|e| {
        e.expires_at = Some("2026-11-11T00:00:00Z".to_string());
    }));
    blocks_all_of_it(&over_every_limit(|e| {
        e.source = videorc_protocol::EntitlementSource::EnvOverride;
    }));
}

/// I15: no plan loaded gates as Basic: Basic's destination cap (five) blocks
/// a sixth, the tight limits of a plan that isn't held don't.
#[test]
fn a_plan_not_loaded_yet_gates_as_basic() {
    let mut snapshot = over_every_limit(|_| {});
    snapshot.entitlements = None;
    let gates = gates_of(&snapshot);
    assert_eq!(gates.recording_profile, None, "Basic records 1080p30");
    assert_eq!(gates.livestreaming, None, "Basic livestreams");
    assert_eq!(
        gates.go_live.as_deref(),
        Some("You can stream to up to 5 destinations at once.")
    );
    assert_eq!(record_blocked_reason(&snapshot, &gates), None);
    assert_eq!(
        live_stream_blocked_reason(&snapshot, &gates).as_deref(),
        Some("You can stream to up to 5 destinations at once.")
    );
}

/// I15: signed out, offline, or with a token that expired, the backend
/// answers its local default; that plan applies its own limits, as Electron
/// applies `studio.entitlements` whatever its source.
#[test]
fn a_signed_out_or_unreachable_clouds_plan_applies_its_own_limits() {
    blocks_all_of_it(&over_every_limit(|e| {
        e.source = videorc_protocol::EntitlementSource::LocalDefault;
    }));
    // The real local default: Basic's cap blocks a sixth destination.
    let mut basic = idle();
    basic.entitlements = Some(crate::account::entitlements::default_basic_entitlements());
    let six: Vec<_> = (0..6)
        .map(|n| destination(&format!("custom-{n}"), "Custom RTMP", true))
        .collect();
    set_destinations(&mut basic, six);
    let gates = gates_of(&basic);
    assert_eq!(
        gates.go_live.as_deref(),
        Some("You can stream to up to 5 destinations at once.")
    );
    assert_eq!(record_blocked_reason(&basic, &gates), None);
}

/// I15: a plan past its `expiresAt` (or with one that can't be read) is
/// still the plan the Studio holds; Electron never reads the expiry.
#[test]
fn a_stale_plan_applies_its_own_limits() {
    blocks_all_of_it(&over_every_limit(|e| {
        e.expires_at = Some("2026-11-09T12:00:00Z".to_string());
    }));
    blocks_all_of_it(&over_every_limit(|e| {
        e.expires_at = Some("2000-01-01T00:00:00Z".to_string());
    }));
    blocks_all_of_it(&over_every_limit(|e| {
        e.expires_at = Some("next tuesday".to_string());
    }));
}

/// A destination on with no key: on, but not ready to start.
fn keyless(id: &str) -> videorc_protocol::streaming::StreamTargetSettings {
    let mut target = destination(id, "Custom RTMP", true);
    target.stream_key.clear();
    target.stream_key_present = false;
    target
}

/// `protocol-fixtures/stream-target-start-ready.json`: `isStreamTargetStartReady`
/// for every destination kind, the same cases the desktop's
/// `lib/stream-target-start-ready.test.ts` runs through the TypeScript.
fn start_ready_cases() -> Vec<(String, String, bool, serde_json::Value)> {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../protocol-fixtures/stream-target-start-ready.json"
    ))
    .expect("the start-ready fixture");
    let base = fixture["base"].clone();
    fixture["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .map(|case| {
            let mut target = base.clone();
            for (key, value) in case["target"].as_object().expect("target") {
                target[key] = value.clone();
            }
            (
                case["kind"].as_str().expect("kind").to_string(),
                case["name"].as_str().expect("name").to_string(),
                case["ready"].as_bool().expect("ready"),
                target,
            )
        })
        .collect()
}

#[test]
fn start_ready_answers_as_electron_for_every_destination_kind() {
    let cases = start_ready_cases();
    assert!(cases.len() >= 20, "the fixture lost cases");
    for (kind, name, ready, target) in &cases {
        let parsed: crate::livestream::targets::Target =
            serde_json::from_value(target.clone()).expect("a target");
        assert_eq!(
            crate::livestream::lifecycle::start_ready(&parsed),
            *ready,
            "{kind}: {name}"
        );
    }
}

#[test]
fn the_transport_gate_answers_as_electron_for_every_destination_kind() {
    // Through the whole chain the app uses: the typed settings in the
    // snapshot, to JSON, to the gate (`StartGates::of_snapshot`).
    for (kind, name, ready, target) in start_ready_cases() {
        let typed: videorc_protocol::streaming::StreamTargetSettings =
            serde_json::from_value(target).expect("a typed stream target");
        let mut snapshot = idle();
        set_destinations(&mut snapshot, vec![typed]);
        let gates = StartGates::of_snapshot(&snapshot);
        assert_eq!(gates.destination_not_ready, !ready, "{kind}: {name}");
        assert_eq!(
            live_stream_blocked_reason(&snapshot, &gates).as_deref(),
            (!ready).then_some(start_blocked_copy::DESTINATION_SETUP),
            "{kind}: {name}"
        );
    }
}

#[test]
fn a_destination_on_but_not_ready_blocks_go_live_with_the_finish_setup_reason() {
    // The app fills the gate from the saved settings (`StartGates::of_snapshot`).
    let mut snapshot = idle();
    set_destinations(&mut snapshot, vec![keyless("custom")]);
    let gates = StartGates::of_snapshot(&snapshot);
    assert!(gates.destination_not_ready);
    assert_eq!(
        live_stream_blocked_reason(&snapshot, &gates).as_deref(),
        Some(start_blocked_copy::DESTINATION_SETUP)
    );
    // Record is free: Record never needs a destination.
    assert_eq!(record_blocked_reason(&snapshot, &gates), None);
    assert_eq!(
        blocked_jump(&snapshot, &gates),
        Some(BlockedJump {
            label: "Open Destinations",
            page: PageId::Live,
        })
    );
    // One ready destination beside the unfinished one still blocks (every
    // destination on must be ready).
    set_destinations(
        &mut snapshot,
        vec![destination("custom", "Custom RTMP", true), keyless("other")],
    );
    assert!(StartGates::of_snapshot(&snapshot).destination_not_ready);
}

#[test]
fn ready_and_absent_destinations_leave_the_gate_off() {
    let ready = idle();
    assert!(!StartGates::of_snapshot(&ready).destination_not_ready);
    assert_eq!(
        live_stream_blocked_reason(&ready, &StartGates::of_snapshot(&ready)),
        None
    );
    // None on: "no destination" is its own reason, not "finish setting up".
    let mut none_on = idle();
    set_destinations(
        &mut none_on,
        vec![destination("custom", "Custom RTMP", false)],
    );
    let gates = StartGates::of_snapshot(&none_on);
    assert!(!gates.destination_not_ready);
    assert_eq!(
        live_stream_blocked_reason(&none_on, &gates).as_deref(),
        Some(start_blocked_copy::NO_DESTINATION)
    );
    // An unfinished destination that is OFF does not block.
    let mut off = idle();
    set_destinations(
        &mut off,
        vec![destination("custom", "Custom RTMP", true), {
            let mut target = keyless("other");
            target.enabled = false;
            target
        }],
    );
    assert!(!StartGates::of_snapshot(&off).destination_not_ready);
}

#[test]
fn a_blocked_go_live_jumps_to_destinations() {
    let cap = StartGates {
        go_live: Some("You can stream to up to 5 destinations at once.".to_string()),
        ..none()
    };
    let destinations = Some(BlockedJump {
        label: "Open Destinations",
        page: PageId::Live,
    });
    assert_eq!(blocked_jump(&idle(), &cap), destinations);
    let not_ready = StartGates {
        destination_not_ready: true,
        ..none()
    };
    assert_eq!(blocked_jump(&idle(), &not_ready), destinations);
    let mut nothing_on = idle();
    set_destinations(&mut nothing_on, Vec::new());
    assert_eq!(blocked_jump(&nothing_on, &none()), destinations);
    // Record blocked by anything but the recorder: no jump at all.
    let mut pending = idle();
    pending.session.start_pending = true;
    assert_eq!(blocked_jump(&pending, &cap), None);
}

#[test]
fn video_quality_reads_one_way() {
    assert_eq!(format_video_quality(1920, 1080, 30), "1080p · 30 fps");
    assert_eq!(format_video_quality(1280, 720, 60), "720p · 60 fps");
    assert_eq!(format_video_quality(3840, 2160, 30), "4K · 30 fps");
    assert_eq!(format_video_quality(2560, 1440, 30), "1440p · 30 fps");
    assert_eq!(
        format_video_quality(1080, 1920, 30),
        "1080 × 1920 · 30 fps",
        "portrait keeps both sides"
    );
}

#[test]
fn the_output_row_says_what_the_session_encodes_on_air() {
    let mut snapshot = idle();
    snapshot.settings.capture.video = video(3840, 2160, 30);
    let off_air = LiveOutput {
        shared_fallback: Some(video(1920, 1080, 30)),
        stream_video: Some(video(1280, 720, 30)),
    };
    assert_eq!(
        session_output_summary(&snapshot, false, &off_air),
        "4K · 30 fps",
        "off air: the saved recording quality"
    );
    snapshot.settings.capture.record_enabled = true;
    assert_eq!(
        session_output_summary(&snapshot, true, &off_air),
        "1080p · 30 fps · matches the stream"
    );
    assert_eq!(
        session_output_summary(&snapshot, true, &LiveOutput::default()),
        "4K · 30 fps",
        "a separate recording encode keeps the saved quality"
    );
    snapshot.settings.capture.record_enabled = false;
    assert_eq!(
        session_output_summary(&snapshot, true, &off_air),
        "1080p · 30 fps",
        "stream only: the shared fallback first"
    );
    let stream_only = LiveOutput {
        shared_fallback: None,
        stream_video: Some(video(1280, 720, 60)),
    };
    assert_eq!(
        session_output_summary(&snapshot, true, &stream_only),
        "720p · 60 fps"
    );
    assert_eq!(
        session_output_summary(&snapshot, true, &LiveOutput::default()),
        "4K · 30 fps"
    );
}

#[test]
fn the_livestream_row_names_the_destination_or_counts_them() {
    assert_eq!(streaming_summary(&[]), "No destinations");
    assert_eq!(
        streaming_summary(&[
            json!({"enabled": true, "label": "Custom RTMP", "platform": "custom"})
        ]),
        "Custom RTMP"
    );
    assert_eq!(
        streaming_summary(&[json!({"enabled": true, "label": "", "platform": "custom"})]),
        "custom"
    );
    assert_eq!(
        streaming_summary(&[
            json!({"enabled": true, "label": "Twitch"}),
            json!({"enabled": true, "label": "YouTube"}),
            json!({"enabled": false, "label": "Kick"}),
        ]),
        "2 destinations"
    );
    // A card the wire type wouldn't take still counts, as the renderer's.
    assert_eq!(
        streaming_summary(&[
            json!({"enabled": true, "label": "YouTube", "platform": "youtube", "odd": 1}),
            json!({"enabled": true, "label": "", "platform": "twitch"}),
            json!({"enabled": true, "platform": "kick"}),
        ]),
        "3 destinations"
    );
}

#[test]
fn the_destinations_are_quiet_when_fine_and_specific_when_not() {
    assert_eq!(live_destinations_view(&[], None), None);
    assert_eq!(
        live_destinations_view(
            &[json!({"targetId": "a", "label": "X", "state": "not-configured"})],
            None
        ),
        None,
        "a skipped destination isn't counted"
    );
    let quiet = live_destinations_view(
        &[
            json!({"targetId": "a", "label": "Twitch", "state": "live"}),
            json!({"targetId": "b", "label": "YouTube", "state": "live"}),
        ],
        None,
    )
    .unwrap();
    assert_eq!(quiet.summary, "2 of 2 on air");
    assert!(quiet.quiet && quiet.problems.is_empty());
    let trouble = live_destinations_view(
        &[
            json!({"targetId": "a", "label": "Twitch", "state": "live"}),
            json!({"targetId": "b", "label": "YouTube", "state": "stopped"}),
            json!({"targetId": "c", "label": "Kick", "state": "reconnecting"}),
            json!({"targetId": "d", "label": "X", "state": "warning"}),
        ],
        None,
    )
    .unwrap();
    assert_eq!(trouble.summary, "1 of 4 on air");
    assert!(!trouble.quiet);
    let words: Vec<(&str, &str, &str)> = trouble
        .problems
        .iter()
        .map(|p| (p.label.as_str(), p.word.as_str(), p.tone))
        .collect();
    assert_eq!(
        words,
        [
            ("YouTube", "Ended", "error"),
            ("Kick", "Reconnecting…", "warn"),
            ("X", "Not receiving", "warn"),
        ]
    );
    assert_eq!(destination_state_label("failed"), "Failed");
    assert_eq!(destination_state_label("odd-state"), "Odd state");
}

fn cloud(phase: &str) -> CloudShow {
    CloudShow {
        phase: phase.to_string(),
        phase_label: format!("Cloud {phase}"),
        hold_countdown: None,
    }
}

#[test]
fn through_the_cloud_the_feed_legs_fold_into_one_row() {
    let targets = [
        json!({"targetId": "videorc-cloud-1", "label": "Feed", "state": "reconnecting"}),
        json!({"targetId": "twitch", "label": "Twitch", "state": "live"}),
    ];
    // Without the cloud the feed leg is a destination like any other.
    let plain = live_destinations_view(&targets, None).unwrap();
    assert_eq!(plain.summary, "1 of 2 on air");
    // Through the cloud: the runner's legs count, the show is on air.
    let live = live_destinations_view(&targets, Some(&cloud("live"))).unwrap();
    assert_eq!(live.summary, "1 of 1 on air");
    assert!(live.quiet);
    // A hold: one Videorc Cloud row first, named by the feed leg.
    let hold = live_destinations_view(&targets, Some(&cloud("hold"))).unwrap();
    assert_eq!(
        hold.problems,
        [DestinationProblem {
            target_id: "videorc-cloud-1".to_string(),
            label: "Videorc Cloud".to_string(),
            word: "Be right back".to_string(),
            tone: "warn",
        }]
    );
    let failed = live_destinations_view(&targets[1..], Some(&cloud("failed"))).unwrap();
    assert_eq!(
        (
            failed.problems[0].target_id.as_str(),
            failed.problems[0].word.as_str(),
            failed.problems[0].tone
        ),
        ("videorc-cloud", "Cloud failed", "error")
    );
    let resuming = live_destinations_view(&targets, Some(&cloud("resuming"))).unwrap();
    assert_eq!(resuming.problems[0].tone, "warn");
}

#[test]
fn the_stream_fact_says_a_watchdog_alert_then_the_cloud_then_the_stage() {
    let healthy = StreamHealthAttribution::Healthy;
    assert_eq!(
        stream_health_fact(healthy, None, None),
        ("Healthy".to_string(), "good")
    );
    assert_eq!(
        stream_health_fact(StreamHealthAttribution::Unknown, None, None),
        ("Checking…".to_string(), "neutral")
    );
    let mut hold = cloud("hold");
    assert_eq!(
        stream_health_fact(healthy, Some(&hold), None),
        ("Be right back".to_string(), "warn")
    );
    hold.hold_countdown = Some("28 min".to_string());
    assert_eq!(
        stream_health_fact(healthy, Some(&hold), None),
        ("Be right back · 28 min left".to_string(), "warn")
    );
    assert_eq!(
        stream_health_fact(healthy, Some(&cloud("resuming")), None),
        ("Cloud resuming".to_string(), "warn")
    );
    assert_eq!(
        stream_health_fact(healthy, Some(&cloud("live")), None),
        ("Healthy".to_string(), "good"),
        "a show simply on air lets the stages speak"
    );
    assert_eq!(
        stream_health_fact(healthy, Some(&hold), Some("Microphone silent")),
        ("Microphone silent".to_string(), "warn"),
        "plan 223 A5: the top alert outranks every stage"
    );
}

#[test]
fn the_stream_fact_names_the_earliest_failing_stage() {
    let none = RecentDrops::default();
    let healthy = json!({"bottleneck": "none", "captureFps": 30.0, "targetFps": 30.0});
    let classify = |stats: &Value, targets: &[Value], drops: RecentDrops| {
        classify_stream_health(stats, None, targets, drops, now())
    };
    assert_eq!(
        classify(&healthy, &[], none),
        StreamHealthAttribution::Healthy
    );
    assert_eq!(
        classify(&json!({}), &[], none),
        StreamHealthAttribution::Unknown,
        "nothing measured is no verdict"
    );
    assert_eq!(
        classify(
            &json!({"bottleneck": "none", "deviceDisconnected": true}),
            &[],
            none
        ),
        StreamHealthAttribution::Device
    );
    assert_eq!(
        classify(
            &json!({"bottleneck": "none", "micCaptureCoverage": 0.5}),
            &[],
            none
        ),
        StreamHealthAttribution::Audio
    );
    assert_eq!(
        classify(
            &json!({"bottleneck": "capture", "streamDelivery": {"degraded": true}}),
            &[],
            none
        ),
        StreamHealthAttribution::Choppy,
        "the backend's verdict on what the stream sends ranks above capture"
    );
    assert_eq!(
        classify(
            &json!({"bottleneck": "none", "streamDelivery": {"bitrateKbps": 3000, "chosenBitrateKbps": 6000}}),
            &[],
            none
        ),
        StreamHealthAttribution::Uplink
    );
    let recent_overflow =
        json!({"state": "live", "uplinkOverflows": 2, "uplinkOverflowAt": "2026-11-10T11:59:30Z"});
    let old_overflow =
        json!({"state": "live", "uplinkOverflows": 2, "uplinkOverflowAt": "2026-11-10T11:58:00Z"});
    assert_eq!(
        classify(&healthy, &[recent_overflow], none),
        StreamHealthAttribution::Uplink
    );
    assert_eq!(
        classify(&healthy, &[old_overflow], none),
        StreamHealthAttribution::Healthy,
        "an overflow older than a minute is over"
    );
    assert_eq!(
        classify(
            &json!({"bottleneck": "none", "captureFps": 20.0, "targetFps": 30.0}),
            &[],
            none
        ),
        StreamHealthAttribution::Capture
    );
    assert_eq!(
        classify(
            &json!({"bottleneck": "none", "captureFps": 30.0, "renderFps": 20.0, "targetFps": 30.0}),
            &[],
            none
        ),
        StreamHealthAttribution::Render
    );
    assert_eq!(
        classify(
            &healthy,
            &[],
            RecentDrops {
                encoder: true,
                ..none
            }
        ),
        StreamHealthAttribution::Encoder
    );
    assert_eq!(
        classify(
            &json!({"bottleneck": "none", "captureFps": 30.0, "encoderBridgeRequestedVideoOutput": "hevc", "encoderBridgeEffectiveVideoOutput": "h264", "encoderBridgeEncodedOutputFallbackReason": "no hevc"}),
            &[],
            none
        ),
        StreamHealthAttribution::Fallback
    );
    assert_eq!(
        classify(
            &healthy,
            &[json!({"state": "live", "message": "Reconnected after a drop"})],
            none
        ),
        StreamHealthAttribution::Network
    );
    assert_eq!(
        classify(
            &healthy,
            &[json!({"state": "live", "message": "Disconnected"})],
            none
        ),
        StreamHealthAttribution::Healthy,
        "a word that only contains reconnect's letters is no reconnect"
    );
    assert_eq!(
        classify(
            &healthy,
            &[],
            RecentDrops {
                preview: true,
                ..none
            }
        ),
        StreamHealthAttribution::Preview
    );
    assert_eq!(
        stream_health_fact(StreamHealthAttribution::Uplink, None, None),
        ("Connection too slow".to_string(), "warn")
    );
    // Another session's stream health is no evidence.
    assert_eq!(
        classify_stream_health(
            &json!({"bottleneck": "none", "sessionId": "s2"}),
            Some(&json!({"sessionId": "s1", "fps": 30.0})),
            &[],
            none,
            now()
        ),
        StreamHealthAttribution::Unknown
    );
    assert!(mentions_reconnect("RECONNECTING to the server"));
    assert!(!mentions_reconnect("reconnection"));
}

#[test]
fn the_drop_window_names_each_stage_for_ten_seconds() {
    let mut telemetry = HealthTelemetry::default();
    let start = Instant::now();
    let stats = |mic: f64, encoder: f64| json!({"sessionId": "s1", "micDroppedFrames": mic, "droppedFrames": encoder, "previewDroppedFrames": 0});
    telemetry.apply(DIAGNOSTICS_STATS_EVENT, stats(0.0, 5.0), start);
    assert_eq!(
        telemetry.recent_drops(start),
        RecentDrops::default(),
        "a first sample is the baseline"
    );
    let later = start + Duration::from_secs(1);
    telemetry.apply(DIAGNOSTICS_STATS_EVENT, stats(2.0, 5.0), later);
    let drops = telemetry.recent_drops(later);
    assert!(drops.audio && !drops.encoder && !drops.capture && !drops.preview);
    assert!(
        !telemetry
            .recent_drops(later + Duration::from_secs(11))
            .audio
    );
}

#[test]
fn the_camera_notice_is_the_running_session_s_own() {
    let mut running = with_status(status(RecordingState::Recording, false));
    running.session.status.message = Some("Camera shared".to_string());
    let shared = json!({"sessionId": "s1", "duplicateCaptureSources": ["camera:abc"]});
    assert_eq!(
        camera_capture_notice(&running, Some(&shared)).as_deref(),
        Some("Camera shared")
    );
    assert_eq!(
        camera_capture_notice(
            &running,
            Some(&json!({"sessionId": "s2", "duplicateCaptureSources": ["camera:abc"]}))
        ),
        None,
        "another session's stats"
    );
    assert_eq!(
        camera_capture_notice(
            &running,
            Some(&json!({"sessionId": "s1", "duplicateCaptureSources": ["screen:1"]}))
        ),
        None
    );
    running.session.status.state = RecordingState::Streaming;
    assert_eq!(
        camera_capture_notice(&running, Some(&shared)).as_deref(),
        Some(copy::CAMERA_SHARED_LIVE)
    );
    running.session.status.replay_only = true;
    assert_eq!(
        camera_capture_notice(&running, Some(&shared)).as_deref(),
        Some(copy::CAMERA_SHARED_CLIPS)
    );
    assert_eq!(camera_capture_notice(&idle(), Some(&shared)), None);
}

#[test]
fn the_agents_line_counts_the_connected_ones_while_agents_are_on() {
    let status = |enabled: bool, connected: &[bool]| {
        json!({
            "enabled": enabled,
            "agents": connected.iter().enumerate().map(|(i, c)| json!({"name": format!("Agent {i}"), "connected": c})).collect::<Vec<_>>()
        })
    };
    assert_eq!(AgentsState::read(&status(true, &[])).session_line(), None);
    assert_eq!(
        AgentsState::read(&status(true, &[false, true])).session_line(),
        Some("Agent 1 connected".to_string())
    );
    assert_eq!(
        AgentsState::read(&status(true, &[true, true, false])).session_line(),
        Some("2 agents connected".to_string())
    );
    assert_eq!(
        AgentsState::read(&status(false, &[true])).session_line(),
        None,
        "Agents off: nobody is connected"
    );
}

#[test]
fn the_runtime_alert_puts_the_failure_before_the_microphone() {
    let mut failed = idle();
    failed.session.notice = Some(RecordingFailedNotice {
        activity: SessionActivity::Recording,
        message: "The encoder stopped.".to_string(),
        session_id: Some("s1".to_string()),
        output_path: Some("/tmp/a.mkv".to_string()),
        at: Instant::now(),
        ended_by_windows: false,
    });
    failed.session.microphone_notice = Some(microphone_notice(MicrophonePhase::Active, &[]));
    let alert = runtime_alert(&failed).unwrap();
    assert_eq!(alert.title, "Recording stopped unexpectedly");
    assert!(alert.failed && alert.open_library && !alert.open_audio);
    assert_eq!(alert.reveal_session_id.as_deref(), Some("s1"));
    assert_eq!(alert.reveal_path.as_deref(), Some("/tmp/a.mkv"));
    // Show in Finder needs the file, not the session id
    // (`session-runtime-alert.tsx:64`: `savedFile && notice.outputPath`).
    failed.session.notice.as_mut().unwrap().session_id = None;
    assert_eq!(
        runtime_alert(&failed).unwrap().reveal_path.as_deref(),
        Some("/tmp/a.mkv")
    );
    failed.session.notice.as_mut().unwrap().output_path = None;
    let no_file = runtime_alert(&failed).unwrap();
    assert_eq!(
        no_file.reveal_session_id, None,
        "no file path, nothing to show in Finder"
    );
    assert_eq!(no_file.reveal_path, None);
    failed.session.notice.as_mut().unwrap().output_path = Some("/tmp/a.mkv".to_string());
    failed.session.notice.as_mut().unwrap().activity = SessionActivity::LiveStream;
    let live = runtime_alert(&failed).unwrap();
    assert_eq!(live.title, "Livestream stopped unexpectedly");
    assert_eq!(live.reveal_session_id, None, "a stream alone saved no file");
    assert_eq!(live.reveal_path, None, "a stream alone saved no file");
    assert!(!live.open_library);
    assert_eq!(runtime_alert(&idle()), None);
}

fn microphone_notice(phase: MicrophonePhase, codes: &[&str]) -> MicrophoneNotice {
    MicrophoneNotice {
        audio_issues: codes
            .iter()
            .map(|code| AudioIssue {
                code: code.to_string(),
                message: "The microphone stopped.".to_string(),
            })
            .collect(),
        activity: RuntimeActivity::Recording,
        phase,
        message: "Check the microphone.".to_string(),
        session_id: Some("s1".to_string()),
    }
}

#[test]
fn a_microphone_notice_opens_audio_until_it_ends() {
    let mut snapshot = idle();
    snapshot.session.microphone_notice = Some(microphone_notice(
        MicrophonePhase::Active,
        &[MICROPHONE_SILENT_CODE],
    ));
    let alert = runtime_alert(&snapshot).unwrap();
    assert!(!alert.failed && alert.open_audio && !alert.open_library);
    assert_eq!(alert.reveal_session_id, None);
    assert_eq!(alert.reveal_path, None);
    let opens = |phase: MicrophonePhase, codes: &[&str]| {
        microphone_notice_opens_audio(&microphone_notice(phase, codes))
    };
    assert!(opens(MicrophonePhase::Active, &[]), "nothing named");
    assert!(opens(MicrophonePhase::Ending, &["microphone-input-lost"]));
    assert!(
        !opens(MicrophonePhase::Active, &["system-audio-input-lost"]),
        "System audio isn't the microphone's door"
    );
    assert!(
        !opens(MicrophonePhase::Ended, &["microphone-input-lost"]),
        "an ended notice opens nothing"
    );
}

#[test]
fn the_session_section_lists_the_facts_and_their_pages() {
    let telemetry = HealthTelemetry::default();
    let at = Instant::now();
    let inputs = SessionInputs::default();
    let view = SessionSectionView::from_snapshot(&idle(), &telemetry, &inputs, now(), at);
    let rows: Vec<(&str, &str, Option<PageId>)> = view
        .rows
        .iter()
        .map(|row| (row.label.as_str(), row.value.as_str(), row.opens))
        .collect();
    assert_eq!(
        rows,
        [
            ("Livestream", "Custom RTMP", Some(PageId::Live)),
            ("Output", "1080p · 30 fps", Some(PageId::Recording)),
        ]
    );
    assert_eq!(view.agents_line, None);
    assert_eq!(view.start_failure, None);

    // On air: the destinations (they open Destinations), the Stream fact
    // (it opens Health) and Sidekick's row (the Stream Manager's window).
    let mut live = with_status(status(RecordingState::Recording, true));
    // The Livestream row reads the saved destinations, never the session's.
    live.session.live_streaming = None;
    let mut telemetry = HealthTelemetry::default();
    telemetry.apply(
        crate::client::names::STREAM_TARGETS,
        json!({"targets": [{"targetId": "custom", "label": "Custom RTMP", "state": "live"}]}),
        at,
    );
    telemetry.apply(
        DIAGNOSTICS_STATS_EVENT,
        json!({"sessionId": "s1", "bottleneck": "none", "captureFps": 30.0}),
        at,
    );
    let inputs = SessionInputs {
        sidekick: Some(SidekickFact {
            value: "Reading chat".to_string(),
            tone: "good",
            hint: Vec::new(),
        }),
        ..SessionInputs::default()
    };
    let view = SessionSectionView::from_snapshot(&live, &telemetry, &inputs, now(), at);
    let rows: Vec<(&str, &str, &str, Option<PageId>)> = view
        .rows
        .iter()
        .map(|row| (row.label.as_str(), row.value.as_str(), row.tone, row.opens))
        .collect();
    assert_eq!(
        rows,
        [
            ("Livestream", "Custom RTMP", "", Some(PageId::Live)),
            ("Output", "1080p · 30 fps", "", Some(PageId::Recording)),
            ("Destinations", "1 of 1 on air", "live", Some(PageId::Live)),
            ("Stream", "Healthy", "good", Some(PageId::Diagnostics)),
            ("Sidekick", "Reading chat", "good", None),
        ]
    );

    // A watchdog alert is the Stream fact.
    let alerted = SessionInputs {
        watchdog_chip: Some("Black picture".to_string()),
        ..SessionInputs::default()
    };
    let view = SessionSectionView::from_snapshot(&live, &telemetry, &alerted, now(), at);
    let stream = view.rows.iter().find(|row| row.id == "stream").unwrap();
    assert_eq!(
        (stream.value.as_str(), stream.tone),
        ("Black picture", "warn")
    );
    assert!(
        view.rows.iter().all(|row| row.id != "sidekick"),
        "no Sidekick row without its fact"
    );

    // A refused start shows while idle, with Retry off during a start.
    let mut refused = idle();
    refused.session.start_failure = Some(SessionStartFailure {
        message: "The screen produced no frames.".to_string(),
        kind: SessionStartFailureKind::Record,
        intent: SessionStartIntent::RECORD,
        at,
    });
    let view = SessionSectionView::from_snapshot(
        &refused,
        &HealthTelemetry::default(),
        &SessionInputs::default(),
        now(),
        at,
    );
    assert_eq!(
        view.start_failure,
        Some(StartFailureAlert {
            title: "Couldn't start",
            message: "The screen produced no frames.".to_string(),
            retry_enabled: true
        })
    );
    refused.session.start_pending = true;
    let view = SessionSectionView::from_snapshot(
        &refused,
        &HealthTelemetry::default(),
        &SessionInputs::default(),
        now(),
        at,
    );
    assert!(!view.start_failure.unwrap().retry_enabled);

    // The agents line.
    let agents = SessionInputs {
        agents: AgentsState {
            enabled: true,
            connected: vec!["Claude Desktop".to_string()],
        },
        ..SessionInputs::default()
    };
    let view =
        SessionSectionView::from_snapshot(&idle(), &HealthTelemetry::default(), &agents, now(), at);
    assert_eq!(
        view.agents_line.as_deref(),
        Some("Claude Desktop connected")
    );
}

/// `useSessionCloud` over `dashboardCloudFromStatus`: the show carries this
/// session only, in a carrying phase, and an active hold counts down.
#[test]
fn the_cloud_show_carrying_this_session_feeds_the_stream_reading() {
    let cloud = |value: serde_json::Value| -> CloudStatus {
        serde_json::from_value(value).expect("a cloud status")
    };
    let holding = cloud(json!({
        "phase": "hold",
        "sessionId": "s1",
        "hold": { "active": true, "remainingSeconds": 1650 }
    }));
    let show = session_cloud_show(Some(&holding), Some("s1")).expect("carries s1");
    assert_eq!(show.phase, "hold");
    assert_eq!(show.phase_label, "Be right back");
    assert_eq!(show.hold_countdown.as_deref(), Some("28 min"));
    assert_eq!(
        cloud_stream_reading(Some(&show)).as_deref(),
        Some("Be right back · 28 min left")
    );

    // Another session's show, no session, an off show, no status: none.
    assert_eq!(session_cloud_show(Some(&holding), Some("s2")), None);
    assert_eq!(session_cloud_show(Some(&holding), None), None);
    let off = cloud(json!({ "phase": "off", "sessionId": "s1" }));
    assert_eq!(session_cloud_show(Some(&off), Some("s1")), None);
    assert_eq!(session_cloud_show(None, Some("s1")), None);

    // A hold that isn't active has no countdown; resuming reads as such.
    let resuming = cloud(json!({
        "phase": "resuming",
        "sessionId": "s1",
        "hold": { "active": false, "remainingSeconds": 40 }
    }));
    let show = session_cloud_show(Some(&resuming), Some("s1")).expect("carries s1");
    assert_eq!(show.hold_countdown, None);
    assert_eq!(show.phase_label, "Resuming…");
    assert_eq!(
        cloud_stream_reading(Some(&show)).as_deref(),
        Some("Cloud resuming")
    );
}

/// P164 (`CohostSessionRow`): Sidekick's row reads as the Stream Manager's
/// pane does: an alert first, then the presence; its hint ends with where
/// the row goes.
#[test]
fn the_sidekick_row_leads_with_a_viewers_alert_else_the_presence() {
    let state = |value: serde_json::Value| {
        serde_json::from_value::<crate::stream_manager::buddy::CohostState>(value).unwrap()
    };
    // No state yet: Sidekick's off presence, a neutral dot.
    let off = SidekickFact::of(None, now());
    assert_eq!((off.value.as_str(), off.tone), ("Off", "neutral"));
    assert_eq!(
        off.hint.last().map(String::as_str),
        Some("Open Stream Manager")
    );

    // Reading chat: the live dot.
    let listening = SidekickFact::of(Some(&state(json!({"status": "listening"}))), now());
    assert_eq!(
        (listening.value.as_str(), listening.tone),
        ("Reading chat", "live")
    );

    // Two open questions say so.
    let asked = SidekickFact::of(
        Some(&state(json!({
            "status": "listening",
            "questions": [{"id": "q1"}, {"id": "q2"}],
        }))),
        now(),
    );
    assert_eq!(asked.value, "2 questions");

    // A viewers' alert seen 30 s ago leads, in the warning tone, and is
    // the first hint line.
    let alerted = SidekickFact::of(
        Some(&state(json!({
            "status": "listening",
            "alerts": [{
                "kind": "audio", "viewers": 3, "active": true,
                "lastSeenAt": "2026-11-10T11:59:30Z",
            }],
        }))),
        now(),
    );
    assert_eq!(
        (alerted.value.as_str(), alerted.tone),
        ("Chat says: no audio · 3 viewers", "warn")
    );
    assert_eq!(alerted.hint[0], "Chat says: no audio · 3 viewers");
    assert_eq!(
        alerted.hint.last().map(String::as_str),
        Some("Open Stream Manager")
    );

    // An alert past its expiry no longer leads.
    let stale = SidekickFact::of(
        Some(&state(json!({
            "status": "listening",
            "alerts": [{
                "kind": "audio", "viewers": 3, "active": true,
                "lastSeenAt": "2026-11-10T11:57:00Z",
            }],
        }))),
        now(),
    );
    assert_eq!(stale.tone, "live");

    // A stopped Sidekick: the destructive dot as the error tone.
    let stopped = SidekickFact::of(Some(&state(json!({"status": "error"}))), now());
    assert_eq!((stopped.value.as_str(), stopped.tone), ("Stopped", "error"));
}
