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

#[test]
fn twin_camera_id_changes_keep_background_and_look_for_windows_and_linux() {
    use crate::studio::camera_background::camera_output_layout;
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
    // Twin plugged in while idle and restart with one camera both move
    // cameraBackgrounds and cameraLooks onto the new id and remove the old id.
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
        let mut settings = load(json!({
            "cameraBackgrounds": { saved: blur, now: off },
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

        // Even with a stale `off` stored under `now`, moving `saved`'s active
        // blur wins and removes `saved`.
        assert!(settings.move_camera_settings_on_reconcile(&before, &next, &devices));
        assert!(
            settings
                .get("cameraBackgrounds")
                .unwrap()
                .get(saved)
                .is_none()
        );
        let out = camera_output_layout(&layout, next["cameraId"].as_str(), &settings);
        assert_eq!(out["cameraBackground"]["mode"], json!("blur"));
        assert_eq!(out["cameraLook"]["brightness"], json!(0.2));

        // Twin 2 (no alternate_id) never inherits Twin 1's background or look.
        let resolved = settings.with_camera_aliases_resolved(&devices);
        let out_t2 = camera_output_layout(&layout, Some(twin2), &resolved);
        assert!(out_t2.get("cameraBackground").is_none());
        assert!(out_t2.get("cameraLook").is_none());

        // Case 3 (read-only lookup): a saved scene referencing `saved` still
        // finds `now`'s blur and look via `with_camera_aliases_resolved`.
        let out_saved = camera_output_layout(&layout, Some(saved), &resolved);
        assert_eq!(out_saved["cameraBackground"]["mode"], json!("blur"));
        assert_eq!(out_saved["cameraLook"]["brightness"], json!(0.2));
    }

    // User turns blur off on the active id, then the id changes (or a scene
    // with the other id is read): stays off.
    for (saved, now) in [(WIN_LEG, WIN_T1), (LIN_BY_ID, LIN_BY_PATH_1)] {
        let mut settings = load(json!({
            "cameraBackgrounds": { saved: off },
            "cameraBackgroundMigration": 1
        }));
        let devices = vec![cam(now, "USB Camera (1)", Some(saved))];
        let before = json!({"cameraId": saved, "cameraName": "USB Camera"});
        let next = reconcile(before.clone(), &devices);
        assert!(settings.move_camera_settings_on_reconcile(&before, &next, &devices));
        let resolved = settings.with_camera_aliases_resolved(&devices);
        assert!(
            camera_output_layout(&layout, Some(now), &resolved)
                .get("cameraBackground")
                .is_none()
        );
        assert!(
            camera_output_layout(&layout, Some(saved), &resolved)
                .get("cameraBackground")
                .is_none()
        );
    }

    // Case 4 (Windows & Linux): app started with both twins already plugged in.
    // Neither twin has `alternate_id`; reconcile auto-picks twin 1 whose base
    // name matches the missing pick and carries over its blur and look.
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
        let mut settings = load(json!({
            "cameraBackgrounds": { saved: blur },
            "cameraLooks": { saved: look },
            "cameraBackgroundMigration": 1
        }));
        let devices = vec![cam(t1, t1_name, None), cam(t2, t2_name, None)];
        let before = json!({"cameraId": saved, "cameraName": "USB Camera"});
        let next = reconcile(before.clone(), &devices);
        assert_eq!(next["cameraId"], json!(t1));
        assert!(settings.move_camera_settings_on_reconcile(&before, &next, &devices));
        let out = camera_output_layout(&layout, next["cameraId"].as_str(), &settings);
        assert_eq!(out["cameraBackground"]["mode"], json!("blur"));
        assert_eq!(out["cameraLook"]["brightness"], json!(0.2));
        // Twin 2 stays uncovered.
        let out_t2 = camera_output_layout(&layout, Some(t2), &settings);
        assert!(out_t2.get("cameraBackground").is_none());
    }

    // Linux: an old `off` stored under a USB port (`by-path`) from a previous
    // camera never removes the blur of a different camera now sitting in that
    // port (`by-id` with `alternate_id = by-path`).
    let c920_by_id = "camera:linux-v4l2:2f6465762f76346c2f62792d69642f63393230";
    let brio_by_id = "camera:linux-v4l2:2f6465762f76346c2f62792d69642f6272696f";
    let settings = load(json!({
        "cameraBackgrounds": {
            c920_by_id: blur,
            LIN_BY_PATH_1: off
        },
        "cameraBackgroundMigration": 1
    }));
    let c920_devices = vec![cam(c920_by_id, "Logitech C920", Some(LIN_BY_PATH_1))];
    let resolved = settings.with_camera_aliases_resolved(&c920_devices);
    assert_eq!(
        camera_output_layout(&layout, Some(c920_by_id), &resolved)["cameraBackground"]["mode"],
        json!("blur")
    );
    // Blocker 3 (Case C): a scene saved under the port id while C920 runs under
    // `by-id` with blur also resolves to C920's blur (not the port's stale off).
    assert_eq!(
        camera_output_layout(&layout, Some(LIN_BY_PATH_1), &resolved)["cameraBackground"]["mode"],
        json!("blur")
    );

    // Blocker 1 (Case A): Linux C920 (known by its port, Off) is replaced by a
    // BRIO that has blur in the same port. Reconcile picks BRIO, and C920's
    // port-level Off must NEVER replace BRIO's blur.
    {
        let mut settings = load(json!({
            "cameraBackgrounds": { LIN_BY_PATH_1: off, brio_by_id: blur },
            "cameraBackgroundMigration": 1
        }));
        let devices = vec![cam(brio_by_id, "BRIO", Some(LIN_BY_PATH_1))];
        let before = json!({"cameraId": LIN_BY_PATH_1, "cameraName": "C920 (1) · USB 1-2"});
        let next = reconcile(before.clone(), &devices);
        assert_eq!(next["cameraId"], json!(brio_by_id));
        assert!(!settings.move_camera_settings_on_reconcile(&before, &next, &devices));
        let resolved = settings.with_camera_aliases_resolved(&devices);
        assert_eq!(
            camera_output_layout(&layout, Some(brio_by_id), &resolved)["cameraBackground"]["mode"],
            json!("blur")
        );
        assert_eq!(
            settings.get("cameraBackgrounds").unwrap()[LIN_BY_PATH_1]["mode"],
            json!("off"),
            "previous camera's port entry stays untouched"
        );
    }

    // Blocker 2 (Case B): last run used a stand-in while the USB camera was
    // unplugged (saved in wantedCameraId); now both identical twins are in.
    // Reconcile picks Twin 1 and carries over wantedCameraId's blur.
    {
        let mut settings = load(json!({
            "cameraBackgrounds": { WIN_LEG: blur },
            "cameraLooks": { WIN_LEG: look },
            "cameraBackgroundMigration": 1
        }));
        let devices = vec![
            cam(WIN_T1, "USB Camera (1)", None),
            cam(WIN_T2, "USB Camera (2)", None),
        ];
        let before = json!({
            "cameraId": "camera:gone",
            "cameraName": "FaceTime",
            "wantedCameraId": WIN_LEG,
            "wantedCameraName": "USB Camera"
        });
        let next = reconcile(before.clone(), &devices);
        assert_eq!(next["cameraId"], json!(WIN_T1));
        assert!(settings.move_camera_settings_on_reconcile(&before, &next, &devices));
        let out = camera_output_layout(&layout, next["cameraId"].as_str(), &settings);
        assert_eq!(out["cameraBackground"]["mode"], json!("blur"));
        assert_eq!(out["cameraLook"]["brightness"], json!(0.2));
    }

    // Blocker 2 (Case B2): Linux, wanted port id returns alone as `by-id` which
    // holds an old Off: wanted port's blur beats the old Off.
    {
        let mut settings = load(json!({
            "cameraBackgrounds": { LIN_BY_PATH_1: blur, c920_by_id: off },
            "cameraBackgroundMigration": 1
        }));
        let devices = vec![cam(c920_by_id, "C920", Some(LIN_BY_PATH_1))];
        let before = json!({
            "cameraId": "camera:gone",
            "cameraName": "FaceTime",
            "wantedCameraId": LIN_BY_PATH_1,
            "wantedCameraName": "C920 (1) · USB 1-2"
        });
        let next = reconcile(before.clone(), &devices);
        assert_eq!(next["cameraId"], json!(c920_by_id));
        assert!(settings.move_camera_settings_on_reconcile(&before, &next, &devices));
        let resolved = settings.with_camera_aliases_resolved(&devices);
        assert_eq!(
            camera_output_layout(&layout, Some(c920_by_id), &resolved)["cameraBackground"]["mode"],
            json!("blur")
        );
    }

    // Blocker 2 (Case E): a twin picked as stand-in for the camera itself got a
    // blur; next start it is alone under its original id which holds an old Off.
    // The camera in use (`used`) matches `wanted` via alternate_id, so `used`'s
    // blur wins over `wanted`'s stale Off.
    for (used, wanted, name) in [
        (WIN_T1, WIN_LEG, "USB Camera"),
        (LIN_BY_PATH_1, c920_by_id, "C920"),
    ] {
        let mut settings = load(json!({
            "cameraBackgrounds": { used: blur, wanted: off },
            "cameraBackgroundMigration": 1
        }));
        let devices = vec![cam(wanted, name, Some(used))];
        let before = json!({
            "cameraId": used,
            "cameraName": format!("{name} (1) · USB 1-2"),
            "wantedCameraId": wanted,
            "wantedCameraName": name
        });
        let next = reconcile(before.clone(), &devices);
        assert_eq!(next["cameraId"], json!(wanted));
        assert!(settings.move_camera_settings_on_reconcile(&before, &next, &devices));
        let resolved = settings.with_camera_aliases_resolved(&devices);
        assert_eq!(
            camera_output_layout(&layout, Some(wanted), &resolved)["cameraBackground"]["mode"],
            json!("blur")
        );
    }

    // Note 1 (Case D): BRIO without a look of its own sitting in a Linux port
    // that holds another camera's look does not inherit the port's look.
    {
        let settings = load(json!({
            "cameraLooks": { LIN_BY_PATH_1: look },
            "cameraBackgroundMigration": 1
        }));
        let devices = vec![cam(brio_by_id, "BRIO", Some(LIN_BY_PATH_1))];
        let resolved = settings.with_camera_aliases_resolved(&devices);
        assert!(
            camera_output_layout(&layout, Some(brio_by_id), &resolved)
                .get("cameraLook")
                .is_none()
        );
    }

    // Note 2: Linux mid-show — camera runs under `by-id` while listed under its
    // port (`id = by-path`, `alternate_id = Some(by-id)`). Turning blur Off
    // removes its own port entry (`removable_camera_alias_for` returns `Some(port)`).
    let mid_show_linux = vec![cam(LIN_BY_PATH_1, "C920 (1) · USB 1-2", Some(c920_by_id))];
    assert_eq!(
        crate::scenes::model::removable_camera_alias_for(c920_by_id, &mid_show_linux),
        Some(LIN_BY_PATH_1)
    );
    assert_eq!(
        crate::scenes::model::removable_camera_alias_for(c920_by_id, &c920_devices),
        None
    );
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
                    LEG: { "mode": "blur", "blurPct": 60, "edges": "balanced" },
                    T1: { "mode": "off", "blurPct": 60, "edges": "balanced" }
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
        scenes: vec![saved_scene],
        on_stream_id: "scene-leg".into(),
        pending_shortcuts: None,
        vertical_layouts_repaired: true,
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

    // 1. Reconcile moves cameraId LEG -> T1 and carries blur + look into T1
    //    in the same ui.settings.set batch, beating the stale `off` on T1.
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
        snap.settings.studio.camera_background(Some(T1)).unwrap()["mode"],
        json!("blur")
    );
    assert_eq!(
        snap.settings.studio.camera_look(Some(T1)).unwrap()["brightness"],
        json!(0.2)
    );

    // 2. Case 3 (IDLE): switch to the saved scene carrying LEG while blur is
    //    stored under T1. The sent layout must still have blur + look.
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
    assert_eq!(sent_live["cameraLook"]["brightness"], json!(0.2));

    // 4. User turns blur OFF while on T1: removes LEG alias entry so switching
    //    to the LEG scene (live or idle) stays Off.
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
    assert!(
        sent_off.get("cameraBackground").is_none(),
        "turning blur off must stay off on the other id: {sent_off}"
    );

    // 5. Linux Rule 4 correction: turning blur Off on a lone camera (`by-id`)
    //    sitting in a USB port (`by-path`) keeps that camera Off AND leaves
    //    the port's own `by-path` blur entry intact for a previous camera.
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
            .camera_background(Some(C920_BY_ID))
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
