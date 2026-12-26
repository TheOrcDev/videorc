//! S3.1c: `smoke:sources`' cases (`scripts/smoke-source-reconciliation.mjs`,
//! the ledger's `logic` row) as a core test, and the pickers' words.

use serde_json::{Value, json};
use videorc_protocol::{Device, DeviceKind, DeviceStatus};

use super::*;

fn device(id: &str, name: &str, kind: DeviceKind) -> Device {
    Device {
        app: None,
        window_title: None,
        display_uuid: None,
        alternate_id: None,
        builtin: None,
        only_known_display: None,
        id: id.to_string(),
        name: name.to_string(),
        kind,
        status: DeviceStatus::Available,
        detail: None,
        width: None,
        height: None,
    }
}

fn devices() -> Vec<Device> {
    vec![
        device(
            "screen:screencapturekit:222",
            "Built-in Display",
            DeviceKind::Screen,
        ),
        device(
            "screen:screencapturekit:333",
            "Studio Monitor",
            DeviceKind::Screen,
        ),
        device("window:screencapturekit:111", "Editor", DeviceKind::Window),
        device(
            "camera:avfoundation-native:face-time",
            "FaceTime HD Camera",
            DeviceKind::Camera,
        ),
        device(
            "camera:avfoundation-native:desk",
            "Desk Camera",
            DeviceKind::Camera,
        ),
        device(
            "microphone:coreaudio:podcast",
            "Podcast Mic",
            DeviceKind::Microphone,
        ),
        device(
            "microphone:coreaudio:laptop",
            "Laptop Mic",
            DeviceKind::Microphone,
        ),
    ]
}

fn reconcile(sources: Value, devices: &[Device]) -> Value {
    reconcile_source_selection(&sources, devices, &ReconcileOptions::default())
}

fn reasons(previous: &Value, next: &Value) -> Vec<(&'static str, &'static str)> {
    source_selection_change_events(previous, next)
        .into_iter()
        .map(|event| (event.kind.as_str(), event.reason.as_str()))
        .collect()
}

const OLD: &str = r#"{
    "screenId": "screen-old", "screenName": "Built-in Display",
    "cameraId": "camera-old", "cameraName": "FaceTime HD Camera",
    "microphoneId": "mic-old", "microphoneName": "Podcast Mic"
}"#;

#[test]
fn a_stale_id_is_found_again_by_its_name() {
    let loaded: Value = serde_json::from_str(OLD).unwrap();
    let mut with_flag = loaded.clone();
    with_flag["testPattern"] = json!(false);
    let reloaded = reconcile(with_flag.clone(), &devices());
    assert_eq!(
        reloaded,
        json!({
            "screenId": "screen:screencapturekit:222",
            "screenName": "Built-in Display",
            "cameraId": "camera:avfoundation-native:face-time",
            "cameraName": "FaceTime HD Camera",
            "microphoneId": "microphone:coreaudio:podcast",
            "microphoneName": "Podcast Mic",
            "testPattern": false
        })
    );
    assert_eq!(
        reasons(&with_flag, &reloaded),
        vec![
            ("capture", "restored-by-name"),
            ("camera", "restored-by-name"),
            ("microphone", "restored-by-name")
        ]
    );
    assert_eq!(
        reconcile(loaded, &devices()),
        json!({
            "screenId": "screen:screencapturekit:222",
            "screenName": "Built-in Display",
            "cameraId": "camera:avfoundation-native:face-time",
            "cameraName": "FaceTime HD Camera",
            "microphoneId": "microphone:coreaudio:podcast",
            "microphoneName": "Podcast Mic"
        })
    );
}

#[test]
fn a_window_pick_wins_over_a_stale_screen() {
    assert_eq!(
        reconcile(
            json!({
                "windowId": "window:screencapturekit:111", "windowName": "Editor",
                "screenId": "screen-old", "screenName": "Built-in Display",
                "cameraId": "camera:avfoundation-native:desk", "cameraName": "Desk Camera",
                "microphoneId": "microphone:coreaudio:laptop", "microphoneName": "Laptop Mic"
            }),
            &devices()
        ),
        json!({
            "windowId": "window:screencapturekit:111",
            "windowName": "Editor",
            "cameraId": "camera:avfoundation-native:desk",
            "cameraName": "Desk Camera",
            "microphoneId": "microphone:coreaudio:laptop",
            "microphoneName": "Laptop Mic"
        })
    );
}

#[test]
fn a_missing_pick_stays_the_pick_while_a_stand_in_holds_its_place() {
    let missing = json!({
        "screenId": "missing-screen", "screenName": "Missing Display",
        "cameraId": "missing-camera", "cameraName": "Missing Camera",
        "microphoneId": "missing-mic", "microphoneName": "Missing Mic"
    });
    let next = reconcile(missing.clone(), &devices());
    assert_eq!(
        next,
        json!({
            "wantedScreenId": "missing-screen",
            "wantedScreenName": "Missing Display",
            "wantedCameraId": "missing-camera",
            "wantedCameraName": "Missing Camera",
            "screenId": "screen:screencapturekit:222",
            "screenName": "Built-in Display",
            "cameraId": "camera:avfoundation-native:face-time",
            "cameraName": "FaceTime HD Camera",
            "microphoneId": "microphone:coreaudio:podcast",
            "microphoneName": "Podcast Mic"
        })
    );
    let events = source_selection_change_events(&missing, &next);
    let summary: Vec<_> = events
        .iter()
        .map(|event| {
            (
                event.kind.as_str(),
                event.reason.as_str(),
                event.next_name.clone().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (
                "capture",
                "unavailable-selected",
                "Built-in Display".to_string()
            ),
            (
                "camera",
                "unavailable-selected",
                "FaceTime HD Camera".to_string()
            ),
            (
                "microphone",
                "unavailable-selected",
                "Podcast Mic".to_string()
            ),
        ]
    );
    // What a stand-in says, idle too (plan 213 E1).
    let stand_in = source_stand_in(&next, SourceKind::Capture, &devices()).unwrap();
    assert_eq!(
        stand_in_line(&stand_in),
        "Missing Display isn't connected · using Built-in Display"
    );
    let camera = source_stand_in(&next, SourceKind::Camera, &devices()).unwrap();
    assert_eq!(
        stand_in_line(&camera),
        "Missing Camera isn't connected · using FaceTime HD Camera"
    );
}

#[test]
fn an_unavailable_camera_is_kept_as_the_pick_with_nothing_in_its_place() {
    let unplugged: Vec<Device> = devices()
        .into_iter()
        .map(|mut item| {
            if item.kind == DeviceKind::Camera {
                item.status = DeviceStatus::Unavailable;
            }
            item
        })
        .collect();
    assert_eq!(
        reconcile(
            json!({
                "screenId": "screen:screencapturekit:222", "screenName": "Built-in Display",
                "cameraId": "camera:avfoundation-native:face-time", "cameraName": "FaceTime HD Camera",
                "microphoneId": "microphone:coreaudio:podcast", "microphoneName": "Podcast Mic"
            }),
            &unplugged
        ),
        json!({
            "wantedCameraId": "camera:avfoundation-native:face-time",
            "wantedCameraName": "FaceTime HD Camera",
            "screenId": "screen:screencapturekit:222",
            "screenName": "Built-in Display",
            "microphoneId": "microphone:coreaudio:podcast",
            "microphoneName": "Podcast Mic"
        })
    );
}

#[test]
fn camera_off_microphone_none_and_screen_none_survive_every_refresh() {
    let reversed: Vec<Device> = devices().into_iter().rev().collect();
    let camera_off = json!({
        "screenId": "screen:screencapturekit:222", "screenName": "Built-in Display",
        "cameraOff": true,
        "microphoneId": "microphone:coreaudio:podcast", "microphoneName": "Podcast Mic"
    });
    let off = reconcile(camera_off.clone(), &devices());
    assert_eq!(off, camera_off);
    assert!(reasons(&camera_off, &off).is_empty());
    assert_eq!(reconcile(off.clone(), &reversed), off);

    let microphone_none = json!({
        "screenId": "screen:screencapturekit:222", "screenName": "Built-in Display",
        "cameraId": "camera:avfoundation-native:face-time", "cameraName": "FaceTime HD Camera",
        "microphoneOff": true
    });
    let none = reconcile(microphone_none, &devices());
    assert_eq!(none.get("microphoneId"), None);
    assert_eq!(none["microphoneOff"], json!(true));
    assert_eq!(reconcile(none.clone(), &reversed), none);

    let capture_none = json!({
        "captureOff": true,
        "cameraId": "camera:avfoundation-native:face-time", "cameraName": "FaceTime HD Camera",
        "microphoneId": "microphone:coreaudio:podcast", "microphoneName": "Podcast Mic"
    });
    let none = reconcile(capture_none.clone(), &devices());
    assert_eq!(none.get("screenId"), None);
    assert_eq!(none.get("windowId"), None);
    assert_eq!(none["captureOff"], json!(true));
    assert!(reasons(&capture_none, &none).is_empty());
    assert_eq!(reconcile(none.clone(), &reversed), none);
}

#[test]
fn a_profile_that_never_chose_gets_the_first_camera_and_the_test_pattern_holds() {
    let legacy = json!({
        "screenId": "screen:screencapturekit:222", "screenName": "Built-in Display",
        "microphoneId": "microphone:coreaudio:podcast", "microphoneName": "Podcast Mic"
    });
    assert_eq!(
        reconcile(legacy, &devices())["cameraId"],
        json!("camera:avfoundation-native:face-time")
    );
    // The diagnostic pattern keeps the screen empty on every refresh.
    let pattern = reconcile(
        json!({ "testPattern": true, "cameraOff": true, "microphoneOff": true }),
        &devices(),
    );
    assert_eq!(
        pattern,
        json!({ "testPattern": true, "cameraOff": true, "microphoneOff": true })
    );
    // No device list yet changes nothing.
    let unknown = json!({ "screenId": "screen-old" });
    assert_eq!(reconcile(unknown.clone(), &[]), unknown);
    // A window is never the default (F-013).
    let windows_only = vec![device(
        "window:screencapturekit:1",
        "loginwindow",
        DeviceKind::Window,
    )];
    assert_eq!(reconcile(json!({}), &windows_only), json!({}));
}

#[test]
fn fallback_microphone_rows_migrate_to_the_native_device() {
    let rows = vec![
        device(
            "microphone:avfoundation:2",
            "Shure MV7+",
            DeviceKind::Microphone,
        ),
        device(
            "microphone:coreaudio:shure",
            "Shure MV7+",
            DeviceKind::Microphone,
        ),
    ];
    let migrated = reconcile(
        json!({ "microphoneId": "microphone:avfoundation:2", "microphoneName": "Fallback - Shure MV7+" }),
        &rows,
    );
    assert_eq!(
        migrated["microphoneId"],
        json!("microphone:coreaudio:shure")
    );
    assert_eq!(migrated["microphoneName"], json!("Shure MV7+"));
    assert_eq!(
        reconcile(json!({}), &rows)["microphoneId"],
        json!("microphone:coreaudio:shure")
    );
    let only = reconcile(
        json!({ "microphoneId": "microphone:avfoundation:2", "microphoneName": "Shure MV7+" }),
        &rows[..1],
    );
    assert_eq!(only["microphoneId"], json!("microphone:avfoundation:2"));
}

#[test]
fn a_held_stand_in_stays_during_a_session_and_a_disconnected_camera_keeps_its_place() {
    let standing = reconcile(
        json!({ "screenId": "gone", "screenName": "Gone" }),
        &devices(),
    );
    let held = reconcile_source_selection(
        &standing,
        &devices(),
        &ReconcileOptions {
            hold_stand_ins: true,
            ..ReconcileOptions::default()
        },
    );
    assert_eq!(held["screenId"], json!("screen:screencapturekit:222"));
    assert_eq!(held["wantedScreenId"], json!("gone"));
    let unplugged: Vec<Device> = devices()
        .into_iter()
        .filter(|item| item.kind != DeviceKind::Camera)
        .collect();
    let kept = reconcile_source_selection(
        &json!({ "cameraId": "camera:avfoundation-native:desk", "cameraName": "Desk Camera" }),
        &unplugged,
        &ReconcileOptions {
            disconnected_camera_id: Some("camera:avfoundation-native:desk".into()),
            ..ReconcileOptions::default()
        },
    );
    assert_eq!(kept["cameraId"], json!("camera:avfoundation-native:desk"));
    assert_eq!(kept.get("wantedCameraId"), None);
}

#[test]
fn the_builders_write_one_kind_and_merge_keeps_the_rest() {
    let list = devices();
    let capture = capture_picker_devices(&list);
    assert_eq!(capture.len(), 3);
    let current = json!({
        "testPattern": true, "app": { "bundleId": "com.figma.Desktop" },
        "wantedScreenId": "gone", "cameraId": "camera:avfoundation-native:desk"
    });
    let window = build_capture_sources(&current, &capture, Some("window:screencapturekit:111"));
    assert_eq!(
        window,
        json!({
            "windowId": "window:screencapturekit:111", "windowName": "Editor",
            "testPattern": false, "cameraId": "camera:avfoundation-native:desk"
        })
    );
    let none = build_capture_sources(&current, &capture, None);
    assert_eq!(none["captureOff"], json!(true));
    let cameras = camera_picker_devices(&list);
    let off = build_camera_sources(&window, &cameras, None);
    assert_eq!(off["cameraOff"], json!(true));
    assert_eq!(off.get("cameraId"), None);
    let on = build_camera_sources(&off, &cameras, Some("camera:avfoundation-native:face-time"));
    assert_eq!(on["cameraName"], json!("FaceTime HD Camera"));
    assert_eq!(on.get("cameraOff"), None);
    // Only the camera's fields land on a newer selection.
    let newer = json!({ "screenId": "screen:screencapturekit:333", "cameraOff": true });
    assert_eq!(
        merge_source_kind(&newer, &on, SourceKind::Camera),
        json!({
            "screenId": "screen:screencapturekit:333",
            "cameraId": "camera:avfoundation-native:face-time",
            "cameraName": "FaceTime HD Camera"
        })
    );
}

#[test]
fn the_pickers_say_every_state() {
    let list = devices();
    let capture = capture_picker_devices(&list);
    let input = |value: Option<&str>, pending: bool| PickerInput {
        kind: SourceKind::Capture,
        devices: capture.clone(),
        value: value.map(str::to_string),
        selected_name: None,
        selected_device: None,
        discovery_pending: pending,
        none_label: Some("None"),
        selection_label: None,
        group_by_kind: true,
    };
    let view = picker_view(&input(Some("window:screencapturekit:111"), false));
    assert_eq!(view.label, "Editor");
    let headings: Vec<&str> = view
        .items
        .iter()
        .filter(|item| !item.heading.is_empty())
        .map(|item| item.heading.as_str())
        .collect();
    assert_eq!(headings, vec!["Screens", "Windows"]);
    assert_eq!(view.items[0].label, "None");
    assert!(!view.items[0].selected);
    assert!(
        view.items
            .iter()
            .any(|item| item.selected && item.label == "Editor")
    );
    assert_eq!(picker_view(&input(None, false)).label, "None");
    let pending = picker_view(&PickerInput {
        devices: Vec::new(),
        ..input(None, true)
    });
    assert_eq!(pending.label, "Finding screens and windows…");
    assert!(pending.placeholder);
    assert_eq!(pending.list_status, "Finding screens and windows…");
    let gone = picker_view(&PickerInput {
        selected_name: Some("Studio Display".into()),
        ..input(Some("screen:gone"), false)
    });
    assert_eq!(
        (gone.label.as_str(), gone.status.as_str()),
        ("Studio Display", "Not found")
    );
    assert!(gone.items[1].disabled && gone.items[1].selected);
    let pattern = picker_view(&PickerInput {
        selection_label: Some("Test pattern"),
        ..input(None, false)
    });
    assert_eq!(pattern.label, "Test pattern");
}

#[test]
fn a_scene_that_shows_a_source_turned_off_says_so() {
    let visual = |sources: Value| json!({ "layout": { "layoutPreset": "screen-camera" }, "sources": sources });
    let both = visual(json!({ "captureOff": true, "cameraOff": true }));
    let (screen, camera) = scene_sources_turned_off(&both, &devices());
    assert_eq!(
        scene_source_off_blocked_reason(screen, camera),
        Some(source_off_copy::BOTH)
    );
    let camera_only = visual(json!({
        "screenId": "screen:screencapturekit:222", "cameraOff": true
    }));
    let (screen, camera) = scene_sources_turned_off(&camera_only, &devices());
    assert_eq!(
        scene_source_off_blocked_reason(screen, camera),
        Some(source_off_copy::CAMERA)
    );
    let fine =
        visual(json!({ "testPattern": true, "cameraId": "camera:avfoundation-native:desk" }));
    let (screen, camera) = scene_sources_turned_off(&fine, &devices());
    assert_eq!(scene_source_off_blocked_reason(screen, camera), None);
}

#[test]
fn the_smoke_harness_withholds_the_first_devices_but_finds_a_remembered_pick() {
    let options = ReconcileOptions {
        withhold_defaults: true,
        ..ReconcileOptions::default()
    };
    assert_eq!(
        reconcile_source_selection(&json!({}), &devices(), &options),
        json!({})
    );
    let remembered = reconcile_source_selection(
        &json!({ "cameraId": "camera-old", "cameraName": "Desk Camera" }),
        &devices(),
        &options,
    );
    assert_eq!(
        remembered["cameraId"],
        json!("camera:avfoundation-native:desk")
    );
}

#[test]
fn a_withheld_run_that_allows_the_default_screen_takes_only_the_first_display() {
    // #2786: a Windows smoke profile. The D3D11 session draws the scene the
    // Studio committed, so a screenless first scene records black.
    let windows_devices = vec![
        device("window:screencapturekit:111", "Editor", DeviceKind::Window),
        device(
            "screen:dxgi:0000000000012d99:0",
            "Display 2",
            DeviceKind::Screen,
        ),
        device(
            "camera:windows-dshow:43616d",
            "Cam Link 4K",
            DeviceKind::Camera,
        ),
        device(
            "microphone:windows-dshow:6d6963",
            "Desk Mic",
            DeviceKind::Microphone,
        ),
    ];
    let options = ReconcileOptions {
        withhold_defaults: true,
        allow_default_screen: true,
        ..ReconcileOptions::default()
    };
    let next = reconcile_source_selection(&json!({}), &windows_devices, &options);
    assert_eq!(next["screenId"], json!("screen:dxgi:0000000000012d99:0"));
    assert_eq!(next.get("windowId"), None);
    assert_eq!(next.get("cameraId"), None);
    assert_eq!(next.get("microphoneId"), None);
}

#[test]
fn a_reopened_window_is_found_again_at_record_and_never_becomes_another() {
    let sources = json!({ "windowId": "window:screencapturekit:111", "windowName": "Editor" });
    // Live on that id: no read.
    assert!(!should_refresh_window_list_before_start(
        &sources,
        Some(&json!({ "state": "live", "sourceId": "window:screencapturekit:111" }))
    ));
    assert!(should_refresh_window_list_before_start(&sources, None));
    assert!(!should_refresh_window_list_before_start(
        &json!({ "screenId": "screen:screencapturekit:1" }),
        None
    ));
    let reopened = vec![
        device("window:screencapturekit:999", "Editor", DeviceKind::Window),
        device("screen:screencapturekit:1", "Editor", DeviceKind::Screen),
    ];
    assert_eq!(
        rebind_remembered_window(&sources, &reopened),
        Some(("window:screencapturekit:999".into(), "Editor".into()))
    );
    // Listed under its own id: nothing to rebind; no match: the pick stays.
    assert_eq!(rebind_remembered_window(&sources, &devices()), None);
    let other = vec![device(
        "window:screencapturekit:5",
        "Notes",
        DeviceKind::Window,
    )];
    assert_eq!(rebind_remembered_window(&sources, &other), None);
}

/// Warchief, 2026-12-04: with no desktop portal the backend lists its two
/// entries unavailable, with why. "Share a screen" shows them off with that
/// reason instead of macOS's "Check Screen Recording in System Settings".
#[test]
fn share_choices_keep_unavailable_portal_entries_with_their_reason() {
    let reason = "Portal screen capture is unavailable: no desktop portal is running.";
    let portal = |id: &str, name: &str, kind: DeviceKind, status: DeviceStatus| Device {
        status,
        detail: Some(reason.to_string()),
        ..device(id, name, kind)
    };
    let missing = [
        portal(
            PORTAL_MONITOR_SOURCE_ID,
            "Screen (portal)",
            DeviceKind::Screen,
            DeviceStatus::Unavailable,
        ),
        portal(
            PORTAL_WINDOW_SOURCE_ID,
            "Window (portal)",
            DeviceKind::Window,
            DeviceStatus::Unavailable,
        ),
    ];
    assert!(capture_picker_devices(&missing).is_empty());
    let choices = share_choices(&missing);
    assert_eq!(
        choices
            .picks
            .iter()
            .map(|pick| (pick.name.as_str(), pick.available))
            .collect::<Vec<_>>(),
        [("Screen (portal)", false), ("Window (portal)", false)]
    );
    assert_eq!(choices.unavailable_reason.as_deref(), Some(reason));

    // A running portal: the entries can be picked and nothing is explained.
    let running = [
        portal(
            PORTAL_MONITOR_SOURCE_ID,
            "Screen (portal)",
            DeviceKind::Screen,
            DeviceStatus::Available,
        ),
        portal(
            PORTAL_WINDOW_SOURCE_ID,
            "Window (portal)",
            DeviceKind::Window,
            DeviceStatus::Available,
        ),
    ];
    let choices = share_choices(&running);
    assert!(choices.picks.iter().all(|pick| pick.available));
    assert_eq!(choices.unavailable_reason, None);

    // No portal entries at all (macOS without sources): nothing to share.
    assert_eq!(share_choices(&[]), ShareChoices::default());
}

#[test]
fn twin_cameras_each_get_their_own_picker_entry_and_never_guess_on_ambiguous_name() {
    let twin_1 = device(
        "camera:windows-dshow:5553422043616d657261~1111111111111111",
        "USB Camera (1) · USB port 2800b706",
        DeviceKind::Camera,
    );
    let twin_2 = device(
        "camera:windows-dshow:5553422043616d657261~2222222222222222",
        "USB Camera (2) · USB port 3a11c902",
        DeviceKind::Camera,
    );
    let listed = [twin_1.clone(), twin_2.clone()];
    let cameras = camera_picker_devices(&listed);

    // Picking either twin writes its own id and label.
    let pick_2 = build_camera_sources(&json!({}), &cameras, Some(&twin_2.id));
    assert_eq!(pick_2["cameraId"], json!(twin_2.id));
    assert_eq!(pick_2["cameraName"], json!(twin_2.name));

    let view = picker_view(&PickerInput {
        kind: SourceKind::Camera,
        devices: cameras.clone(),
        value: Some(twin_2.id.clone()),
        selected_name: Some(twin_2.name.clone()),
        selected_device: None,
        discovery_pending: false,
        none_label: Some("Off"),
        selection_label: None,
        group_by_kind: false,
    });
    assert_eq!(view.label, "USB Camera (2) · USB port 3a11c902");
    assert_eq!(view.items[1].label, "USB Camera (1) · USB port 2800b706");
    assert_eq!(view.items[2].label, "USB Camera (2) · USB port 3a11c902");
    assert!(view.items[2].selected && !view.items[1].selected);

    // Defensive fallback: if two raw cameras share an identical name, the
    // picker still gives them distinct labels.
    let raw_1 = device("camera:1", "USB Camera", DeviceKind::Camera);
    let raw_2 = device("camera:2", "USB Camera", DeviceKind::Camera);
    let raw_list = [raw_1, raw_2];
    let raw_view = picker_view(&PickerInput {
        kind: SourceKind::Camera,
        devices: camera_picker_devices(&raw_list),
        value: Some("camera:2".into()),
        selected_name: None,
        selected_device: None,
        discovery_pending: false,
        none_label: Some("Off"),
        selection_label: None,
        group_by_kind: false,
    });
    assert_eq!(raw_view.label, "USB Camera (2)");
    assert_eq!(raw_view.items[1].label, "USB Camera (1)");
    assert_eq!(raw_view.items[2].label, "USB Camera (2)");

    // Ambiguous name fallback is refused: a saved old Windows hex id never
    // silently resolves to a twin, and a missing twin id never falls back by
    // name to the other twin.
    assert_eq!(
        crate::scenes::model::find_remembered_source(
            Some("camera:windows-dshow:5553422043616d657261"),
            Some("USB Camera"),
            &cameras,
            None,
        ),
        None
    );
    assert_eq!(
        crate::scenes::model::find_remembered_source(
            Some("camera:windows-dshow:5553422043616d657261~3333333333333333"),
            Some("USB Camera (1) · USB port 2800b706"),
            &cameras,
            None,
        ),
        None
    );
    let raw_refs = camera_picker_devices(&raw_list);
    assert_eq!(
        crate::scenes::model::find_remembered_source(
            Some("camera:missing"),
            Some("USB Camera"),
            &raw_refs,
            None,
        ),
        None
    );
}

#[test]
fn plugging_or_unplugging_a_twin_keeps_the_same_camera_and_reopened_windows_stay_windows() {
    let with_alt = |id: &str, name: &str, alt: Option<&str>| Device {
        alternate_id: alt.map(str::to_string),
        ..device(id, name, DeviceKind::Camera)
    };
    const LEG: &str = "camera:windows-dshow:5553422043616d657261";
    const T1: &str = "camera:windows-dshow:5553422043616d657261~1111111111111111";
    const T2: &str = "camera:windows-dshow:5553422043616d657261~2222222222222222";
    let brio = device("camera:windows-dshow:4252494f", "BRIO", DeviceKind::Camera);

    // 1. Running Windows "USB Camera" alone -> plug in twin 2: keeps twin 1, never jumps to BRIO.
    let before = vec![brio.clone(), with_alt(LEG, "USB Camera", Some(T1))];
    let picked = reconcile(
        json!({"cameraId": LEG, "cameraName": "USB Camera"}),
        &before,
    );
    let after_plug = vec![
        brio.clone(),
        with_alt(T1, "USB Camera (1)", Some(LEG)),
        with_alt(T2, "USB Camera (2)", None),
    ];
    let next = reconcile(picked, &after_plug);
    assert_eq!(next["cameraId"], json!(T1));

    // 2. Picked twin 2 -> unplug twin 1 (even on fresh restart where twin 2 is listed as LEG
    //    with alternate_id = T2): keeps twin 2, never jumps to BRIO.
    let twin2_alone = vec![brio.clone(), with_alt(LEG, "USB Camera", Some(T2))];
    let next_unplug = reconcile(
        json!({"cameraId": T2, "cameraName": "USB Camera (2)"}),
        &twin2_alone,
    );
    assert_eq!(next_unplug["cameraId"], json!(LEG));

    //    A scene saved with twin 2 NEVER matches twin 1 when twin 1 is alone!
    let twin1_alone = vec![brio, with_alt(LEG, "USB Camera", Some(T1))];
    let wrong_twin = crate::scenes::model::find_remembered_source(
        Some(T2),
        Some("USB Camera (2)"),
        &camera_picker_devices(&twin1_alone),
        None,
    );
    assert_eq!(wrong_twin, None);

    // 3. Linux: picked twin 2 (by-path) -> unplug twin 1 (twin 2 now listed as by-id with
    //    alternate_id = by-path): keeps twin 2, never jumps to FaceTime.
    let lid = device("camera:linux-v4l2:aa", "FaceTime", DeviceKind::Camera);
    let next_linux = reconcile(
        json!({"cameraId": "camera:linux-v4l2:bb", "cameraName": "USB Camera (2) · USB 1-3"}),
        &[
            lid,
            with_alt(
                "camera:linux-v4l2:cc",
                "USB Camera",
                Some("camera:linux-v4l2:bb"),
            ),
        ],
    );
    assert_eq!(next_linux["cameraId"], json!("camera:linux-v4l2:cc"));

    // 4. Reopened window with a common title ("Terminal") still matches a window,
    //    never falling back to the whole display.
    let win = |id: &str| device(id, "Terminal", DeviceKind::Window);
    let screen = device("screen:screencapturekit:1", "Display", DeviceKind::Screen);
    let next_win = reconcile(
        json!({"windowId": "window:screencapturekit:9", "windowName": "Terminal"}),
        &[
            screen,
            win("window:screencapturekit:20"),
            win("window:screencapturekit:21"),
        ],
    );
    assert_eq!(next_win["windowId"], json!("window:screencapturekit:20"));
    assert!(next_win.get("screenId").is_none());

    // 5. During a show, plugging in a twin shifts the listed id from LEG to T1
    //    (with alternate_id = LEG). scene_source_gaps must still see no gap so
    //    scene cards stay enabled and switching scenes keeps sending LEG.
    let show_visual = json!({
        "layout": { "layoutPreset": "camera-only", "arrangementMode": "preset" },
        "sources": { "cameraId": LEG, "cameraName": "USB Camera" }
    });
    assert_eq!(
        crate::scenes::model::scene_source_gaps(&show_visual, &after_plug),
        vec![]
    );

    // 6. Linux by-path alternate_id checks base camera name when a saved name
    //    is present: a scene saved with "USB Camera (1) · USB 1-2.1" in port A
    //    matches "USB Camera" alone in port A, never a different camera
    //    ("Logitech StreamCam") now sitting in port A.
    let by_path_a =
        "camera:linux-v4l2:2f6465762f76346c2f62792d706174682f7063692d7573622d303a322e31";
    let streamcam_in_a = vec![with_alt(
        "camera:linux-v4l2:2f6465762f76346c2f62792d69642f73747265616d63616d",
        "Logitech StreamCam",
        Some(by_path_a),
    )];
    let usb_cam_in_a = vec![with_alt(
        "camera:linux-v4l2:2f6465762f76346c2f62792d69642f7573622d63616d",
        "USB Camera",
        Some(by_path_a),
    )];
    let saved_port_a_visual = json!({
        "layout": { "layoutPreset": "camera-only", "arrangementMode": "preset" },
        "sources": {
            "cameraId": by_path_a,
            "cameraName": "USB Camera (1) · USB 1-2.1"
        }
    });
    assert!(
        crate::scenes::model::find_remembered_source(
            Some(by_path_a),
            Some("USB Camera (1) · USB 1-2.1"),
            &streamcam_in_a.iter().collect::<Vec<_>>(),
            None,
        )
        .is_none()
    );
    assert_eq!(
        crate::scenes::model::scene_source_gaps(&saved_port_a_visual, &streamcam_in_a).len(),
        1
    );
    assert_eq!(
        crate::scenes::model::find_remembered_source(
            Some(by_path_a),
            Some("USB Camera (1) · USB 1-2.1"),
            &usb_cam_in_a.iter().collect::<Vec<_>>(),
            None,
        )
        .map(|d| d.name.as_str()),
        Some("USB Camera")
    );
    assert_eq!(
        crate::scenes::model::scene_source_gaps(&saved_port_a_visual, &usb_cam_in_a),
        vec![]
    );
}

#[test]
fn twin_camera_id_changes_keep_background_and_look_for_windows_and_linux() {
    use crate::studio::camera_background::{
        ResolvedCameraBackground, camera_output_layout, read_camera_background,
        save_camera_background,
    };
    use crate::studio::settings::StudioSettings;

    const WIN_LEG: &str = "camera:windows-dshow:5553422043616d657261";
    const WIN_T1: &str = "camera:windows-dshow:5553422043616d657261~1111111111111111";
    const WIN_T2: &str = "camera:windows-dshow:5553422043616d657261~2222222222222222";
    const LIN_BY_ID: &str = "camera:linux-v4l2:2f6465762f76346c2f62792d69642f7573622d63616d";
    const LIN_BY_PATH_1: &str =
        "camera:linux-v4l2:2f6465762f76346c2f62792d706174682f7063692d7573622d303a32";
    const LIN_BY_PATH_2: &str =
        "camera:linux-v4l2:2f6465762f76346c2f62792d706174682f7063692d7573622d303a33";

    let cam = |id: &str, name: &str, alt: Option<&str>| Device {
        alternate_id: alt.map(str::to_string),
        ..device(id, name, DeviceKind::Camera)
    };
    let blur = json!({"mode": "blur", "blurPct": 60, "edges": "balanced"});
    let off = json!({"mode": "off", "blurPct": 60, "edges": "balanced"});
    let look = json!({"brightness": 0.2, "contrast": 1.1, "saturation": 0.9});
    let layout = json!({"layoutPreset": "camera-only"});

    let load = |doc: Value| StudioSettings::load(Some(&Value::String(doc.to_string())));

    // Cases 1 & 2 (Windows LEG <-> T1 and Linux by-id <-> by-path):
    // Saving blur on `saved` (even if `now` had an older Off) keeps the blur
    // under `now`, `saved`, and twin 2 (fail-closed same-name rule). Turning
    // Off on twin 2 sticks for twin 2 while leaving twin 1 blurred. Looks still
    // move only for the linked twin and are never inherited by twin 2.
    for (saved, now, twin2, now_name, twin2_name) in [
        (WIN_LEG, WIN_T1, WIN_T2, "USB Camera (1)", "USB Camera (2)"),
        (WIN_T1, WIN_LEG, WIN_T2, "USB Camera", "USB Camera (2)"),
        (
            LIN_BY_ID,
            LIN_BY_PATH_1,
            LIN_BY_PATH_2,
            "USB Camera (1) · USB 1-2",
            "USB Camera (2) · USB 1-3",
        ),
        (
            LIN_BY_PATH_1,
            LIN_BY_ID,
            LIN_BY_PATH_2,
            "USB Camera",
            "USB Camera (2) · USB 1-3",
        ),
    ] {
        let before_devices = vec![cam(saved, "USB Camera", None)];
        let bgs = save_camera_background(
            Some(&json!({ now: off })),
            &before_devices,
            saved,
            None,
            &blur,
        )
        .unwrap();
        let mut settings = load(json!({
            "cameraBackgrounds": bgs,
            "cameraLooks": { saved: look },
            "cameraBackgroundMigration": 1
        }));
        let devices = vec![
            cam(now, now_name, Some(saved)),
            cam(twin2, twin2_name, None),
        ];
        let before = json!({"cameraId": saved, "cameraName": "USB Camera"});
        let next = reconcile(before.clone(), &devices);
        assert_eq!(next["cameraId"], json!(now));

        // Reconcile moves `cameraLooks`; `cameraBackgrounds` resolves via Read.
        assert!(settings.move_camera_settings_on_reconcile(&before, &next, &devices));
        let out = camera_output_layout(
            &layout,
            next["cameraId"].as_str(),
            None,
            false,
            &settings,
            &devices,
        );
        assert_eq!(out["cameraBackground"]["mode"], json!("blur"));
        assert_eq!(out["cameraLook"]["brightness"], json!(0.2));

        // Under the fail-closed rule, twin 2 without its own Off starts with
        // the blur of its identical camera, and never inherits twin 1's look.
        let resolved = settings.with_camera_aliases_resolved(&devices);
        let out_t2 = camera_output_layout(&layout, Some(twin2), None, false, &resolved, &devices);
        assert_eq!(out_t2["cameraBackground"]["mode"], json!("blur"));
        assert!(out_t2.get("cameraLook").is_none());

        // Turning Off on twin 2 sticks for twin 2 while twin 1 stays blurred.
        let after_t2_off = save_camera_background(
            settings.get("cameraBackgrounds"),
            &devices,
            twin2,
            None,
            &off,
        )
        .unwrap();
        assert!(matches!(
            read_camera_background(Some(twin2), None, &devices, Some(&after_t2_off)),
            ResolvedCameraBackground::CoveredOff(_)
        ));
        assert!(matches!(
            read_camera_background(Some(now), None, &devices, Some(&after_t2_off)),
            ResolvedCameraBackground::Effect(_)
        ));

        // Case 3 (read-only lookup): a saved scene referencing `saved` still
        // finds `now`'s blur and look.
        let out_saved =
            camera_output_layout(&layout, Some(saved), None, false, &resolved, &devices);
        assert_eq!(out_saved["cameraBackground"]["mode"], json!("blur"));
        assert_eq!(out_saved["cameraLook"]["brightness"], json!(0.2));
    }

    // User turns blur off on the active id while twin is linked: stays off on
    // both ids of that camera.
    for (saved, now) in [(WIN_LEG, WIN_T1), (LIN_BY_ID, LIN_BY_PATH_1)] {
        let devices = vec![cam(now, "USB Camera (1)", Some(saved))];
        let bgs = save_camera_background(None, &devices, saved, None, &blur).unwrap();
        let bgs = save_camera_background(Some(&bgs), &devices, now, None, &off).unwrap();
        let settings = load(json!({
            "cameraBackgrounds": bgs,
            "cameraBackgroundMigration": 1
        }));
        assert!(
            camera_output_layout(&layout, Some(now), None, false, &settings, &devices)
                .get("cameraBackground")
                .is_none()
        );
        assert!(
            camera_output_layout(&layout, Some(saved), None, false, &settings, &devices)
                .get("cameraBackground")
                .is_none()
        );
    }

    // Case 4 (Windows & Linux): app started with both twins already plugged in
    // (neither has `alternate_id`). Reconcile picks twin 1; BOTH twin 1 and
    // twin 2 keep the blur (even if the user picks twin 2 by hand).
    for (saved, t1, t2, t1_name, t2_name) in [
        (WIN_LEG, WIN_T1, WIN_T2, "USB Camera (1)", "USB Camera (2)"),
        (
            LIN_BY_ID,
            LIN_BY_PATH_1,
            LIN_BY_PATH_2,
            "USB Camera (1) · USB 1-2",
            "USB Camera (2) · USB 1-3",
        ),
    ] {
        let solo = vec![cam(saved, "USB Camera", None)];
        let bgs = save_camera_background(None, &solo, saved, None, &blur).unwrap();
        let mut settings = load(json!({
            "cameraBackgrounds": bgs,
            "cameraLooks": { saved: look },
            "cameraBackgroundMigration": 1
        }));
        let devices = vec![cam(t1, t1_name, None), cam(t2, t2_name, None)];
        let before = json!({"cameraId": saved, "cameraName": "USB Camera"});
        let next = reconcile(before.clone(), &devices);
        assert_eq!(next["cameraId"], json!(t1));
        assert!(settings.move_camera_settings_on_reconcile(&before, &next, &devices));
        let out = camera_output_layout(
            &layout,
            next["cameraId"].as_str(),
            None,
            false,
            &settings,
            &devices,
        );
        assert_eq!(out["cameraBackground"]["mode"], json!("blur"));
        assert_eq!(out["cameraLook"]["brightness"], json!(0.2));
        // Picking twin 2 by hand keeps the blur too.
        let out_t2 = camera_output_layout(&layout, Some(t2), None, false, &settings, &devices);
        assert_eq!(out_t2["cameraBackground"]["mode"], json!("blur"));
        assert!(out_t2.get("cameraLook").is_none());
    }

    // Linux: an old `off` stored under a USB port (`by-path`) from a previous
    // camera does not cover a different camera's `by-id`, so the new camera's
    // blur stays active under both its `by-id` and its port id.
    let c920_by_id = "camera:linux-v4l2:2f6465762f76346c2f62792d69642f63393230";
    let brio_by_id = "camera:linux-v4l2:2f6465762f76346c2f62792d69642f6272696f";
    let c920_devices = vec![cam(c920_by_id, "Logitech C920", Some(LIN_BY_PATH_1))];
    let settings = load(json!({
        "cameraBackgrounds": {
            c920_by_id: blur,
            LIN_BY_PATH_1: off
        },
        "cameraBackgroundMigration": 1
    }));
    assert_eq!(
        camera_output_layout(
            &layout,
            Some(c920_by_id),
            None,
            false,
            &settings,
            &c920_devices
        )["cameraBackground"]["mode"],
        json!("blur")
    );
    assert_eq!(
        camera_output_layout(
            &layout,
            Some(LIN_BY_PATH_1),
            None,
            false,
            &settings,
            &c920_devices
        )["cameraBackground"]["mode"],
        json!("blur")
    );

    // Linux mid-show: camera runs under port id with blur while `by-id` holds
    // an old Off; twin unplugs so camera is listed as `by-id` with `alt = port`.
    // The old Off on `by-id` does not cover `{by-id, port}`, so the blur stays
    // active under both ids!
    {
        let on_air_devices = vec![cam(c920_by_id, "Logitech C920", Some(LIN_BY_PATH_1))];
        let settings = load(json!({
            "cameraBackgrounds": {
                c920_by_id: { "mode": "off", "blurPct": 60, "edges": "balanced", "coversIds": [c920_by_id] },
                LIN_BY_PATH_1: { "mode": "blur", "blurPct": 60, "edges": "balanced", "cameraName": "Logitech C920" }
            },
            "cameraBackgroundMigration": 1
        }));
        assert_eq!(
            camera_output_layout(
                &layout,
                Some(LIN_BY_PATH_1),
                None,
                false,
                &settings,
                &on_air_devices
            )["cameraBackground"]["mode"],
            json!("blur")
        );
        assert_eq!(
            camera_output_layout(
                &layout,
                Some(c920_by_id),
                None,
                false,
                &settings,
                &on_air_devices
            )["cameraBackground"]["mode"],
            json!("blur")
        );
    }

    // Linux: BRIO without a look of its own sitting in a USB port that holds
    // another camera's look does not inherit the port's look.
    {
        let settings = load(json!({
            "cameraLooks": { LIN_BY_PATH_1: look },
            "cameraBackgroundMigration": 1
        }));
        let devices = vec![cam(brio_by_id, "BRIO", Some(LIN_BY_PATH_1))];
        let resolved = settings.with_camera_aliases_resolved(&devices);
        assert!(
            camera_output_layout(&layout, Some(brio_by_id), None, false, &resolved, &devices)
                .get("cameraLook")
                .is_none()
        );
    }
}

#[test]
fn exhaustive_twin_camera_background_rule_never_leaks_plain_room() {
    use std::collections::{BTreeMap, BTreeSet, HashSet};

    use crate::studio::camera_background::{
        ResolvedCameraBackground, camera_output_layout, read_camera_background,
        save_camera_background,
    };
    use crate::studio::settings::StudioSettings;

    const WIN_LEG: &str = "camera:windows-dshow:5553422043616d657261";
    const WIN_T1: &str = "camera:windows-dshow:5553422043616d657261~1111111111111111";
    const WIN_T2: &str = "camera:windows-dshow:5553422043616d657261~2222222222222222";
    const LIN_BY_ID_AB: &str = "camera:linux-v4l2:2f6465762f76346c2f62792d69642f7573622d63616d";
    const LIN_BY_ID_X: &str = "camera:linux-v4l2:2f6465762f76346c2f62792d69642f6272696f";
    const LIN_BY_PATH_1: &str =
        "camera:linux-v4l2:2f6465762f76346c2f62792d706174682f7063692d7573622d303a32";
    const LIN_BY_PATH_2: &str =
        "camera:linux-v4l2:2f6465762f76346c2f62792d706174682f7063692d7573622d303a33";

    #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
    enum Os {
        Win,
        Lin,
    }

    #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
    enum Cam {
        A,
        B,
        X,
    }

    #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
    enum Choice {
        Blur,
        Off,
    }

    #[derive(Clone, PartialEq, Eq, Hash, Debug)]
    struct StoredEntry {
        mode: Choice,
        camera_name: Option<String>,
        covers: Option<Vec<String>>,
    }

    #[derive(Clone, PartialEq, Eq, Hash, Debug)]
    struct State {
        at: Vec<u8>,
        solo: Option<Cam>,
        seen: Vec<(Cam, String)>,
        use_id: Option<String>,
        use_name: Option<String>,
        use_cam: Option<Cam>,
        show: bool,
        saved: Vec<(String, StoredEntry)>,
        hist: Vec<(Vec<String>, Choice, Cam)>,
    }

    let blur_val = json!({"mode": "blur", "blurPct": 70, "edges": "balanced"});
    let off_val = json!({"mode": "off", "blurPct": 70, "edges": "balanced"});
    let layout = json!({"layoutPreset": "camera-only"});

    let lone_id = |os: Os, c: Cam| -> &'static str {
        match (os, c) {
            (Os::Win, Cam::A | Cam::B) => WIN_LEG,
            (Os::Lin, Cam::A | Cam::B) => LIN_BY_ID_AB,
            (_, Cam::X) => LIN_BY_ID_X,
        }
    };
    let model_name = |c: Cam| -> &'static str {
        match c {
            Cam::A | Cam::B => "USB Camera",
            Cam::X => "Logitech BRIO",
        }
    };
    let port_id = |os: Os, p: u8| -> &'static str {
        match (os, p) {
            (Os::Win, 1) => WIN_T1,
            (Os::Win, 2) => WIN_T2,
            (Os::Lin, 1) => LIN_BY_PATH_1,
            (Os::Lin, 2) => LIN_BY_PATH_2,
            _ => unreachable!(),
        }
    };

    let listing = |os: Os,
                   cams: &[Cam],
                   at: &[u8],
                   solo: Option<Cam>,
                   seen: &[(Cam, String)]|
     -> Vec<(Device, Cam)> {
        let twins_present = cams
            .iter()
            .enumerate()
            .filter(|(i, c)| at[*i] != 0 && **c != Cam::X)
            .count();
        let mut out = Vec::new();
        let mut twin_idx = 0usize;
        for (i, &c) in cams.iter().enumerate() {
            let p = at[i];
            if p == 0 {
                continue;
            }
            let pid = port_id(os, p);
            if c != Cam::X && twins_present == 2 {
                twin_idx += 1;
                let alt = (solo == Some(c)).then(|| lone_id(os, c).to_string());
                let name = if os == Os::Lin {
                    format!("{} ({twin_idx}) · USB 1-{}", model_name(c), p + 1)
                } else {
                    format!("{} ({twin_idx})", model_name(c))
                };
                out.push((
                    Device {
                        alternate_id: alt,
                        ..device(pid, &name, DeviceKind::Camera)
                    },
                    c,
                ));
            } else {
                let alt = if os == Os::Lin || seen.iter().any(|(sc, sid)| *sc == c && sid == pid) {
                    Some(pid.to_string())
                } else {
                    None
                };
                out.push((
                    Device {
                        alternate_id: alt,
                        ..device(lone_id(os, c), model_name(c), DeviceKind::Camera)
                    },
                    c,
                ));
            }
        }
        out
    };

    let match_cam = |u: &str, devs: &[(Device, Cam)]| -> Option<(Device, Cam)> {
        if let Some(exact) = devs.iter().find(|(d, _)| d.id == u) {
            return Some(exact.clone());
        }
        let by_alt: Vec<_> = devs
            .iter()
            .filter(|(d, _)| d.alternate_id.as_deref() == Some(u))
            .collect();
        (by_alt.len() == 1).then(|| by_alt[0].clone())
    };

    let ids_of = |os: Os, u: &str, devs: &[(Device, Cam)]| -> Vec<String> {
        let mut s = BTreeSet::new();
        s.insert(u.to_string());
        if let Some((d, _)) = match_cam(u, devs) {
            s.insert(d.id);
            if let Some(alt) = d.alternate_id {
                s.insert(alt);
            }
        }
        if os == Os::Win {
            let lones: Vec<String> = s
                .iter()
                .filter_map(|id| id.split_once('~').map(|(prefix, _)| prefix.to_string()))
                .collect();
            s.extend(lones);
        }
        s.into_iter().collect()
    };

    let saved_to_json = |saved: &[(String, StoredEntry)]| -> Option<Value> {
        if saved.is_empty() {
            return None;
        }
        let mut map = serde_json::Map::new();
        for (k, v) in saved {
            let mut obj = if v.mode == Choice::Blur {
                blur_val.as_object().unwrap().clone()
            } else {
                off_val.as_object().unwrap().clone()
            };
            if let Some(name) = &v.camera_name {
                obj.insert("cameraName".into(), json!(name));
            }
            if let Some(covers) = &v.covers {
                obj.insert("coversIds".into(), json!(covers));
            }
            map.insert(k.clone(), Value::Object(obj));
        }
        Some(Value::Object(map))
    };

    let json_to_saved = |val: Option<&Value>| -> Vec<(String, StoredEntry)> {
        let Some(map) = val.and_then(Value::as_object) else {
            return Vec::new();
        };
        let mut out: BTreeMap<String, StoredEntry> = BTreeMap::new();
        for (k, v) in map {
            let mode = if v.get("mode").and_then(Value::as_str) == Some("off") {
                Choice::Off
            } else {
                Choice::Blur
            };
            let camera_name = v
                .get("cameraName")
                .and_then(Value::as_str)
                .map(str::to_string);
            let covers = v.get("coversIds").and_then(Value::as_array).map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            });
            out.insert(
                k.clone(),
                StoredEntry {
                    mode,
                    camera_name,
                    covers,
                },
            );
        }
        out.into_iter().collect()
    };

    // Depth 7 catches deliberate rule breaks ("any Off counts", "no match by name")
    // in under a second; 8 is the maximum (at 9 the model reaches a case the app
    // cannot tell apart: Off pressed on an identical camera in the same place).
    let depth: usize = std::env::var("VIDEORC_BLUR_BFS_DEPTH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(7);

    for (os, cams) in [
        (Os::Win, vec![Cam::A, Cam::B]),
        (Os::Lin, vec![Cam::A, Cam::B, Cam::X]),
    ] {
        let settle = |at: Vec<u8>,
                      mut solo: Option<Cam>,
                      seen: Vec<(Cam, String)>,
                      mut use_id: Option<String>,
                      mut use_name: Option<String>,
                      mut use_cam: Option<Cam>,
                      show: bool,
                      saved: Vec<(String, StoredEntry)>,
                      hist: Vec<(Vec<String>, Choice, Cam)>|
         -> State {
            let devs = listing(os, &cams, &at, solo, &seen);
            let mut seen_set: BTreeSet<(Cam, String)> = seen.into_iter().collect();
            for (d, c) in &devs {
                if d.id == port_id(os, 1) || d.id == port_id(os, 2) {
                    seen_set.insert((*c, d.id.clone()));
                }
            }
            if let Some((_, c)) = devs.iter().find(|(d, _)| d.id == lone_id(os, Cam::A)) {
                solo = Some(*c);
            }
            if let Some(s_cam) = solo {
                let idx = cams.iter().position(|c| *c == s_cam).unwrap();
                if at[idx] == 0 {
                    solo = None;
                }
            }
            if let Some(cur_id) = use_id.clone()
                && !show
            {
                let dev_vec: Vec<Device> = devs.iter().map(|(d, _)| d.clone()).collect();
                let before = json!({
                    "cameraId": cur_id,
                    "cameraName": use_name.clone().unwrap_or_default()
                });
                let next = reconcile(before, &dev_vec);
                use_id = next
                    .get("cameraId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                use_name = next
                    .get("cameraName")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                use_cam = use_id
                    .as_deref()
                    .and_then(|u| match_cam(u, &devs).map(|(_, c)| c));
            }
            State {
                at,
                solo,
                seen: seen_set.into_iter().collect(),
                use_id,
                use_name,
                use_cam,
                show,
                saved,
                hist,
            }
        };

        let start = State {
            at: vec![0; cams.len()],
            solo: None,
            seen: Vec::new(),
            use_id: None,
            use_name: None,
            use_cam: None,
            show: false,
            saved: Vec::new(),
            hist: Vec::new(),
        };
        let mut frontier: Vec<(State, Vec<String>)> = vec![(start.clone(), Vec::new())];
        let mut known: HashSet<State> = HashSet::from([start]);
        let mut transitions = 0usize;

        for _ in 0..depth {
            let mut next_frontier = Vec::new();
            for (s, path) in frontier {
                let devs = listing(os, &cams, &s.at, s.solo, &s.seen);
                let dev_vec: Vec<Device> = devs.iter().map(|(d, _)| d.clone()).collect();
                let mut candidates: Vec<(String, State)> = Vec::new();

                // Plug / unplug each camera in ports 1..=2.
                for (k, &c) in cams.iter().enumerate() {
                    if s.at[k] != 0 {
                        let mut next_at = s.at.clone();
                        next_at[k] = 0;
                        candidates.push((
                            format!("unplug {c:?}"),
                            settle(
                                next_at,
                                s.solo,
                                s.seen.clone(),
                                s.use_id.clone(),
                                s.use_name.clone(),
                                s.use_cam,
                                s.show,
                                s.saved.clone(),
                                s.hist.clone(),
                            ),
                        ));
                    } else {
                        for p in [1u8, 2u8] {
                            if !s.at.contains(&p) {
                                let mut next_at = s.at.clone();
                                next_at[k] = p;
                                candidates.push((
                                    format!("plug {c:?} in port {p}"),
                                    settle(
                                        next_at,
                                        s.solo,
                                        s.seen.clone(),
                                        s.use_id.clone(),
                                        s.use_name.clone(),
                                        s.use_cam,
                                        s.show,
                                        s.saved.clone(),
                                        s.hist.clone(),
                                    ),
                                ));
                            }
                        }
                    }
                }
                // Restart.
                candidates.push((
                    "restart".into(),
                    settle(
                        s.at.clone(),
                        None,
                        Vec::new(),
                        s.use_id.clone(),
                        s.use_name.clone(),
                        s.use_cam,
                        false,
                        s.saved.clone(),
                        s.hist.clone(),
                    ),
                ));
                // Toggle show.
                if let Some(u) = s.use_id.as_deref()
                    && match_cam(u, &devs).is_some()
                {
                    candidates.push((
                        if s.show { "end show" } else { "start show" }.into(),
                        settle(
                            s.at.clone(),
                            s.solo,
                            s.seen.clone(),
                            s.use_id.clone(),
                            s.use_name.clone(),
                            s.use_cam,
                            !s.show,
                            s.saved.clone(),
                            s.hist.clone(),
                        ),
                    ));
                }
                // Pick another camera by hand when idle.
                if !s.show {
                    for (d, c) in &devs {
                        if s.use_id.as_deref() != Some(d.id.as_str()) {
                            candidates.push((
                                format!("pick {} ({c:?})", d.id),
                                State {
                                    use_id: Some(d.id.clone()),
                                    use_name: Some(d.name.clone()),
                                    use_cam: Some(*c),
                                    ..s.clone()
                                },
                            ));
                        }
                    }
                }
                // Save Blur or Off using the REAL save_camera_background.
                if let Some(u) = s.use_id.as_deref()
                    && let Some(c) = match_cam(u, &devs)
                        .map(|(_, c)| c)
                        .or_else(|| s.show.then_some(s.use_cam).flatten())
                {
                    let cur_ids = ids_of(os, u, &devs);
                    let existing_json = saved_to_json(&s.saved);
                    for (label, mode, choice_val) in [
                        ("blur", Choice::Blur, &blur_val),
                        ("off", Choice::Off, &off_val),
                    ] {
                        let next_bgs = save_camera_background(
                            existing_json.as_ref(),
                            &dev_vec,
                            u,
                            s.use_name.as_deref(),
                            choice_val,
                        );
                        let mut next_hist: Vec<_> = s
                            .hist
                            .iter()
                            .filter(|h| !(h.0 == cur_ids && h.1 == mode && h.2 == c))
                            .cloned()
                            .collect();
                        next_hist.push((cur_ids.clone(), mode, c));
                        candidates.push((
                            label.into(),
                            State {
                                saved: json_to_saved(next_bgs.as_ref()),
                                hist: next_hist,
                                ..s.clone()
                            },
                        ));
                    }
                }

                for (step_name, t) in candidates {
                    transitions += 1;
                    if let Some(u) = t.use_id.as_deref() {
                        let t_devs = listing(os, &cams, &t.at, t.solo, &t.seen);
                        // Check while listed, AND during a show even while the
                        // camera in use is unplugged (layout change mid-show).
                        let active_cam = match_cam(u, &t_devs)
                            .map(|(_, c)| c)
                            .or_else(|| t.show.then_some(t.use_cam).flatten());
                        if let Some(cam) = active_cam {
                            let t_dev_vec: Vec<Device> =
                                t_devs.iter().map(|(d, _)| d.clone()).collect();
                            let bgs_json = saved_to_json(&t.saved);
                            let resolved = read_camera_background(
                                Some(u),
                                t.use_name.as_deref(),
                                &t_dev_vec,
                                bgs_json.as_ref(),
                            );

                            // Protocol strictness: any Effect or CoveredOff from Read
                            // must parse into videorc_protocol::CameraBackground
                            // (which has deny_unknown_fields).
                            match &resolved {
                                ResolvedCameraBackground::Effect(bg)
                                | ResolvedCameraBackground::CoveredOff(bg) => {
                                    serde_json::from_value::<videorc_protocol::CameraBackground>(
                                        bg.clone(),
                                    )
                                    .unwrap_or_else(|err| {
                                        panic!(
                                            "{os:?} leaked unknown field on {path:?} > {step_name}: {bg} ({err})"
                                        )
                                    });
                                }
                                ResolvedCameraBackground::NothingSaved => {}
                            }

                            // Check output layout matches Read.
                            let mut doc = serde_json::Map::new();
                            doc.insert("cameraBackgroundMigration".into(), json!(1));
                            if let Some(bgs) = &bgs_json {
                                doc.insert("cameraBackgrounds".into(), bgs.clone());
                            }
                            let settings = StudioSettings::load(Some(&Value::String(
                                Value::Object(doc).to_string(),
                            )));
                            let out = camera_output_layout(
                                &layout,
                                Some(u),
                                t.use_name.as_deref(),
                                false,
                                &settings,
                                &t_dev_vec,
                            );
                            let out_is_blur = out.get("cameraBackground").is_some();
                            assert_eq!(
                                out_is_blur,
                                matches!(resolved, ResolvedCameraBackground::Effect(_)),
                                "{os:?} output/read mismatch at {path:?} > {step_name}"
                            );
                            if let Some(wire_bg) = out.get("cameraBackground") {
                                serde_json::from_value::<videorc_protocol::CameraBackground>(
                                    wire_bg.clone(),
                                )
                                .expect("wire cameraBackground must have no extra fields");
                            }

                            // Right after pressing Off: Read MUST be CoveredOff and
                            // the output MUST be plain.
                            if step_name == "off" {
                                assert!(
                                    matches!(resolved, ResolvedCameraBackground::CoveredOff(_)),
                                    "{os:?} pressing Off did not produce CoveredOff at {path:?} > {step_name}: {resolved:?}"
                                );
                                assert!(
                                    !out_is_blur,
                                    "{os:?} pressing Off stayed blurred at {path:?} > {step_name}"
                                );
                            }

                            // Privacy invariant from camera-rule-model.py: plain is
                            // forbidden whenever this camera's last choice was blur
                            // (unless an explicit Off was later pressed covering these
                            // exact ids or the shared id of an identical camera).
                            if !out_is_blur {
                                let cur_s: BTreeSet<String> =
                                    ids_of(os, u, &t_devs).into_iter().collect();
                                let mine: Vec<_> = t.hist.iter().filter(|h| h.2 == cam).collect();
                                let same: Vec<_> = t
                                    .hist
                                    .iter()
                                    .filter(|h| {
                                        let hs: BTreeSet<&str> =
                                            h.0.iter().map(String::as_str).collect();
                                        cur_s.iter().all(|id| hs.contains(id.as_str()))
                                    })
                                    .collect();
                                let same_last_was_off =
                                    same.last().is_some_and(|h| h.1 == Choice::Off);
                                if let Some(last_mine) = mine.last()
                                    && last_mine.1 == Choice::Blur
                                    && !same_last_was_off
                                {
                                    let b_set: BTreeSet<&str> =
                                        last_mine.0.iter().map(String::as_str).collect();
                                    let idx = t.hist.iter().position(|h| h == *last_mine).unwrap();
                                    let shared_bs: Vec<&str> = cur_s
                                        .iter()
                                        .map(String::as_str)
                                        .filter(|id| b_set.contains(id))
                                        .collect();
                                    let other_off_same_id = !shared_bs.is_empty()
                                        && t.hist[idx + 1..].iter().any(|(s2, m2, _)| {
                                            if *m2 != Choice::Off {
                                                return false;
                                            }
                                            let s2_set: BTreeSet<&str> =
                                                s2.iter().map(String::as_str).collect();
                                            cur_s.iter().any(|id| s2_set.contains(id.as_str()))
                                                && shared_bs.iter().all(|id| s2_set.contains(id))
                                        });
                                    assert!(
                                        other_off_same_id,
                                        "{os:?} privacy violation (camera went out plain after blur) at {path:?} > {step_name}"
                                    );
                                }
                                for (idx, (b_ids, m, c2)) in t.hist.iter().enumerate() {
                                    if *m != Choice::Blur || model_name(*c2) != model_name(cam) {
                                        continue;
                                    }
                                    let b_set: BTreeSet<&str> =
                                        b_ids.iter().map(String::as_str).collect();
                                    let shared: Vec<&str> = cur_s
                                        .iter()
                                        .map(String::as_str)
                                        .filter(|id| b_set.contains(id))
                                        .collect();
                                    if shared.is_empty() {
                                        continue;
                                    }
                                    let covered_by_later_off =
                                        t.hist[idx + 1..].iter().any(|(s2, m2, _)| {
                                            if *m2 != Choice::Off {
                                                return false;
                                            }
                                            let s2_set: BTreeSet<&str> =
                                                s2.iter().map(String::as_str).collect();
                                            cur_s.iter().any(|id| s2_set.contains(id.as_str()))
                                                && shared.iter().all(|id| s2_set.contains(id))
                                        });
                                    assert!(
                                        covered_by_later_off,
                                        "{os:?} privacy violation (shared twin id went out plain) at {path:?} > {step_name}"
                                    );
                                }
                            }
                        }
                    }

                    if known.insert(t.clone()) {
                        let mut next_path = path.clone();
                        next_path.push(step_name);
                        next_frontier.push((t, next_path));
                    }
                }
            }
            frontier = next_frontier;
        }
        assert!(
            transitions > 100,
            "{os:?} BFS must explore a meaningful state space (got {transitions})"
        );
    }
}

// ── a Windows screen is one monitor, never a position (0.39.14) ──────────

const LEFT: &str = "screen:dxgi:monitor:00112233445566778899aabbccddeeff";
const RIGHT: &str = "screen:dxgi:monitor:ffeeddccbbaa99887766554433221100";
const OLD_FIRST: &str = "screen:dxgi:0000000000012d99:0";

fn picked(id: &str, name: &str) -> Value {
    json!({ "screenId": id, "screenName": name })
}

fn screen_only() -> Value {
    json!({ "layoutPreset": "screen-only" })
}

#[test]
fn an_unplugged_windows_monitor_is_missing_and_no_other_screen_stands_in() {
    // The monitor left is listed first now, under the name the other one had.
    let left_only_name = vec![device(RIGHT, "Display 1", DeviceKind::Screen)];
    let next = reconcile(picked(LEFT, "Display 1"), &left_only_name);
    assert_eq!(next.get("screenId"), None);
    assert_eq!(next["wantedScreenId"], json!(LEFT));
    let stand_in = source_stand_in(&next, SourceKind::Capture, &left_only_name).unwrap();
    assert_eq!(stand_in_line(&stand_in), "Display 1 isn't connected");
    // No take without the screen it should show.
    assert_eq!(
        missing_windows_screen_reason(&screen_only(), &next, &left_only_name),
        Some("Your screen isn't connected. Reconnect it or choose another.")
    );

    // A scene switch during a recording changes nothing about that.
    let held = reconcile_source_selection(
        &next,
        &left_only_name,
        &ReconcileOptions {
            hold_stand_ins: true,
            ..ReconcileOptions::default()
        },
    );
    assert_eq!(held.get("screenId"), None);
    assert_eq!(held["wantedScreenId"], json!(LEFT));

    // Back: it is used again, in a recording too, for nothing stood in for it.
    let both = vec![
        device(LEFT, "Display 1", DeviceKind::Screen),
        device(RIGHT, "Display 2", DeviceKind::Screen),
    ];
    for hold_stand_ins in [false, true] {
        let back = reconcile_source_selection(
            &next,
            &both,
            &ReconcileOptions {
                hold_stand_ins,
                ..ReconcileOptions::default()
            },
        );
        assert_eq!(back["screenId"], json!(LEFT));
        assert_eq!(back.get("wantedScreenId"), None);
        assert_eq!(
            missing_windows_screen_reason(&screen_only(), &back, &both),
            None
        );
    }
    // The Mac's stand-in is unchanged, and so is its start.
    let mac = reconcile(picked("gone", "Gone"), &devices());
    assert!(mac.get("screenId").is_some());
    assert_eq!(
        missing_windows_screen_reason(&screen_only(), &mac, &devices()),
        None
    );
}

#[test]
fn reordered_and_identical_windows_monitors_keep_the_chosen_one() {
    let reordered = vec![
        device(RIGHT, "Acme 27", DeviceKind::Screen),
        device(LEFT, "Acme 27", DeviceKind::Screen),
    ];
    let next = reconcile(picked(LEFT, "Acme 27"), &reordered);
    assert_eq!(next["screenId"], json!(LEFT));
    // The twin has the same name. A name is no monitor.
    let twin = reconcile(picked(LEFT, "Acme 27"), &reordered[..1]);
    assert_eq!(twin.get("screenId"), None);
    let name_only = reconcile(json!({ "screenName": "Acme 27" }), &reordered);
    assert_eq!(name_only["wantedScreenName"], json!("Acme 27"));
}

#[test]
fn an_old_windows_screen_is_translated_once_or_asked_for_again() {
    let mut only = device(RIGHT, "Acme 27", DeviceKind::Screen);
    only.only_known_display = Some(true);
    let next = reconcile(picked(OLD_FIRST, "Display 1"), std::slice::from_ref(&only));
    assert_eq!(next["screenId"], json!(RIGHT));
    assert_eq!(next["screenName"], json!("Acme 27"));
    assert_eq!(next.get("wantedScreenId"), None);
    // A new ID is one monitor: never translated to the only one here.
    let new_id = reconcile(picked(LEFT, "Acme 27"), &[only]);
    assert_eq!(new_id.get("screenId"), None);

    // Another monitor is or was here: the old position could be either.
    for list in [
        vec![device(RIGHT, "Display 1", DeviceKind::Screen)],
        vec![
            device(LEFT, "Display 1", DeviceKind::Screen),
            device(RIGHT, "Display 2", DeviceKind::Screen),
        ],
    ] {
        let next = reconcile(picked(OLD_FIRST, "Display 1"), &list);
        assert_eq!(next.get("screenId"), None);
        assert_eq!(next["wantedScreenId"], json!(OLD_FIRST));
        let stand_in = source_stand_in(&next, SourceKind::Capture, &list).unwrap();
        assert_eq!(
            stand_in_line(&stand_in),
            "Choose your screen again. Videorc can't tell which one you used before."
        );
        assert_eq!(
            missing_windows_screen_reason(&screen_only(), &next, &list),
            Some(PICK_SCREEN_AGAIN)
        );
    }
}

#[tokio::test]
async fn studio_scene_switch_and_reconcile_keep_camera_background_and_look_across_twin_ids() {
    use crate::client::methods::RemoteIntentAckParams;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use videorc_protocol::ui_settings::{
        UiSettingsChange, UiSettingsGetParams, UiSettingsSetParams, UiSettingsSnapshot,
    };
    use videorc_protocol::{
        AudioProcessingUpdateParams, AudioProcessingUpdateResult, BackendHealth, DeviceList,
        PreviewScreenStartParams, PreviewScreenStatus, RecordingState, RecordingStatus, Scene,
        SessionStopParams, StartSessionParams,
    };

    use crate::studio::settings::keys;
    use crate::studio::test_support::Silent;
    use crate::studio::{Connection, RpcError, Studio, StudioBackend, StudioConfig};

    struct TwinBackend {
        entries: Mutex<BTreeMap<String, Value>>,
        revision: Mutex<u64>,
        devices: Mutex<Vec<Device>>,
        scene_requests: Mutex<Vec<(String, Value)>>,
        settings_batches: Mutex<Vec<Vec<String>>>,
    }

    impl TwinBackend {
        fn new(entries: BTreeMap<String, Value>, devices: Vec<Device>) -> Self {
            Self {
                entries: Mutex::new(entries),
                revision: Mutex::new(1),
                devices: Mutex::new(devices),
                scene_requests: Mutex::new(Vec::new()),
                settings_batches: Mutex::new(Vec::new()),
            }
        }

        fn last_layout_request(&self) -> Option<Value> {
            self.scene_requests
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|(method, _)| {
                    method == "scene.layout.apply_preview" || method == "scene.layout.apply_live"
                })
                .map(|(_, params)| params["layout"].clone())
        }
    }

    impl StudioBackend for TwinBackend {
        async fn health(&self) -> Result<BackendHealth, RpcError> {
            Silent.health().await
        }

        async fn devices(&self) -> Result<DeviceList, RpcError> {
            Ok(DeviceList {
                devices: self.devices.lock().unwrap().clone(),
                warnings: Vec::new(),
            })
        }

        async fn recording_status(&self) -> Result<RecordingStatus, RpcError> {
            Silent.recording_status().await
        }

        async fn scene(&self) -> Result<Scene, RpcError> {
            Silent.scene().await
        }

        async fn settings_get(
            &self,
            _params: UiSettingsGetParams,
        ) -> Result<UiSettingsSnapshot, RpcError> {
            Ok(UiSettingsSnapshot {
                revision: *self.revision.lock().unwrap(),
                entries: self.entries.lock().unwrap().clone(),
                local_storage_migrated: true,
            })
        }

        async fn settings_set(
            &self,
            params: UiSettingsSetParams,
        ) -> Result<UiSettingsChange, RpcError> {
            self.settings_batches
                .lock()
                .unwrap()
                .push(params.put.keys().cloned().collect());
            let mut entries = self.entries.lock().unwrap();
            for (k, v) in &params.put {
                entries.insert(k.clone(), v.clone());
            }
            for k in &params.delete {
                entries.remove(k);
            }
            let mut rev = self.revision.lock().unwrap();
            *rev += 1;
            Ok(UiSettingsChange {
                revision: *rev,
                put: params.put,
                delete: params.delete,
                writer: params.writer,
            })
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
            Silent.remote_surface_publish(snapshot).await
        }

        async fn preview_screen_start(
            &self,
            params: PreviewScreenStartParams,
        ) -> Result<PreviewScreenStatus, RpcError> {
            Silent.preview_screen_start(params).await
        }

        async fn scene_request(
            &self,
            method: &'static str,
            params: Value,
        ) -> Result<Value, RpcError> {
            let layout = params.get("layout").cloned().unwrap_or(Value::Null);
            self.scene_requests
                .lock()
                .unwrap()
                .push((method.to_string(), params));
            match method {
                "compositor.status" => Ok(json!({ "sceneRevision": 1 })),
                "scene.layout.apply_preview" | "scene.layout.apply_live" => Ok(json!({
                    "sceneRevision": 2,
                    "compositorStatus": { "sceneLayout": layout }
                })),
                _ => Ok(json!({ "ok": true })),
            }
        }
    }

    const LEG: &str = "camera:windows-dshow:5553422043616d657261";
    const T1: &str = "camera:windows-dshow:5553422043616d657261~1111111111111111";
    const T2: &str = "camera:windows-dshow:5553422043616d657261~2222222222222222";
    let twin_devices = vec![
        Device {
            alternate_id: Some(LEG.to_string()),
            ..device(T1, "USB Camera (1)", DeviceKind::Camera)
        },
        Device {
            alternate_id: None,
            ..device(T2, "USB Camera (2)", DeviceKind::Camera)
        },
    ];
    let saved_scene = crate::scenes::v2::Scene {
        cameras: Vec::new(),
        id: "scene-leg".into(),
        name: "Camera Scene".into(),
        created_at: "2026-12-23T00:00:00Z".into(),
        updated_at: "2026-12-23T00:00:00Z".into(),
        shows: crate::scenes::v2::SceneShows::None,
        horizontal: json!({ "layoutPreset": "camera-only", "arrangementMode": "preset" }),
        vertical: json!({ "layoutPreset": "vertical-camera-only", "arrangementMode": "preset" }),
        background: Value::Null,
        audio: None,
        cloud: None,
    };
    let mut initial = BTreeMap::new();
    initial.insert(
        keys::SETTINGS.to_string(),
        Value::String(
            json!({
                "cameraBackgrounds": {
                    LEG: { "mode": "blur", "blurPct": 60, "edges": "balanced", "cameraName": "USB Camera" },
                    T1: { "mode": "off", "blurPct": 60, "edges": "balanced", "coversIds": [T1] }
                },
                "cameraLooks": {
                    LEG: { "brightness": 0.2, "contrast": 1.1, "saturation": 0.9 }
                },
                "cameraBackgroundMigration": 1
            })
            .to_string(),
        ),
    );
    initial.insert(
        keys::CAPTURE_CONFIG.to_string(),
        Value::String(
            json!({
                "layout": { "layoutPreset": "camera-only", "arrangementMode": "preset" },
                "sources": { "cameraId": LEG, "cameraName": "USB Camera", "captureOff": true }
            })
            .to_string(),
        ),
    );
    let library = crate::scenes::v2::SceneLibrary {
        camera: None,
        scenes: vec![saved_scene],
        on_stream_id: "scene-leg".into(),
        pending_shortcuts: None,
        vertical_layouts_repaired: true,
        kept: Default::default(),
    };
    initial.insert(
        keys::SCENES.to_string(),
        Value::String(library.to_json().to_string()),
    );

    let backend = Arc::new(TwinBackend::new(initial, twin_devices.clone()));
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    let snapshot = backend
        .settings_get(UiSettingsGetParams::default())
        .await
        .unwrap();
    {
        let mut guard = studio.lock();
        guard.connection = Connection::Connected { pid: 1 };
        guard.bootstrapped = true;
        guard.settings.hydrate(snapshot);
        guard.sources.set_devices(DeviceList {
            devices: twin_devices.clone(),
            warnings: Vec::new(),
        });
    }
    studio.publish();

    // 1. Reconcile moves cameraId LEG -> T1 and moves look into T1 atomically;
    //    Read resolves T1's blur even over T1's stale Off (which only covers [T1]).
    studio.reconcile_working_sources().await;
    let batches = backend.settings_batches.lock().unwrap().clone();
    assert!(
        batches.iter().any(|batch| {
            batch.contains(&keys::SETTINGS.to_string())
                && batch.contains(&keys::CAPTURE_CONFIG.to_string())
        }),
        "reconcile must persist moved camera settings atomically with captureConfig: {batches:?}"
    );
    let snap = studio.snapshot();
    assert_eq!(snap.settings.capture.sources.camera_id.as_deref(), Some(T1));
    assert_eq!(
        snap.settings
            .studio
            .camera_background(Some(T1), None, &snap.sources.devices.devices)
            .unwrap()["mode"],
        json!("blur")
    );
    assert_eq!(
        snap.settings.studio.camera_look(Some(T1)).unwrap()["brightness"],
        json!(0.2)
    );

    // 2. Case 3 (IDLE): switch to the saved scene carrying LEG while blur is
    //    stored under LEG. The sent layout must carry stripped blur + look.
    let leg_sources = json!({
        "layout": { "layoutPreset": "camera-only", "arrangementMode": "preset" },
        "sources": { "cameraId": LEG, "cameraName": "USB Camera", "captureOff": true },
        "background": null
    });
    backend.scene_requests.lock().unwrap().clear();
    assert!(
        studio
            .apply_saved_scene(
                "scene-leg",
                Some(leg_sources.clone()),
                crate::studio::scene_switch::ApplyOptions::default(),
            )
            .await
            .ok
    );
    let sent_idle = backend
        .last_layout_request()
        .expect("idle scene switch sends scene.layout.apply_preview");
    assert_eq!(sent_idle["cameraBackground"]["mode"], json!("blur"));
    assert!(sent_idle["cameraBackground"].get("cameraName").is_none());
    assert!(sent_idle["cameraBackground"].get("coversIds").is_none());
    assert_eq!(sent_idle["cameraLook"]["brightness"], json!(0.2));

    // 3. Case 3 (SESSION ACTIVE — reconcile skipped!): set session Recording,
    //    pick blur under T1, then switch to the saved scene carrying LEG.
    {
        let mut guard = studio.lock();
        let mut active_status = guard.session.status().clone();
        active_status.state = RecordingState::Recording;
        active_status.session_id = Some("session:twin-test".to_string());
        guard
            .session
            .apply_reported_status(active_status, std::time::Instant::now());
    }
    studio.publish();
    assert!(
        studio
            .apply_camera_background(&json!({"mode": "blur", "blurPct": 75, "edges": "balanced"}))
            .await
    );
    backend.scene_requests.lock().unwrap().clear();
    assert!(
        studio
            .apply_saved_scene(
                "scene-leg",
                Some(leg_sources.clone()),
                crate::studio::scene_switch::ApplyOptions::default(),
            )
            .await
            .ok
    );
    let sent_live = backend
        .last_layout_request()
        .expect("live scene switch sends scene.layout.apply_live");
    assert_eq!(sent_live["cameraBackground"]["mode"], json!("blur"));
    assert_eq!(sent_live["cameraBackground"]["blurPct"], json!(75));
    assert!(sent_live["cameraBackground"].get("cameraName").is_none());
    assert_eq!(sent_live["cameraLook"]["brightness"], json!(0.2));

    // 4. User turns blur OFF while on T1: saved Off covers {T1, LEG}, so
    //    switching to the LEG scene (live or idle) stays Off.
    assert!(
        studio
            .apply_camera_background(&json!({"mode": "off", "blurPct": 75, "edges": "balanced"}))
            .await
    );
    backend.scene_requests.lock().unwrap().clear();
    assert!(
        studio
            .apply_saved_scene(
                "scene-leg",
                Some(leg_sources),
                crate::studio::scene_switch::ApplyOptions::default(),
            )
            .await
            .ok
    );
    let sent_off = backend
        .last_layout_request()
        .expect("scene switch after turning blur off sends scene.layout.apply_live");
    // Said out loud for a camera with two ids: the engine keeps an effect
    // until it hears Off under the new one (`cameras::ids::say_off`).
    assert_eq!(
        sent_off["cameraBackground"]["mode"], "off",
        "turning blur off must stay off on the other id: {sent_off}"
    );

    // 5. Linux: turning blur Off on a lone camera (`by-id`) sitting in a USB
    //    port (`by-path`) keeps that camera Off (coversIds covers both ids) AND
    //    leaves the port's own `by-path` blur entry intact for a previous camera.
    const C920_BY_ID: &str = "camera:linux-v4l2:2f6465762f76346c2f62792d69642f63393230";
    const PORT_1_BY_PATH: &str =
        "camera:linux-v4l2:2f6465762f76346c2f62792d706174682f7063692d7573622d303a32";
    let linux_devices = vec![Device {
        alternate_id: Some(PORT_1_BY_PATH.to_string()),
        ..device(C920_BY_ID, "Logitech C920", DeviceKind::Camera)
    }];
    let mut linux_initial = BTreeMap::new();
    linux_initial.insert(
        keys::SETTINGS.to_string(),
        Value::String(
            json!({
                "cameraBackgrounds": {
                    PORT_1_BY_PATH: { "mode": "blur", "blurPct": 60, "edges": "balanced" }
                },
                "cameraBackgroundMigration": 1
            })
            .to_string(),
        ),
    );
    linux_initial.insert(
        keys::CAPTURE_CONFIG.to_string(),
        Value::String(
            json!({
                "layout": { "layoutPreset": "camera-only", "arrangementMode": "preset" },
                "sources": { "cameraId": C920_BY_ID, "cameraName": "Logitech C920", "captureOff": true }
            })
            .to_string(),
        ),
    );
    let linux_backend = Arc::new(TwinBackend::new(linux_initial, linux_devices.clone()));
    let linux_studio = Arc::new(Studio::new(linux_backend.clone(), StudioConfig::default()));
    let linux_snap = linux_backend
        .settings_get(UiSettingsGetParams::default())
        .await
        .unwrap();
    {
        let mut guard = linux_studio.lock();
        guard.connection = Connection::Connected { pid: 1 };
        guard.bootstrapped = true;
        guard.settings.hydrate(linux_snap);
        guard.sources.set_devices(DeviceList {
            devices: linux_devices,
            warnings: Vec::new(),
        });
    }
    linux_studio.publish();
    assert!(
        linux_studio
            .apply_camera_background(&json!({"mode": "off", "blurPct": 60, "edges": "balanced"}))
            .await
    );
    // C920 reads Off, while PORT_1_BY_PATH still preserves its earlier camera's blur!
    let snap = linux_studio.snapshot();
    assert_eq!(
        snap.settings
            .studio
            .camera_background(Some(C920_BY_ID), None, &snap.sources.devices.devices)
            .unwrap()["mode"],
        json!("off")
    );
    let stored_raw = linux_backend
        .entries
        .lock()
        .unwrap()
        .get(keys::SETTINGS)
        .and_then(Value::as_str)
        .unwrap()
        .to_string();
    let stored_json: Value = serde_json::from_str(&stored_raw).unwrap();
    assert_eq!(
        stored_json["cameraBackgrounds"][PORT_1_BY_PATH]["mode"],
        json!("blur"),
        "Linux USB port entry must stay intact when another camera in that port turns blur off"
    );
}

/// VM test of #3415: the screen chosen in "Resolve scene sources" was lost at
/// the next Refresh, because the old pick stayed behind it as a wish.
#[test]
fn a_screen_a_scene_brings_replaces_the_one_that_was_waited_for() {
    use crate::scenes::view::apply_capture_sources;
    let devices = vec![
        device(LEFT, "Display 1", DeviceKind::Screen),
        device(RIGHT, "Display 2", DeviceKind::Screen),
    ];
    // An old position nobody can translate: the app asks for the screen again.
    let asked = reconcile(picked(OLD_FIRST, "Display 1"), &devices);
    assert_eq!(asked["wantedScreenId"], json!(OLD_FIRST));

    let mut sources = asked.as_object().unwrap().clone();
    apply_capture_sources(&mut sources, &picked(RIGHT, "Display 2"));
    let applied = Value::Object(sources);
    assert_eq!(
        source_stand_in(&applied, SourceKind::Capture, &devices),
        None
    );
    let refreshed = reconcile(applied, &devices);
    assert_eq!(refreshed["screenId"], json!(RIGHT));
    assert_eq!(refreshed.get("wantedScreenId"), None);
}

/// W183: after picking a Windows monitor once, a plain restart (including with
/// reordered monitors) keeps it without asking, while launching with that
/// monitor unplugged refuses to fall back to the remaining monitor.
#[test]
fn a_windows_screen_pick_survives_restart_and_refuses_unplugged_at_launch() {
    let initial_order = vec![
        device(LEFT, "Acme 27 (1)", DeviceKind::Screen),
        device(RIGHT, "Acme 27 (2)", DeviceKind::Screen),
    ];
    // Start on an old 0.39.16 ID with two real monitors: asks instead of guessing.
    let asked = reconcile(picked(OLD_FIRST, "Display 1"), &initial_order);
    assert_eq!(asked.get("screenId"), None);
    assert_eq!(asked["wantedScreenId"], json!(OLD_FIRST));
    assert_eq!(
        missing_windows_screen_reason(&screen_only(), &asked, &initial_order),
        Some(PICK_SCREEN_AGAIN)
    );

    // User picks LEFT explicitly.
    let chosen = build_capture_sources(&asked, &capture_picker_devices(&initial_order), Some(LEFT));
    assert_eq!(chosen["screenId"], json!(LEFT));
    assert_eq!(chosen.get("wantedScreenId"), None);

    // Plain restart with monitors in reversed order: still keeps LEFT.
    let reordered = vec![
        device(RIGHT, "Acme 27 (1)", DeviceKind::Screen),
        device(LEFT, "Acme 27 (2)", DeviceKind::Screen),
    ];
    let after_restart = reconcile(chosen.clone(), &reordered);
    assert_eq!(after_restart["screenId"], json!(LEFT));
    assert_eq!(after_restart["screenName"], json!("Acme 27 (2)"));
    assert_eq!(after_restart.get("wantedScreenId"), None);
    assert_eq!(
        missing_windows_screen_reason(&screen_only(), &after_restart, &reordered),
        None
    );

    // Next launch with LEFT unplugged (only RIGHT remains): never falls back
    // to RIGHT, even though RIGHT is now the only connected monitor.
    let right_only = vec![device(RIGHT, "Acme 27", DeviceKind::Screen)];
    let unplugged = reconcile(chosen, &right_only);
    assert_eq!(unplugged.get("screenId"), None);
    assert_eq!(unplugged["wantedScreenId"], json!(LEFT));
    assert!(missing_windows_screen_reason(&screen_only(), &unplugged, &right_only).is_some());
}
