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
