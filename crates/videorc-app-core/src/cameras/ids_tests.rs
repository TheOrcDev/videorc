use serde_json::json;

use super::*;
use crate::cameras::{State, entries};
use crate::scenes::store::hydrate_scenes;

const OLD: &str = "camera:windows-dshow:usb";
const NEW: &str = "camera:windows-dshow:usb~1111";
const TWIN: &str = "camera:windows-dshow:usb~2222";

fn camera(id: &str, name: &str, other: Option<&str>) -> Device {
    serde_json::from_value(json!({
        "id": id, "name": name, "kind": "camera", "status": "available", "alternateId": other,
    }))
    .unwrap()
}

fn twins() -> Vec<Device> {
    vec![
        camera(NEW, "USB Camera (1)", Some(OLD)),
        camera(TWIN, "USB Camera (2)", None),
    ]
}

fn moved(from: &str, to: &str) -> Moved {
    Moved {
        from: from.into(),
        to: to.into(),
    }
}

fn strings(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

#[test]
fn a_camera_is_found_by_either_id_and_never_by_a_guess() {
    let devices = twins();
    assert_eq!(connected(&devices, NEW).unwrap().id, NEW);
    assert_eq!(connected(&devices, OLD).unwrap().id, NEW);
    assert_eq!(connected(&devices, TWIN).unwrap().id, TWIN);
    assert!(connected(&devices, "camera:gone").is_none());
    // Two that claim the same id: neither. One listed under it: that one.
    let mut both = vec![camera("a", "A", Some(OLD)), camera("b", "B", Some(OLD))];
    assert!(connected(&both, OLD).is_none());
    assert!(moved_cameras(&both, |_| None).is_empty());
    both.push(camera(OLD, "C", None));
    assert_eq!(connected(&both, OLD).unwrap().name, "C");
    assert!(moved_cameras(&both, |_| None).is_empty());
}

#[test]
fn a_camera_moves_when_its_twin_comes_and_when_it_goes() {
    assert_eq!(moved_cameras(&twins(), |_| None), [moved(OLD, NEW)]);
    let alone = [camera(OLD, "USB Camera", Some(NEW))];
    assert_eq!(moved_cameras(&alone, |_| None), [moved(NEW, OLD)]);
    // On a Mac no camera has another id.
    assert!(moved_cameras(&[camera("face", "FaceTime", None)], |_| None).is_empty());
}

#[test]
fn a_usb_port_is_a_camera_only_with_the_name_it_had() {
    // "/dev/v4l/by-path/a"
    let port = "camera:linux-v4l2:2f6465762f76346c2f62792d706174682f61";
    let now = |name: &str| [camera("camera:linux-v4l2:aa", name, Some(port))];
    let name = |_: &str| Some("USB Camera (1) · USB 1-2".to_string());
    assert_eq!(moved_cameras(&now("USB Camera"), name).len(), 1);
    assert!(moved_cameras(&now("StreamCam"), name).is_empty());
    assert!(moved_cameras(&now("USB Camera"), |_| None).is_empty());
}

#[test]
fn moved_ids_stay_in_order_once_each() {
    let to = [moved(OLD, NEW)];
    assert_eq!(
        move_ids(&strings(&["a", OLD, "b"]), &to),
        strings(&["a", NEW, "b"])
    );
    assert_eq!(move_ids(&strings(&[OLD, NEW]), &to), strings(&[NEW]));
}

#[test]
fn what_was_in_use_wins_over_an_older_value() {
    let mut layout = json!({ "cameraOptions": { OLD: { "zoom": 120 }, NEW: { "zoom": 150 } } });
    move_layout(&mut layout, &[moved(OLD, NEW)]);
    assert_eq!(layout, json!({ "cameraOptions": { NEW: { "zoom": 120 } } }));
}

#[test]
fn every_scene_goes_on_with_its_camera() {
    let layout = json!({
        "layoutPreset": "camera-only", "arrangementMode": "freeform",
        "sourceTransformOverrides": { other_camera_source_id(OLD): { "x": 0.1, "y": 0.2, "width": 0.3, "height": 0.4 } },
    });
    let mut library = hydrate_scenes(Some(&json!({
        "version": 2, "onStreamId": "s", "camera": { "id": OLD, "name": "USB Camera" },
        "scenes": [{
            "id": "s", "name": "S", "createdAt": "then", "updatedAt": "then",
            "shows": { "kind": "none" }, "background": null,
            "layouts": { "horizontal": layout, "vertical": { "layoutPreset": "vertical-camera-only" } },
            "cameras": [{ "id": "desk" }, { "id": OLD, "name": "USB Camera" }],
        }],
    })))
    .library
    .unwrap();
    assert_eq!(saved_name(&library, OLD).as_deref(), Some("USB Camera"));
    move_library(&mut library, &[moved(OLD, NEW)]);
    assert_eq!(library.camera.as_ref().unwrap().id, NEW);
    let scene = &library.scenes[0];
    assert_eq!(scene.cameras[1].id, NEW);
    let boxes = &scene.horizontal["sourceTransformOverrides"];
    assert!(boxes.get(other_camera_source_id(OLD)).is_none());
    assert_eq!(boxes[other_camera_source_id(NEW)]["width"], 0.3);
    assert_eq!(scene.updated_at, "then");
}

#[test]
fn a_running_camera_under_its_old_id_is_listed_once() {
    let status = serde_json::from_value(json!({ "revision": 1, "cameras": [{
        "cameraId": OLD, "state": "running", "main": true, "ready": true, "onStream": true,
    }]}))
    .unwrap();
    let all = entries(&status, &twins());
    let seen: Vec<_> = all
        .iter()
        .map(|camera| (camera.id.as_str(), camera.name.as_str(), camera.state))
        .collect();
    assert_eq!(
        seen,
        [
            (OLD, "USB Camera (1)", State::Running),
            (TWIN, "USB Camera (2)", State::Closed)
        ]
    );
}

#[test]
fn a_camera_goes_by_the_id_in_use() {
    let devices = twins();
    let used = [OLD, "desk"];
    let by = |id: &str| in_use(&devices, used.iter().copied(), id);
    assert_eq!(by(NEW), Some(OLD));
    assert_eq!(by(OLD), Some(OLD));
    assert_eq!(by("desk"), Some("desk"), "an unplugged one is itself");
    assert_eq!(by(TWIN), None);
}

#[test]
fn a_change_leaves_nothing_under_the_other_id() {
    let saved = json!({ OLD: "blur", TWIN: "picture" });
    let mut all = saved.as_object().cloned().unwrap();
    put_setting(&mut all, &twins(), NEW, Some(json!("off")));
    assert_eq!(json!(all), json!({ NEW: "off", TWIN: "picture" }));
    put_setting(&mut all, &twins(), OLD, None);
    assert_eq!(json!(all), json!({ TWIN: "picture" }));
}

/// Started with both plugged in, no camera says it was the saved one.
#[test]
fn an_id_from_before_a_fresh_start_is_nobodys() {
    let fresh = [
        camera(NEW, "USB Camera (1)", None),
        camera(TWIN, "USB Camera (2)", None),
    ];
    assert!(connected(&fresh, OLD).is_none());
    assert!(moved_cameras(&fresh, |_| Some("USB Camera".into())).is_empty());
    assert_eq!(in_use(&fresh, [NEW, TWIN].into_iter(), OLD), None);
}

/// Another camera in a USB port has the port's id beside its own.
#[test]
fn a_change_never_touches_what_a_usb_port_keeps() {
    let port = "camera:linux-v4l2:2f6465762f76346c2f62792d706174682f61";
    let brio = "camera:linux-v4l2:aa";
    let devices = [camera(brio, "BRIO", Some(port))];
    let mut all = json!({ port: "blur" }).as_object().cloned().unwrap();
    put_setting(&mut all, &devices, brio, Some(json!("off")));
    assert_eq!(json!(all), json!({ port: "blur", brio: "off" }));
    assert_eq!(other_id(&devices, brio), None);
    assert_eq!(other_id(&twins(), OLD), Some(NEW));
    assert_eq!(other_id(&twins(), NEW), Some(OLD));
    // Listed under its port, the by-id id is the camera's own.
    let twin = [camera(port, "USB Camera (1)", Some(brio))];
    let mut all = json!({ brio: "blur" }).as_object().cloned().unwrap();
    put_setting(&mut all, &twin, port, Some(json!("off")));
    assert_eq!(json!(all), json!({ port: "off" }));
}

/// Blur is on under the id in use and the id it is listed under next has an Off
/// from an earlier time. Nothing may say that Off.
#[test]
fn an_old_off_never_ends_the_blur_that_is_on() {
    let port = "camera:linux-v4l2:2f6465762f76346c2f62792d706174682f61";
    let by_id = "camera:linux-v4l2:aa";
    for (used, listed) in [(OLD, NEW), (NEW, OLD), (by_id, port), (port, by_id)] {
        let devices = [camera(listed, "USB Camera", Some(used))];
        let settings = |backgrounds: Value| {
            let all = json!({ "cameraBackgrounds": backgrounds }).to_string();
            StudioSettings::load(Some(&Value::String(all)))
        };
        let said = |studio: &StudioSettings| {
            let mut layout = json!({});
            say_off(&mut layout, Some(listed), &devices, studio);
            layout.get("cameraBackground").is_some()
        };
        let blur = json!({ "mode": "blur", "blurPct": 60 });
        let off = json!({ "mode": "off" });
        let chosen = json!({ "mode": "off", "coversIds": [used, listed] });
        assert!(
            !said(&settings(json!({ used: blur, listed: off }))),
            "{used}"
        );
        // The streamer's own Off is said.
        assert!(said(&settings(json!({ listed: chosen }))), "{used}");
        assert!(
            said(&settings(json!({ used: blur, listed: chosen }))),
            "{used}"
        );
        // One from before the camera had this other id may be another's.
        assert!(!said(&settings(json!({ listed: off }))), "{used}");
        assert!(!said(&settings(json!({ listed: blur }))), "{used}");
    }
}

/// The backend names a camera by the id it was opened under; the app's layout
/// goes by its own, also when a box is written back from the scene.
#[test]
fn the_backends_answer_is_read_in_the_apps_own_ids() {
    use crate::studio::scene_editor::{freeform_entry_overrides, layout_patch_for};

    let devices = twins();
    let ready = strings(&["camera:main", NEW]);
    let own = |id: &str| in_use(&devices, ready.iter().map(String::as_str), id).map(str::to_string);
    let id = other_camera_source_id;
    let place = |x: f64| json!({ "x": x, "y": 0.0, "width": 0.5, "height": 0.5 });
    let mut layout = json!({
        "arrangementMode": "freeform",
        BOXES_KEY: { "source:camera": place(0.0), id(OLD): place(0.1), id("gone"): place(0.2) },
        CAMERA_OPTIONS_KEY: { OLD: { "zoom": 120 } },
    });
    name_layout(&mut layout, own);
    assert_eq!(
        layout[BOXES_KEY],
        json!({ "source:camera": place(0.0), id(NEW): place(0.1), id("gone"): place(0.2) })
    );
    assert_eq!(layout[CAMERA_OPTIONS_KEY], json!({ NEW: { "zoom": 120 } }));

    let source = |id: &str, device: &str, x: f64| {
        json!({ "id": id, "name": "Camera", "kind": "camera", "deviceId": device,
            "visible": true, "transform": place(x), "defaultTransform": place(x) })
    };
    let mut raw = json!({
        "id": "scene:1", "name": "Scene", "outputs": [],
        "sources": [source("source:camera", OLD, 0.0), source(&id(OLD), OLD, 0.3)],
    });
    let mut scene: Scene = serde_json::from_value(raw.clone()).unwrap();
    name_scene(&mut scene, own);
    name_scene_json(&mut raw, own);
    let cameras: Vec<_> = scene
        .sources
        .iter()
        .map(|source| &source.device_id)
        .collect();
    assert_eq!(cameras, [&Some(OLD.to_string()), &Some(NEW.to_string())]);
    assert_eq!(scene.sources[1].id, id(OLD), "an edit is sent to this box");
    assert_eq!(raw["sources"][1]["deviceId"], NEW);

    // A drag, and Freeform remembered from before: one place per camera.
    let patch = layout_patch_for(&layout, &scene, Some(&id(OLD))).unwrap();
    let boxes = patch[BOXES_KEY].as_object().unwrap();
    assert_eq!(boxes.len(), 3);
    assert_eq!(boxes[&id(NEW)]["x"], 0.3);
    let memory = [("horizontal", layout[BOXES_KEY].as_object().unwrap().clone())].into();
    let entry = freeform_entry_overrides(&memory, "horizontal", &scene.sources, |_| place(0.9));
    assert_eq!(entry.len(), 3);
    assert_eq!(entry[&id(NEW)]["x"], 0.1);
}

#[test]
fn a_status_names_each_camera_once_by_the_apps_own_id() {
    let row = |id: &str, main: bool, reason: Value| {
        json!({ "cameraId": id, "state": "running", "main": main, "ready": true,
            "onStream": main, "reason": reason })
    };
    let mut status: CamerasStatus = serde_json::from_value(json!({ "revision": 1, "cameras": [
        row("camera:main", true, json!({ "code": "usb-shared", "otherCameraId": OLD })),
        row(OLD, false, json!({ "code": "usb-full", "otherCameraIds": [OLD, "camera:main"] })),
    ]}))
    .unwrap();
    let devices = twins();
    let own = |id: &str| {
        let known = ["camera:main", NEW];
        in_use(&devices, known.into_iter(), id).map(str::to_string)
    };
    name_status(&mut status, own);
    let status = serde_json::to_value(status).unwrap();
    assert_eq!(status["cameras"][0]["cameraId"], "camera:main");
    assert_eq!(status["cameras"][0]["reason"]["otherCameraId"], NEW);
    assert_eq!(status["cameras"][1]["cameraId"], NEW);
    assert_eq!(
        status["cameras"][1]["reason"]["otherCameraIds"],
        json!([NEW, "camera:main"])
    );

    let mut check: CameraSyncCheckStatus = serde_json::from_value(json!({
        "check": 1, "phase": "done", "claps": 3,
        "cameras": [{ "cameraId": "camera:main", "delayMs": 40 }, { "cameraId": OLD, "delayMs": 90 }],
    }))
    .unwrap();
    name_check(&mut check, own);
    let measured: Vec<_> = check.cameras.iter().map(|it| &it.camera_id).collect();
    assert_eq!(measured, ["camera:main", NEW]);
}
