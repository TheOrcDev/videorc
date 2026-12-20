use std::sync::Arc;

use serde_json::json;
use videorc_protocol::{RecordingState, RecordingStatus};

use super::*;
use crate::studio::StudioConfig;
use crate::studio::session::initial_status;
use crate::studio::test_support::{ListsBackend, Silent, ready_snapshot, set_status};

fn status(state: RecordingState, stream: bool) -> RecordingStatus {
    RecordingStatus {
        state,
        session_id: Some("s1".to_string()),
        stream_url: stream.then(|| "rtmp://127.0.0.1/live".to_string()),
        ..initial_status()
    }
}

fn wire(surface: &RemoteSurface) -> Value {
    serde_json::to_value(surface).expect("the surface serializes")
}

#[test]
fn an_idle_studio_shows_its_saved_mode_and_every_layout() {
    let mut snapshot = ready_snapshot();
    snapshot.settings.capture.record_enabled = true;
    snapshot.settings.capture.stream_enabled = false;
    let surface = wire(&surface_of(&snapshot, &RemoteExtras::default()));
    let state = &surface["state"];
    assert_eq!(state["sessionState"], json!("idle"));
    assert_eq!(state["sessionActive"], json!(false));
    assert_eq!(state["recordEnabled"], json!(true));
    assert_eq!(state["streamEnabled"], json!(false));
    assert_eq!(state["activeTakeoverId"], json!(null));
    assert_eq!(state["activeSavedSceneId"], json!(null));
    assert_eq!(
        state["windows"],
        json!({"notes": false, "comments": false, "preview": false})
    );
    assert_eq!(
        state["outputSession"],
        json!({
            "owner": "native", "freshness": "fresh", "roomOpen": false,
            "microphoneConfirmed": true, "cameraOff": null
        })
    );
    assert_eq!(
        state["streamManager"],
        json!({"screenId": null, "visible": false, "hiddenFromStream": false})
    );
    // No devices read: System audio is not available, so never on.
    assert_eq!(state["systemAudioAvailable"], json!(false));
    assert_eq!(state["systemAudioOn"], json!(false));

    let describe = &surface["describe"];
    let presets = describe["layoutPresets"].as_array().expect("presets");
    assert_eq!(
        presets.len(),
        HORIZONTAL_LAYOUT_PRESETS.len() + VERTICAL_LAYOUT_PRESETS.len()
    );
    for preset in presets {
        let id = preset.as_str().expect("an id");
        assert!(describe["layoutLabels"][id].is_string(), "{id} has a name");
    }
    assert_eq!(describe["windows"], json!(["notes", "comments", "preview"]));
    assert_eq!(describe["screenMoves"], json!("supported"));
    assert_eq!(describe["banners"], json!([]));
    assert_eq!(describe["sounds"], json!([]));
}

#[test]
fn system_audio_is_available_only_once_a_list_names_its_device() {
    // Electron's `systemAudioStatus`: the listed device's own status. The
    // Studio row's Mac stand-in ("Available until the first list") is not
    // the remotes' word.
    let mut snapshot = ready_snapshot();
    snapshot.settings.capture.audio.system_audio_enabled = true;
    let state = wire(&surface_of(&snapshot, &RemoteExtras::default()))["state"].clone();
    assert_eq!(state["systemAudioAvailable"], json!(false));
    assert_eq!(state["systemAudioOn"], json!(false));

    let device: videorc_protocol::Device = serde_json::from_value(json!({
        "id": "system-audio", "name": "System audio",
        "kind": "system-audio", "status": "available"
    }))
    .expect("a device");
    snapshot.sources.devices.devices = vec![device];
    snapshot.sources.devices_known = true;
    let state = wire(&surface_of(&snapshot, &RemoteExtras::default()))["state"].clone();
    assert_eq!(state["systemAudioAvailable"], json!(true));
    assert_eq!(
        state["systemAudioOn"],
        json!(true),
        "the switch's request, unconfirmed"
    );

    snapshot.sources.devices.devices[0].status = DeviceStatus::PermissionRequired;
    let state = wire(&surface_of(&snapshot, &RemoteExtras::default()))["state"].clone();
    assert_eq!(state["systemAudioAvailable"], json!(false));
    assert_eq!(state["systemAudioOn"], json!(false));
}

#[test]
fn a_running_session_shows_what_it_does() {
    let mut snapshot = ready_snapshot();
    snapshot.settings.capture.record_enabled = false;
    snapshot.settings.capture.stream_enabled = true;
    set_status(&mut snapshot, status(RecordingState::Recording, false));
    let state = wire(&surface_of(&snapshot, &RemoteExtras::default()))["state"].clone();
    assert_eq!(state["sessionState"], json!("recording"));
    assert_eq!(state["sessionActive"], json!(true));
    // A recording, whatever the saved mode says.
    assert_eq!(state["recordEnabled"], json!(true));
    assert_eq!(state["streamEnabled"], json!(false));

    set_status(&mut snapshot, status(RecordingState::Streaming, true));
    let state = wire(&surface_of(&snapshot, &RemoteExtras::default()))["state"].clone();
    assert_eq!(state["sessionState"], json!("streaming"));
    assert_eq!(state["recordEnabled"], json!(false));
    assert_eq!(state["streamEnabled"], json!(true));
}

#[test]
fn a_clips_ring_session_is_not_a_session_for_the_keys() {
    let mut snapshot = ready_snapshot();
    let mut ring = status(RecordingState::Recording, false);
    ring.replay_only = true;
    set_status(&mut snapshot, ring);
    let state = wire(&surface_of(&snapshot, &RemoteExtras::default()))["state"].clone();
    assert_eq!(state["sessionActive"], json!(false));
}

#[test]
fn the_apps_extras_reach_the_surface() {
    let extras = RemoteExtras {
        screen_hidden: true,
        active_takeover_id: Some("t1".to_string()),
        windows: RemoteWindows {
            notes: true,
            comments: false,
            preview: true,
        },
        takeovers: vec![RemoteNamed {
            id: "t1".to_string(),
            name: "Be right back".to_string(),
        }],
        banners: vec![RemoteBanner {
            id: "b1".to_string(),
            name: "Sale".to_string(),
            shown: true,
        }],
        sounds: vec![RemoteSound {
            id: "s1".to_string(),
            name: "Airhorn".to_string(),
            playing: false,
        }],
        buddy_live: true,
        stream_manager: RemoteStreamManager {
            screen_id: Some("2".to_string()),
            visible: true,
            hidden_from_stream: true,
        },
        screens: vec![RemoteNamed {
            id: "2".to_string(),
            name: "Studio Display".to_string(),
        }],
        screen_moves: ScreenMoves::Wayland,
        ring_light: true,
        room: None,
    };
    let surface = wire(&surface_of(&ready_snapshot(), &extras));
    // Plan 267 P1: no room open, no `room` on the wire.
    assert!(surface["state"].get("room").is_none());
    assert_eq!(surface["state"]["screenHidden"], json!(true));
    assert_eq!(surface["state"]["activeTakeoverId"], json!("t1"));
    assert_eq!(surface["state"]["buddyLive"], json!(true));
    // Plan 263 R7: the app's fact, one boolean.
    assert_eq!(surface["state"]["ringLight"], json!(true));
    assert_eq!(
        surface["state"]["streamManager"],
        json!({"screenId": "2", "visible": true, "hiddenFromStream": true})
    );
    assert_eq!(
        surface["describe"]["takeovers"],
        json!([{"id": "t1", "name": "Be right back"}])
    );
    assert_eq!(
        surface["describe"]["banners"],
        json!([{"id": "b1", "name": "Sale", "shown": true}])
    );
    assert_eq!(
        surface["describe"]["sounds"],
        json!([{"id": "s1", "name": "Airhorn", "playing": false}])
    );
    assert_eq!(surface["describe"]["screenMoves"], json!("wayland"));
}

#[test]
fn the_publisher_sends_a_body_once_per_connection() {
    let snapshot = ready_snapshot();
    let surface = surface_of(&snapshot, &RemoteExtras::default());
    let mut publisher = RemotePublisher::default();
    assert!(publisher.note(&surface), "the first surface is news");
    assert!(!publisher.note(&surface), "the same surface is not");
    let (body, _, generation) = publisher.due().expect("due");
    publisher.published = Some(body);
    assert!(publisher.due().is_none(), "the backend holds it");
    assert_eq!(publisher.generation, generation);

    // A reconnect: the new backend holds nothing, so the same body is news.
    publisher.forget_connection();
    assert!(publisher.due().is_none(), "nothing until the next surface");
    assert!(publisher.note(&surface));
    assert!(publisher.due().is_some());

    // Flipping back to what the backend holds is not news, and nothing is due.
    let (body, _, _) = publisher.due().expect("due");
    publisher.published = Some(body);
    let mut changed = snapshot.clone();
    changed.settings.capture.record_enabled = !changed.settings.capture.record_enabled;
    assert!(publisher.note(&surface_of(&changed, &RemoteExtras::default())));
    assert!(!publisher.note(&surface));
    assert!(publisher.due().is_none());
}

/// Audit U20: the Preview's empty state trusts "no takeover, no banner"
/// only once both lists were read on this connection.
#[test]
fn program_overlays_are_unknown_until_both_lists_are_read() {
    let mut publisher = RemotePublisher::default();
    let overlays = program_overlays_of(&publisher);
    assert!(!overlays.known);
    assert!(overlays.may_draw(), "unknown counts as drawn");

    publisher.read.active_takeover = true;
    assert!(
        program_overlays_of(&publisher).may_draw(),
        "banners still unread"
    );
    publisher.read.banners = true;
    assert!(
        program_overlays_of(&publisher).may_draw(),
        "the overlay layout still unread"
    );
    publisher.idle_items = IdleProgramItems::of_layout(&layout_with(&[]));
    assert!(!program_overlays_of(&publisher).may_draw());

    publisher.extras.banners = vec![RemoteBanner {
        id: "b1".into(),
        name: "Lower third".into(),
        shown: false,
    }];
    assert!(
        !program_overlays_of(&publisher).may_draw(),
        "a hidden banner draws nothing"
    );
    publisher.extras.banners[0].shown = true;
    assert!(program_overlays_of(&publisher).banner_shown);
    assert!(program_overlays_of(&publisher).may_draw());
    publisher.extras.banners[0].shown = false;

    publisher.extras.active_takeover_id = Some("t1".into());
    assert!(program_overlays_of(&publisher).takeover_on_air);
    assert!(program_overlays_of(&publisher).may_draw());
    publisher.extras.active_takeover_id = None;

    // A new connection reads its lists afresh.
    publisher.forget_connection();
    assert!(!program_overlays_of(&publisher).known);
    assert_eq!(publisher.idle_items, None);
}

/// An overlay layout with only `on` switched on (either switch), the rest
/// off: the shape `overlays.layout.get` answers.
fn layout_with(on: &[(&str, bool, bool)]) -> Value {
    let mut layout = json!({});
    for item in ["highlight", "captions", "buddy", "chat"] {
        layout[item] = json!({ "showOnStream": false, "showInRecording": false });
    }
    for (item, on_stream, in_recording) in on {
        layout[*item] = json!({ "showOnStream": on_stream, "showInRecording": in_recording });
    }
    layout
}

/// Review of #3227: the compositor's idle run draws the avatar, the chat box
/// and a highlighted message with every source off, so each one, on either
/// switch, keeps the empty Preview away; switched on with nothing to draw
/// (no box pushed, no message highlighted) it doesn't.
#[test]
fn program_overlays_count_what_the_idle_run_draws() {
    let mut publisher = RemotePublisher::default();
    publisher.read.active_takeover = true;
    publisher.read.banners = true;
    let with = |publisher: &mut RemotePublisher, on: &[(&str, bool, bool)]| {
        publisher.idle_items = IdleProgramItems::of_layout(&layout_with(on));
        program_overlays_of(publisher)
    };

    // Nothing at all draws.
    assert!(!with(&mut publisher, &[]).may_draw());
    // Captions are not an idle item: Live captions alone puts them on air.
    assert!(!with(&mut publisher, &[("captions", true, true)]).may_draw());

    // The avatar draws whenever it is on an output.
    for (on_stream, in_recording) in [(true, false), (false, true)] {
        let overlays = with(&mut publisher, &[("buddy", on_stream, in_recording)]);
        assert!(overlays.avatar_shown && overlays.may_draw());
    }

    // The chat box: on an output, and a box on stream.
    let overlays = with(&mut publisher, &[("chat", true, false)]);
    assert!(!overlays.may_draw(), "no box pushed draws nothing");
    publisher.chat_box_on_stream = true;
    let overlays = with(&mut publisher, &[("chat", false, true)]);
    assert!(overlays.chat_box_shown && overlays.may_draw());
    assert!(
        !with(&mut publisher, &[]).may_draw(),
        "a box with both switches off is on no leg"
    );
    publisher.chat_box_on_stream = false;

    // The highlight: on an output, and a message highlighted.
    let overlays = with(&mut publisher, &[("highlight", true, true)]);
    assert!(!overlays.may_draw(), "no message highlighted draws nothing");
    publisher.highlight_live = true;
    let overlays = with(&mut publisher, &[("highlight", true, false)]);
    assert!(overlays.highlight_shown && overlays.may_draw());
    assert!(!with(&mut publisher, &[]).may_draw());

    // A layout that doesn't read keeps the program unknown.
    assert_eq!(IdleProgramItems::of_layout(&Value::Null), None);
}

fn lists_studio(layout: Value, highlight: Value) -> (Arc<ListsBackend>, Arc<Studio<ListsBackend>>) {
    let backend = Arc::new(ListsBackend::new(layout, highlight));
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    (backend, studio)
}

/// Review of #3238: after a lag (`kick_remote_lists(true)`), the list read's
/// overlay layout replaces the one held, since the lag may have dropped the
/// push that changed it; a stale layout must not keep the avatar hidden (or
/// shown).
#[tokio::test]
async fn a_list_read_after_a_lag_replaces_a_stale_overlay_layout() {
    let avatar_on = layout_with(&[("buddy", true, false)]);
    let (backend, studio) = lists_studio(avatar_on.clone(), json!({ "phase": "idle" }));
    // The push the Studio last heard: the avatar off.
    studio.set_chat_overlay_layout(layout_with(&[]));
    assert!(!studio.program_overlays().borrow().avatar_shown);
    // The push that turned it on was lost in a lag; the read after it says so.
    studio.kick_remote_lists(true);
    studio.read_remote_lists().await;
    assert!(studio.program_overlays().borrow().avatar_shown);
    // And back off, the same way.
    *backend.layout.lock().unwrap() = layout_with(&[]);
    studio.kick_remote_lists(true);
    studio.read_remote_lists().await;
    assert!(!studio.program_overlays().borrow().avatar_shown);
}

/// Review of #3238: the highlight on stream is read with the lists, so a
/// lag that dropped the push clearing it, or a reconnect, resyncs it; a
/// push heard during the read stays.
#[tokio::test]
async fn a_list_read_resyncs_the_highlight_a_lag_dropped() {
    let (backend, studio) = lists_studio(layout_with(&[]), json!({ "phase": "idle" }));
    studio.follow_remote_list(
        crate::studio::remote_lists::HIGHLIGHT_STATUS_EVENT,
        &json!({ "phase": "live", "messageId": "m1" }),
    );
    assert!(studio.remote_lock().highlight_live);
    // The idle push was lost in a lag: the read after it clears the card.
    studio.kick_remote_lists(true);
    studio.read_remote_lists().await;
    assert!(!studio.remote_lock().highlight_live);

    // A new connection reads the backend's card afresh.
    *backend.highlight.lock().unwrap() = json!({ "phase": "live", "messageId": "m2" });
    studio.forget_remote_connection();
    studio.read_remote_lists().await;
    assert!(studio.remote_lock().highlight_live);

    // A push heard on this connection is newer than a read that answers
    // after it.
    studio.follow_remote_list(
        crate::studio::remote_lists::HIGHLIGHT_STATUS_EVENT,
        &json!({ "phase": "idle" }),
    );
    studio.read_remote_lists().await;
    assert!(!studio.remote_lock().highlight_live);
}

/// `comments.highlight.status`: only a `live` card is on stream; a payload
/// that doesn't read counts as one.
#[test]
fn a_highlight_is_on_stream_only_while_live() {
    use crate::studio::remote_lists::highlight_live_of;
    assert!(highlight_live_of(
        &json!({ "phase": "live", "messageId": "m1", "generation": 3 })
    ));
    assert!(!highlight_live_of(
        &json!({ "phase": "idle", "generation": 4 })
    ));
    assert!(!highlight_live_of(
        &json!({ "phase": "failed", "reason": "gone" })
    ));
    assert!(highlight_live_of(&json!("nonsense")));
}

fn intent(kind: &str) -> RemoteIntentEnvelope {
    RemoteIntentEnvelope {
        intent_id: "i1".to_string(),
        intent: json!({"kind": kind}),
    }
}

fn intent_with(fields: Value) -> RemoteIntentEnvelope {
    RemoteIntentEnvelope {
        intent_id: "i1".to_string(),
        intent: fields,
    }
}

/// A refusal in the remote's words.
fn no(message: &str) -> IntentOutcome {
    (false, Some(message.to_string()))
}

fn silent_studio() -> Arc<Studio<Silent>> {
    Arc::new(Studio::new(Arc::new(Silent), StudioConfig::default()))
}

#[tokio::test]
async fn refused_intents_say_why_in_the_remotes_words() {
    let studio = silent_studio();
    assert_eq!(
        studio.execute_remote_intent(&intent("recordStop")).await,
        no(copy::NOT_RUNNING)
    );
    assert_eq!(
        studio.execute_remote_intent(&intent("streamStop")).await,
        no(copy::NOT_RUNNING)
    );
    assert_eq!(
        studio.execute_remote_intent(&intent("streamStart")).await,
        no(copy::STREAM_NOT_SET_UP)
    );
    // No devices read: System audio isn't available.
    assert_eq!(
        studio.execute_remote_intent(&intent("systemAudioOn")).await,
        no(copy::SYSTEM_AUDIO)
    );
    let no_kind = RemoteIntentEnvelope {
        intent_id: "i2".to_string(),
        intent: json!({}),
    };
    assert_eq!(
        studio.execute_remote_intent(&no_kind).await,
        no(copy::UNSUPPORTED)
    );
}

#[tokio::test]
async fn the_apps_keys_ask_for_an_update_while_no_app_listens() {
    let studio = silent_studio();
    for fields in [
        json!({"kind": "windowFront", "window": "notes"}),
        json!({"kind": "streamManagerFrontOrClose"}),
        json!({"kind": "somethingNew"}),
    ] {
        assert_eq!(
            studio
                .execute_remote_intent(&intent_with(fields.clone()))
                .await,
            no(copy::UNSUPPORTED),
            "{fields}"
        );
    }
}

#[tokio::test]
async fn a_window_key_needs_a_window_videorc_has() {
    let studio = silent_studio();
    let (listener, _keys) = tokio::sync::mpsc::unbounded_channel();
    studio.set_remote_app_listener(Some(listener));
    for fields in [
        json!({"kind": "windowFront"}),
        json!({"kind": "windowFront", "window": "chat"}),
        json!({"kind": "windowFront", "window": 3}),
    ] {
        assert_eq!(
            studio
                .execute_remote_intent(&intent_with(fields.clone()))
                .await,
            no(copy::WINDOW_MISSING),
            "{fields}"
        );
    }
}

/// Plan 263 R7: the ring light's three keys go to the app, which answers;
/// with no app listening they answer as an update would.
#[tokio::test]
async fn the_ring_light_keys_are_the_apps_to_run() {
    use super::super::remote_app::{AppRemoteAction, RingLightVerb};
    let studio = silent_studio();
    let press = |kind: &'static str| {
        let studio = studio.clone();
        async move {
            studio
                .execute_remote_intent(&intent_with(json!({ "kind": kind })))
                .await
        }
    };
    assert_eq!(press("ringLightToggle").await, no(copy::UNSUPPORTED));

    let (listener, mut keys) = tokio::sync::mpsc::unbounded_channel();
    studio.set_remote_app_listener(Some(listener));
    let app = tokio::spawn(async move {
        let mut asked = Vec::new();
        while let Some(key) = keys.recv().await {
            let outcome = match key.action {
                AppRemoteAction::RingLight(RingLightVerb::Off) => {
                    refused("Pressed too fast. Press again in a moment.")
                }
                _ => accepted(),
            };
            asked.push(key.action.clone());
            key.answer(outcome);
            if asked.len() == 3 {
                break;
            }
        }
        asked
    });
    assert_eq!(press("ringLightOn").await, accepted());
    assert_eq!(
        press("ringLightOff").await,
        no("Pressed too fast. Press again in a moment.")
    );
    assert_eq!(press("ringLightToggle").await, accepted());
    assert_eq!(
        app.await.expect("the app"),
        [
            AppRemoteAction::RingLight(RingLightVerb::On),
            AppRemoteAction::RingLight(RingLightVerb::Off),
            AppRemoteAction::RingLight(RingLightVerb::Toggle),
        ]
    );
}

#[tokio::test]
async fn the_app_answers_its_keys_through_the_listener() {
    use super::super::remote_app::{AppRemoteAction, RemoteWindow};

    let studio = silent_studio();
    let (listener, mut keys) = tokio::sync::mpsc::unbounded_channel();
    studio.set_remote_app_listener(Some(listener));
    // The app: the Preview isn't there, the rest runs.
    let app = tokio::spawn(async move {
        let mut asked = Vec::new();
        while let Some(key) = keys.recv().await {
            asked.push(key.action.clone());
            let outcome = match key.action {
                AppRemoteAction::WindowFront(RemoteWindow::Preview) => {
                    refused(copy::WINDOW_MISSING)
                }
                _ => accepted(),
            };
            key.answer(outcome);
            if asked.len() == 3 {
                break;
            }
        }
        asked
    });
    let press = |fields: Value| {
        let studio = studio.clone();
        async move { studio.execute_remote_intent(&intent_with(fields)).await }
    };
    assert_eq!(
        press(json!({"kind": "windowFront", "window": "notes"})).await,
        accepted()
    );
    assert_eq!(
        press(json!({"kind": "windowFront", "window": "preview"})).await,
        no(copy::WINDOW_MISSING)
    );
    assert_eq!(
        press(json!({"kind": "streamManagerFrontOrClose"})).await,
        accepted()
    );
    assert_eq!(
        app.await.expect("the app"),
        [
            AppRemoteAction::WindowFront(RemoteWindow::Notes),
            AppRemoteAction::WindowFront(RemoteWindow::Preview),
            AppRemoteAction::StreamManagerFrontOrClose,
        ]
    );
    // The app stopped listening: an update again, never a hang.
    assert_eq!(
        press(json!({"kind": "windowFront", "window": "notes"})).await,
        no(copy::UNSUPPORTED)
    );
}

#[tokio::test(start_paused = true)]
async fn a_key_the_app_never_answers_fails_after_the_wait() {
    let studio = silent_studio();
    let (listener, keys) = tokio::sync::mpsc::unbounded_channel();
    studio.set_remote_app_listener(Some(listener));
    // Held in the queue, never answered.
    let before = tokio::time::Instant::now();
    assert_eq!(
        studio
            .execute_remote_intent(&intent("streamManagerFrontOrClose"))
            .await,
        no(copy::FAILED)
    );
    assert!(before.elapsed() >= super::super::remote_app::APP_ANSWER_TIMEOUT);
    drop(keys);
}

#[tokio::test]
async fn a_key_the_app_drops_unanswered_fails() {
    let studio = silent_studio();
    let (listener, mut keys) = tokio::sync::mpsc::unbounded_channel();
    studio.set_remote_app_listener(Some(listener));
    let app = tokio::spawn(async move {
        if let Some(key) = keys.recv().await {
            drop(key);
        }
        keys
    });
    assert_eq!(
        studio
            .execute_remote_intent(&intent_with(
                json!({"kind": "windowFront", "window": "notes"})
            ))
            .await,
        no(copy::FAILED)
    );
    drop(app.await);
}

#[tokio::test]
async fn a_screen_tap_is_refused_with_its_reason_and_never_an_update() {
    let studio = silent_studio();
    let tap = |fields: Value| {
        let studio = studio.clone();
        async move { studio.execute_remote_intent(&intent_with(fields)).await }
    };
    assert_eq!(
        tap(json!({"kind": "streamManagerScreenSwap"})).await,
        no(copy::WINDOW_MISSING)
    );
    assert_eq!(
        tap(json!({"kind": "streamManagerScreenSwap", "presentingScreen": "1", "monitorScreen": "1"}))
            .await,
        no(copy::SCREENS_SAME)
    );
    let both =
        json!({"kind": "streamManagerScreenSwap", "presentingScreen": "1", "monitorScreen": "2"});
    assert_eq!(tap(both.clone()).await, no(copy::SCREEN_MISSING));
    // Connected screens hand the key to the app and preserve its confirmed answer.
    studio.set_remote_app_facts(RemoteAppFacts {
        screens: vec![
            RemoteNamed {
                id: "1".to_string(),
                name: "Built-in".to_string(),
            },
            RemoteNamed {
                id: "2".to_string(),
                name: "Studio Display".to_string(),
            },
        ],
        ..RemoteAppFacts::default()
    });
    let (listener, mut keys) = tokio::sync::mpsc::unbounded_channel();
    studio.set_remote_app_listener(Some(listener));
    let app = tokio::spawn(async move {
        let key = keys.recv().await.unwrap();
        assert_eq!(
            key.action,
            super::super::remote_app::AppRemoteAction::StreamManagerScreenSwap {
                presenting: "1".into(),
                monitor: "2".into()
            }
        );
        key.answer(accepted());
    });
    assert_eq!(tap(both).await, accepted());
    app.await.unwrap();
}

#[tokio::test]
async fn a_sidekick_key_waits_for_the_settings_to_read() {
    let studio = silent_studio();
    for kind in ["buddyLiveOn", "buddyLiveOff", "buddyLiveToggle"] {
        assert_eq!(
            studio.execute_remote_intent(&intent(kind)).await,
            no(super::super::remote_app::buddy_copy::LOADING),
            "{kind}"
        );
    }
}

/// A banner added elsewhere (the Stream Manager, a remote) while the Scene
/// page is open: `banners.changed` moves the snapshot's revision, which the
/// page reads its banners again on. Other lists leave it.
#[test]
fn a_banners_change_moves_the_revision_the_scene_page_rereads_on() {
    let studio = silent_studio();
    let before = studio.snapshot().banners_revision;
    studio.follow_remote_list(
        "banners.changed",
        &json!([{ "id": "sale", "name": "Sale", "shown": true }]),
    );
    assert_eq!(studio.snapshot().banners_revision, before + 1);
    studio.follow_remote_list("sounds.changed", &json!({ "sounds": [] }));
    assert_eq!(studio.snapshot().banners_revision, before + 1);
}

/// Bug hunt 12-19 #10: Videorc Cloud's Hold image offers the takeover
/// screens, as the lists hear them.
#[test]
fn the_takeover_screens_are_what_cloud_hold_image_offers() {
    let studio = silent_studio();
    assert!(studio.takeover_screens().is_empty());
    studio.follow_remote_list(
        "screens.changed",
        &json!([
            { "id": "brb", "name": "Be right back" },
            { "id": "intro", "name": "Starting soon" }
        ]),
    );
    assert_eq!(
        studio.takeover_screens(),
        [
            ("brb".to_string(), "Be right back".to_string()),
            ("intro".to_string(), "Starting soon".to_string())
        ]
    );
}

#[test]
fn the_lists_follow_their_events_and_a_late_read_never_wins() {
    let studio = silent_studio();
    studio.follow_remote_list(
        "screens.changed",
        &json!([{ "id": "brb", "name": "Be right back" }]),
    );
    studio.follow_remote_takeover(&json!({ "id": "brb", "name": "Be right back" }));
    studio.follow_remote_list(
        "banners.changed",
        &json!([{ "id": "sale", "name": "Sale", "shown": true }]),
    );
    studio.follow_remote_list(
        "sounds.changed",
        &json!({ "sounds": [{ "id": "airhorn", "name": "Airhorn" }] }),
    );
    studio.follow_remote_list(
        "sounds.playback",
        &json!({ "voices": [{ "soundId": "airhorn" }] }),
    );
    studio.follow_remote_list("screen.privacy.changed", &json!({ "hidden": true }));
    studio.note_cohost_settings(&json!({ "enabled": true, "persona": { "name": "Orc" } }));
    let extras = studio.remote_lock().extras.clone();
    assert_eq!(
        extras.takeovers,
        [RemoteNamed {
            id: "brb".to_string(),
            name: "Be right back".to_string()
        }]
    );
    assert_eq!(extras.active_takeover_id.as_deref(), Some("brb"));
    assert_eq!(
        extras.banners,
        [RemoteBanner {
            id: "sale".to_string(),
            name: "Sale".to_string(),
            shown: true
        }]
    );
    assert_eq!(
        extras.sounds,
        [RemoteSound {
            id: "airhorn".to_string(),
            name: "Airhorn".to_string(),
            playing: true
        }]
    );
    assert!(extras.screen_hidden);
    assert!(extras.buddy_live);

    // A read that answers now (this connection heard every list) keeps them.
    let generation = studio.remote_lock().generation();
    studio.take_list_read(generation, |remote| {
        if !remote.heard.takeovers {
            remote.extras.takeovers.clear();
        }
    });
    assert_eq!(studio.remote_lock().extras.takeovers.len(), 1);

    // The takeover ends; a backend that goes away plays no sound.
    studio.follow_remote_takeover(&Value::Null);
    assert_eq!(studio.remote_lock().extras.active_takeover_id, None);
    studio.remote_lock().forget_connection();
    assert!(!studio.remote_lock().extras.sounds[0].playing);
    // A read from the last connection is dropped.
    studio.take_list_read(generation, |remote| remote.extras.banners.clear());
    assert_eq!(studio.remote_lock().extras.banners.len(), 1);
}

#[tokio::test]
async fn a_scene_key_without_a_known_scene_layout_or_screen_is_refused() {
    let studio = silent_studio();
    let refused_with = |fields: Value, message: &'static str| {
        let studio = studio.clone();
        async move {
            assert_eq!(
                studio
                    .execute_remote_intent(&intent_with(fields.clone()))
                    .await,
                no(message),
                "{fields}"
            );
        }
    };
    refused_with(json!({"kind": "sceneApply"}), copy::SCENE_MISSING).await;
    refused_with(
        json!({"kind": "sceneApply", "sceneId": "   "}),
        copy::SCENE_MISSING,
    )
    .await;
    refused_with(
        json!({"kind": "sceneApply", "sceneId": "x".repeat(129)}),
        copy::SCENE_MISSING,
    )
    .await;
    refused_with(
        json!({"kind": "sceneApply", "layoutPreset": "no-such-layout"}),
        copy::SCENE_MISSING,
    )
    .await;
    // A scene id that isn't a string reads as none: the layout decides.
    refused_with(
        json!({"kind": "sceneApply", "sceneId": 7}),
        copy::SCENE_MISSING,
    )
    .await;
    // A scene the library doesn't hold.
    refused_with(
        json!({"kind": "sceneApply", "sceneId": "gone"}),
        copy::SCENE_FAILED,
    )
    .await;
    // No device list: no screen by that id.
    refused_with(
        json!({"kind": "sceneApply", "screenId": "screen:1"}),
        copy::SCREEN_MISSING,
    )
    .await;
    refused_with(
        json!({"kind": "sceneApply", "sceneId": "default-screen-only", "screenId": "screen:1"}),
        copy::SCREEN_MISSING,
    )
    .await;
}

#[tokio::test]
async fn takeover_banner_and_sound_keys_need_an_id_and_a_backend() {
    let studio = silent_studio();
    let run = |fields: Value| {
        let studio = studio.clone();
        async move { studio.execute_remote_intent(&intent_with(fields)).await }
    };
    assert_eq!(
        run(json!({"kind": "takeoverShow"})).await,
        no(copy::TAKEOVER_MISSING)
    );
    assert_eq!(
        run(json!({"kind": "takeoverShow", "assetId": ""})).await,
        no(copy::TAKEOVER_MISSING)
    );
    // The takeovers don't read: the plain failure, never "missing".
    assert_eq!(
        run(json!({"kind": "takeoverShow", "assetId": "brb"})).await,
        no(copy::FAILED)
    );
    assert_eq!(
        run(json!({"kind": "takeoverHide"})).await,
        no(copy::TAKEOVER_HIDE)
    );

    assert_eq!(
        run(json!({"kind": "bannerShow"})).await,
        no(copy::BANNER_MISSING)
    );
    assert_eq!(
        run(json!({"kind": "bannerToggle"})).await,
        no(copy::BANNER_MISSING)
    );
    // A hide without an id hides them all.
    assert_eq!(
        run(json!({"kind": "bannerHide"})).await,
        no(copy::BANNERS_HIDE)
    );
    assert_eq!(
        run(json!({"kind": "bannerShow", "bannerId": "b1"})).await,
        no(copy::FAILED)
    );

    assert_eq!(
        run(json!({"kind": "soundPlay"})).await,
        no(copy::SOUND_MISSING)
    );
    assert_eq!(
        run(json!({"kind": "soundPlay", "soundId": 3})).await,
        no(copy::SOUND_MISSING)
    );
    // A stop without an id stops every sound.
    assert_eq!(
        run(json!({"kind": "soundStop"})).await,
        no(crate::soundboard::SOUND_ACTION_STOP_ALL)
    );
    assert_eq!(
        run(json!({"kind": "soundPlay", "soundId": "airhorn"})).await,
        no(copy::FAILED)
    );
}

#[tokio::test]
async fn hide_screen_keys_say_the_plain_failure_without_a_backend() {
    let studio = silent_studio();
    for kind in ["screenHide", "screenShow", "screenHideToggle"] {
        assert_eq!(
            studio.execute_remote_intent(&intent(kind)).await,
            no(copy::FAILED),
            "{kind}"
        );
    }
}

#[tokio::test]
async fn a_clip_key_checks_the_length_then_that_something_runs() {
    let studio = silent_studio();
    let run = |fields: Value| {
        let studio = studio.clone();
        async move { studio.execute_remote_intent(&intent_with(fields)).await }
    };
    let invalid = no(crate::studio::clips::INVALID_CLIP_LENGTH_MESSAGE);
    assert_eq!(
        run(json!({"kind": "clipMark", "seconds": 45})).await,
        invalid
    );
    assert_eq!(
        run(json!({"kind": "clipMark", "seconds": "30"})).await,
        invalid
    );
    // No session and the Clips ring off: nothing to clip.
    assert_eq!(run(json!({"kind": "clipMark"})).await, no(copy::CLIPS_OFF));
    assert_eq!(
        run(json!({"kind": "clipMark", "seconds": 60})).await,
        no(copy::CLIPS_OFF)
    );
    assert_eq!(
        run(json!({"kind": "clipMark", "seconds": null})).await,
        no(copy::CLIPS_OFF)
    );
    assert_eq!(
        copy::CLIPS_OFF,
        "Clips are off, and you're not recording or live."
    );
}

#[tokio::test]
async fn a_comment_key_needs_a_message_the_chat_holds() {
    let studio = silent_studio();
    let run = |fields: Value| {
        let studio = studio.clone();
        async move { studio.execute_remote_intent(&intent_with(fields)).await }
    };
    assert_eq!(
        run(json!({"kind": "commentHighlight"})).await,
        no(copy::MESSAGE_MISSING)
    );
    assert_eq!(
        run(json!({"kind": "commentHighlight", "messageId": ""})).await,
        no(copy::MESSAGE_MISSING)
    );
    assert_eq!(
        run(json!({"kind": "commentHighlight", "messageId": "m1"})).await,
        no(crate::chat::highlight::copy::COMMENT_UNAVAILABLE)
    );
    let (ok, message) = run(json!({"kind": "commentHighlightClear"})).await;
    assert!(!ok);
    assert!(message.is_some_and(|message| !message.is_empty()));
}

#[test]
fn nothing_is_published_before_the_bootstrap() {
    let studio = Studio::new(Arc::new(Silent), StudioConfig::default());
    let mut snapshot = ready_snapshot();
    snapshot.bootstrapped = false;
    studio.note_remote_surface(&snapshot);
    assert!(studio.remote_lock().due().is_none());
    snapshot.bootstrapped = true;
    studio.note_remote_surface(&snapshot);
    assert!(studio.remote_lock().due().is_some());
}

#[test]
fn app_display_facts_publish_one_screen_without_leaking_geometry_and_follow_disconnects() {
    use crate::desktop::window_frames::Rect;
    use crate::studio::remote_screens::{RemoteDisplay, screen_options};
    let studio = silent_studio();
    let screens = screen_options(&[RemoteDisplay {
        id: "17".into(),
        name: String::new(),
        bounds: Rect::new(0., 0., 1440., 900.),
        work_area: Rect::new(0., 25., 1440., 875.),
        primary: true,
    }]);
    studio.set_remote_app_facts(RemoteAppFacts {
        screens,
        ..RemoteAppFacts::default()
    });
    assert_eq!(
        wire(&studio.remote_surface())["describe"]["screens"],
        json!([{"id":"17", "name":"Screen 1"}])
    );
    studio.set_remote_app_facts(RemoteAppFacts::default());
    assert_eq!(
        wire(&studio.remote_surface())["describe"]["screens"],
        json!([])
    );
}

// The first publish of a connection and the soundboard read (parity defect 2:
// a deck that asked `describe` right after GPUI started saw `sounds: []`).
mod first_publish {
    use std::sync::Mutex;
    use std::time::Duration;

    use serde_json::{Value, json};
    use videorc_protocol::{
        AudioProcessingUpdateParams, AudioProcessingUpdateResult, BackendHealth, DeviceList,
        PreviewScreenStartParams, PreviewScreenStatus, RecordingStatus, Scene, SessionStopParams,
        SoundboardState, StartSessionParams,
    };

    use super::*;
    use crate::client::methods::RemoteIntentAckParams;
    use crate::client::{BackendConnection, BackendEvent, RpcError};
    use crate::studio::remote::FIRST_LISTS_WAIT;
    use videorc_protocol::ui_settings::{
        UiSettingsChange, UiSettingsGetParams, UiSettingsSetParams, UiSettingsSnapshot,
    };

    /// Records every `remote.surface.publish`; `sounds.list` answers what the
    /// test says (or fails). Everything else answers nothing, as `Silent`.
    struct Deck {
        published: Mutex<Vec<Value>>,
        board: Mutex<Option<SoundboardState>>,
    }

    impl Deck {
        fn new(board: Option<SoundboardState>) -> Arc<Self> {
            Arc::new(Deck {
                published: Mutex::new(Vec::new()),
                board: Mutex::new(board),
            })
        }

        fn published(&self) -> Vec<Value> {
            self.published.lock().expect("published").clone()
        }
    }

    impl StudioBackend for Deck {
        async fn health(&self) -> Result<BackendHealth, RpcError> {
            Silent.health().await
        }
        async fn devices(&self) -> Result<DeviceList, RpcError> {
            Silent.devices().await
        }
        async fn recording_status(&self) -> Result<RecordingStatus, RpcError> {
            Silent.recording_status().await
        }
        async fn scene(&self) -> Result<Scene, RpcError> {
            Silent.scene().await
        }
        async fn settings_get(
            &self,
            params: UiSettingsGetParams,
        ) -> Result<UiSettingsSnapshot, RpcError> {
            Silent.settings_get(params).await
        }
        async fn settings_set(
            &self,
            params: UiSettingsSetParams,
        ) -> Result<UiSettingsChange, RpcError> {
            Silent.settings_set(params).await
        }
        async fn session_start(
            &self,
            params: StartSessionParams,
        ) -> Result<RecordingStatus, RpcError> {
            Silent.session_start(params).await
        }
        async fn session_stop(
            &self,
            params: SessionStopParams,
        ) -> Result<RecordingStatus, RpcError> {
            Silent.session_stop(params).await
        }
        async fn audio_processing_update(
            &self,
            params: AudioProcessingUpdateParams,
        ) -> Result<AudioProcessingUpdateResult, RpcError> {
            Silent.audio_processing_update(params).await
        }
        async fn remote_intent_ack(&self, params: RemoteIntentAckParams) -> Result<(), RpcError> {
            Silent.remote_intent_ack(params).await
        }
        async fn remote_surface_publish(&self, snapshot: Value) -> Result<(), RpcError> {
            self.published.lock().expect("published").push(snapshot);
            Ok(())
        }
        async fn preview_screen_start(
            &self,
            params: PreviewScreenStartParams,
        ) -> Result<PreviewScreenStatus, RpcError> {
            Silent.preview_screen_start(params).await
        }
        async fn livestream_request(
            &self,
            method: &'static str,
            params: Value,
        ) -> Result<Value, RpcError> {
            Silent.livestream_request(method, params).await
        }
        async fn sounds_list(&self) -> Result<SoundboardState, RpcError> {
            self.board
                .lock()
                .expect("board")
                .clone()
                .ok_or_else(|| RpcError::not_connected("sounds.list"))
        }
    }

    fn board() -> SoundboardState {
        serde_json::from_value(json!({
            "sounds": [{
                "id": "airhorn", "name": "Airhorn", "file": "airhorn.wav", "durationMs": 900,
                "loudnessLufs": -18.0, "levelDb": 0.0, "volumeDb": 0, "mode": "oneShot",
                "sortOrder": 0, "createdAt": "2026-12-07T00:00:00Z",
                "updatedAt": "2026-12-07T00:00:00Z"
            }],
            "volumeDb": 0, "monitor": true, "startersSeeded": true
        }))
        .expect("a soundboard")
    }

    fn sounds_of(surface: &Value) -> Value {
        surface["describe"]["sounds"].clone()
    }

    /// A Studio over `deck`, connected and bootstrapped the way the driver does
    /// it: the backend's `ready` event. Its lists are unread.
    async fn studio_over(deck: &Arc<Deck>) -> Arc<Studio<Deck>> {
        let studio = Arc::new(Studio::new(deck.clone(), StudioConfig::default()));
        studio
            .handle_event(BackendEvent::Ready(BackendConnection {
                host: "127.0.0.1".to_string(),
                port: 1,
                token: "t".to_string(),
                pid: 1,
                parent_pid: None,
            }))
            .await;
        assert!(studio.snapshot().bootstrapped, "the bootstrap ran");
        studio
    }

    async fn let_tasks_run() {
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_published_before_the_soundboard_read() {
        let deck = Deck::new(Some(board()));
        let studio = studio_over(&deck).await;
        let publishing = tokio::spawn({
            let studio = studio.clone();
            async move { studio.publish_remote_surface_once_listed().await }
        });
        let_tasks_run().await;
        tokio::time::advance(FIRST_LISTS_WAIT - Duration::from_millis(1)).await;
        let_tasks_run().await;
        assert!(
            deck.published().is_empty(),
            "the first publish waits for the board, not for its debounce"
        );
        studio.read_remote_lists().await;
        publishing.await.expect("the publish");
        let published = deck.published();
        assert_eq!(published.len(), 1, "one publish, with the board in it");
        assert_eq!(
            sounds_of(&published[0]),
            json!([{"id": "airhorn", "name": "Airhorn", "playing": false}])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_soundboard_read_publishes_without_sounds_right_after_the_error() {
        let deck = Deck::new(None);
        let studio = studio_over(&deck).await;
        let publishing = tokio::spawn({
            let studio = studio.clone();
            async move { studio.publish_remote_surface_once_listed().await }
        });
        let_tasks_run().await;
        assert!(deck.published().is_empty());
        let before = tokio::time::Instant::now();
        studio.read_remote_lists().await;
        publishing.await.expect("the publish");
        let published = deck.published();
        assert_eq!(published.len(), 1);
        assert_eq!(sounds_of(&published[0]), json!([]));
        assert!(
            before.elapsed() < FIRST_LISTS_WAIT,
            "an error settles the wait at once, it does not run the bound out"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_that_never_answers_delays_the_surface_only_by_the_bound() {
        let deck = Deck::new(Some(board()));
        let studio = studio_over(&deck).await;
        let publishing = tokio::spawn({
            let studio = studio.clone();
            async move { studio.publish_remote_surface_once_listed().await }
        });
        let_tasks_run().await;
        assert!(deck.published().is_empty());
        tokio::time::advance(FIRST_LISTS_WAIT).await;
        publishing.await.expect("the publish");
        let published = deck.published();
        assert_eq!(published.len(), 1, "published after the bound, as it is");
        assert_eq!(sounds_of(&published[0]), json!([]));
        // The read landing later still reaches the remotes: the board is news.
        studio.read_remote_lists().await;
        studio.publish_remote_surface_once_listed().await;
        let published = deck.published();
        assert_eq!(published.len(), 2);
        assert_eq!(
            sounds_of(&published[1]),
            json!([{"id": "airhorn", "name": "Airhorn", "playing": false}])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_first_publish_of_a_connection_waits() {
        let deck = Deck::new(Some(board()));
        let studio = studio_over(&deck).await;
        studio.read_remote_lists().await;
        studio.publish_remote_surface_once_listed().await;
        assert_eq!(deck.published().len(), 1);
        // A later change goes out at once: the lists are settled.
        let mut snapshot = ready_snapshot();
        snapshot.settings.capture.record_enabled = !snapshot.settings.capture.record_enabled;
        studio.note_remote_surface(&snapshot);
        let before = tokio::time::Instant::now();
        studio.publish_remote_surface_once_listed().await;
        assert_eq!(deck.published().len(), 2);
        assert_eq!(before.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_connection_waits_for_its_own_board_again() {
        let deck = Deck::new(Some(board()));
        let studio = studio_over(&deck).await;
        studio.read_remote_lists().await;
        studio.publish_remote_surface_once_listed().await;
        assert_eq!(deck.published().len(), 1);
        // A reconnect: the backend holds nothing, and its lists are unread.
        studio.forget_remote_connection();
        studio.note_remote_surface(&studio.snapshot());
        let publishing = tokio::spawn({
            let studio = studio.clone();
            async move { studio.publish_remote_surface_once_listed().await }
        });
        let_tasks_run().await;
        assert_eq!(
            deck.published().len(),
            1,
            "held for the new connection's read"
        );
        studio.read_remote_lists().await;
        publishing.await.expect("the publish");
        assert_eq!(deck.published().len(), 2);
    }

    fn connection() -> BackendConnection {
        BackendConnection {
            host: "127.0.0.1".to_string(),
            port: 1,
            token: "t".to_string(),
            pid: 2,
            parent_pid: None,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_closed_connection_ends_the_wait_with_nothing_published() {
        let deck = Deck::new(Some(board()));
        let studio = studio_over(&deck).await;
        let publishing = tokio::spawn({
            let studio = studio.clone();
            async move { studio.publish_remote_surface_once_listed().await }
        });
        let_tasks_run().await;
        tokio::time::advance(Duration::from_secs(1)).await;
        studio
            .handle_event(BackendEvent::ConnectionClosed {
                reason: "gone".to_string(),
            })
            .await;
        let_tasks_run().await;
        assert!(
            publishing.is_finished(),
            "the wait on a closed connection ends when it closes, not at its deadline"
        );
        assert!(deck.published().is_empty(), "no surface of a dead backend");
        assert!(
            !studio.remote_lock().lists_settled,
            "a dead connection's wait settles nothing"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_reconnect_mid_wait_gives_the_new_connection_its_own_full_wait() {
        let deck = Deck::new(Some(board()));
        let studio = studio_over(&deck).await;
        let publishing = tokio::spawn({
            let studio = studio.clone();
            async move { studio.publish_remote_surface_once_listed().await }
        });
        let_tasks_run().await;
        // Connection 1's deadline is two seconds after it began; a second in,
        // the backend restarts.
        tokio::time::advance(Duration::from_secs(1)).await;
        studio.handle_event(BackendEvent::Ready(connection())).await;
        let_tasks_run().await;
        // Past connection 1's original deadline, short of connection 2's own.
        tokio::time::advance(Duration::from_millis(1500)).await;
        let_tasks_run().await;
        assert!(
            deck.published().is_empty(),
            "connection 1's timer did not publish connection 2's unread surface"
        );
        assert!(!studio.remote_lock().lists_settled);
        // Connection 2's own bound runs out: it publishes as it is.
        tokio::time::advance(Duration::from_millis(600)).await;
        publishing.await.expect("the publish");
        let published = deck.published();
        assert_eq!(published.len(), 1);
        assert_eq!(sounds_of(&published[0]), json!([]));
    }

    #[tokio::test(start_paused = true)]
    async fn a_reconnect_mid_wait_still_publishes_the_new_connections_board_when_it_reads() {
        let deck = Deck::new(Some(board()));
        let studio = studio_over(&deck).await;
        let publishing = tokio::spawn({
            let studio = studio.clone();
            async move { studio.publish_remote_surface_once_listed().await }
        });
        let_tasks_run().await;
        studio.handle_event(BackendEvent::Ready(connection())).await;
        let_tasks_run().await;
        assert!(deck.published().is_empty());
        studio.read_remote_lists().await;
        publishing.await.expect("the publish");
        let published = deck.published();
        assert_eq!(published.len(), 1);
        assert_eq!(
            sounds_of(&published[0]),
            json!([{"id": "airhorn", "name": "Airhorn", "playing": false}])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_of_an_old_connection_settles_nothing_for_the_new_one() {
        let deck = Deck::new(Some(board()));
        let studio = studio_over(&deck).await;
        let old = studio.remote_lock().generation();
        studio.handle_event(BackendEvent::Ready(connection())).await;
        assert_ne!(studio.remote_lock().generation(), old);
        studio.settle_remote_lists(old);
        assert!(
            !studio.remote_lock().lists_settled,
            "a stale settle is not the new connection's"
        );
        let current = studio.remote_lock().generation();
        studio.settle_remote_lists(current);
        assert!(studio.remote_lock().lists_settled);
    }

    /// The deadline arm alone: a reconnect that never wakes the publisher
    /// (the other reconnect tests wake the wait through `note_remote_surface`
    /// before the deadline, so they pass without this arm's generation check).
    #[tokio::test(start_paused = true)]
    async fn a_timer_firing_after_a_silent_reconnect_gives_the_new_connection_its_own_wait() {
        let deck = Deck::new(Some(board()));
        let studio = studio_over(&deck).await;
        let publishing = tokio::spawn({
            let studio = studio.clone();
            async move { studio.publish_remote_surface_once_listed().await }
        });
        let_tasks_run().await;
        tokio::time::advance(Duration::from_secs(1)).await;
        // Connection 2 begins one second in, with a surface due, and nothing
        // calls `notified()`: only connection 1's timer can wake the wait.
        let surface = studio.remote_surface();
        {
            let mut remote = studio.remote_lock();
            remote.forget_connection();
            assert!(remote.note(&surface));
        }
        // Connection 1's deadline (two seconds in) fires.
        tokio::time::advance(Duration::from_secs(1)).await;
        let_tasks_run().await;
        // Past connection 1's deadline, short of connection 2's own full wait, which began when
        // the timer noticed (2 s in) and ends at 4 s.
        tokio::time::advance(Duration::from_millis(1500)).await;
        let_tasks_run().await;
        assert!(
            deck.published().is_empty(),
            "connection 1's timer is not connection 2's timeout"
        );
        assert!(!studio.remote_lock().lists_settled);
        // Connection 2's own bound runs out: published as it is.
        tokio::time::advance(Duration::from_millis(600)).await;
        publishing.await.expect("the publish");
        assert_eq!(deck.published().len(), 1);
    }
}
