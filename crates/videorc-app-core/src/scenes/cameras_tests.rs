use videorc_protocol::{Device, DeviceKind, DeviceStatus};

use super::*;
use crate::scenes::store::hydrate_scenes;

fn camera(id: &str) -> SceneCamera {
    SceneCamera {
        id: id.to_string(),
        name: Some(format!("{id} name")),
        close_up: false,
    }
}

fn device(id: &str, status: DeviceStatus) -> Device {
    Device {
        id: id.to_string(),
        name: format!("{id} name"),
        kind: DeviceKind::Camera,
        status,
        detail: None,
        width: None,
        height: None,
        app: None,
        window_title: None,
        display_uuid: None,
        alternate_id: None,
        builtin: None,
        only_known_display: None,
    }
}

/// Two scenes as an older Videorc stored them.
fn library() -> SceneLibrary {
    let layout = |preset: &str| json!({ "layoutPreset": preset });
    let scene = |id: &str| {
        json!({
            "id": id, "name": id, "createdAt": "then", "updatedAt": "then",
            "shows": { "kind": "none" },
            "layouts": {
                "horizontal": layout("camera-only"),
                "vertical": layout("vertical-camera-only"),
            },
            "background": null,
        })
    };
    hydrate_scenes(Some(&json!({
        "version": 2, "scenes": [scene("talking"), scene("drawing")], "onStreamId": "talking",
    })))
    .library
    .expect("the library reads")
}

fn ids(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

fn camera_of(library: &SceneLibrary, scene: usize, ready: &[&str], sources: &Value) -> Value {
    let ready = ids(ready);
    let devices = [
        device("desk", DeviceStatus::Available),
        device("overhead", DeviceStatus::Available),
        device("wide", DeviceStatus::Unavailable),
    ];
    CameraChoice {
        ready: &ready,
        devices: &devices,
        sources,
    }
    .sources_for(&library.scenes[scene], library)
}

#[test]
fn an_older_library_reads_and_writes_back_without_a_camera() {
    let library = library();
    let stored = library.to_json();
    assert!(stored.get("camera").is_none());
    assert!(stored["scenes"][0].get("cameras").is_none());
    let sources = json!({ "cameraId": "desk", "cameraName": "Desk", "screenId": "s" });
    // Exactly the sources in use, ready cameras or not.
    assert_eq!(camera_of(&library, 0, &[], &sources), sources);
    assert_eq!(
        camera_of(&library, 0, &["desk", "overhead"], &sources),
        sources
    );
}

#[test]
fn a_cut_is_the_scenes_and_the_others_keep_theirs() {
    let ready = ids(&["desk", "overhead"]);
    let library = remember_scene_camera(
        &library(),
        "drawing",
        Some(&camera("desk")),
        &camera("overhead"),
        &ready,
        "now",
    )
    .expect("a change");
    assert_eq!(library.scenes[0].updated_at, "then");
    assert_eq!(library.scenes[1].updated_at, "now");
    let now = json!({ "cameraId": "overhead", "cameraName": "overhead name" });
    assert_eq!(
        camera_of(&library, 0, &["desk", "overhead"], &now)["cameraId"],
        "desk"
    );
    assert_eq!(
        camera_of(&library, 1, &["desk", "overhead"], &now)["cameraId"],
        "overhead"
    );
    // It survives the store.
    let read = hydrate_scenes(Some(&library.to_json())).library.unwrap();
    assert_eq!(read, library);
    // The same cut again writes nothing.
    assert_eq!(
        remember_scene_camera(
            &library,
            "drawing",
            Some(&camera("overhead")),
            &camera("overhead"),
            &ready,
            "later",
        ),
        None
    );
}

#[test]
fn a_camera_that_is_not_there_leaves_the_one_in_use() {
    let mut library = library();
    library.scenes[0].cameras = vec![camera("wide")];
    library.scenes[1].cameras = vec![camera("overhead")];
    let sources = json!({ "cameraId": "desk", "cameraName": "Desk" });
    // Unplugged.
    assert_eq!(camera_of(&library, 0, &["desk", "wide"], &sources), sources);
    // No longer a ready camera.
    assert_eq!(camera_of(&library, 1, &["desk", "wide"], &sources), sources);
    // One camera again: every scene shares it.
    assert_eq!(camera_of(&library, 1, &[], &sources), sources);
    // Off is off in every scene.
    let off = json!({ "cameraOff": true });
    assert_eq!(camera_of(&library, 1, &["desk", "overhead"], &off), off);
}

#[test]
fn the_camera_of_the_other_scenes_is_replaced_once_it_is_no_longer_ready() {
    let mut library = library();
    library.camera = Some(camera("old"));
    let ready = ids(&["desk", "overhead"]);
    let library = remember_scene_camera(
        &library,
        "drawing",
        Some(&camera("desk")),
        &camera("overhead"),
        &ready,
        "now",
    )
    .unwrap();
    assert_eq!(library.camera, Some(camera("desk")));
}

#[test]
fn one_ready_camera_is_never_remembered() {
    let picked = camera("overhead");
    assert_eq!(
        remember_scene_camera(&library(), "talking", None, &picked, &[], "now"),
        None
    );
}

#[test]
fn a_broken_camera_never_costs_the_scene() {
    let mut raw = library().to_json();
    raw["scenes"][0]["cameras"] = json!([3, { "id": "" }, { "id": "desk" }, { "id": "desk" }]);
    raw["scenes"][1]["cameras"] = json!("overhead");
    raw["camera"] = json!([]);
    let read = hydrate_scenes(Some(&raw)).library.unwrap();
    assert_eq!(read.scenes.len(), 2);
    assert_eq!(
        read.scenes[0].cameras,
        [SceneCamera {
            id: "desk".into(),
            name: None,
            close_up: false,
        }]
    );
    assert!(read.scenes[1].cameras.is_empty() && read.camera.is_none());
}

#[test]
fn only_a_layout_for_more_cameras_names_another() {
    let ready = ids(&["desk", "wide", "overhead"]);
    let others = |layout: Value, main: Option<&str>, second: Option<&str>, away: &[&str]| {
        other_cameras(&layout, main, second, &ready, |id| !away.contains(&id))
    };
    let split = json!({ "layoutPreset": "dual-split", "arrangementMode": "preset" });
    let pip = json!({ "layoutPreset": "vertical-camera-pip" });
    for one in [
        "screen-camera",
        "camera-only",
        "side-by-side",
        "vertical-split",
    ] {
        let layout = json!({ "layoutPreset": one });
        assert!(others(layout, Some("desk"), Some("wide"), &[]).is_empty());
    }
    // A layout that never had one starts with a camera that is there.
    assert_eq!(others(split.clone(), Some("desk"), None, &[]), ["wide"]);
    assert_eq!(
        others(split.clone(), Some("desk"), None, &["wide"]),
        ["overhead"]
    );
    // The main camera is never its own second one.
    assert_eq!(
        others(pip.clone(), Some("wide"), Some("wide"), &[]),
        ["desk"]
    );
    assert!(
        others(split.clone(), None, Some("wide"), &[]).is_empty(),
        "camera off"
    );
    // The scene's own keeps its box while it is unplugged, beside a camera that
    // could stand in: viewers never see one nobody picked. Off the ready list it
    // is off air, and nobody takes its place either.
    for layout in [&split, &pip] {
        for away in [&[][..], &["overhead"], &["overhead", "wide"]] {
            assert_eq!(
                others(layout.clone(), Some("desk"), Some("overhead"), away),
                ["overhead"]
            );
        }
        for ready in [&["desk", "wide"][..], &[]] {
            let ready = ids(ready);
            let shown = other_cameras(layout, Some("desk"), Some("overhead"), &ready, |_| true);
            assert!(shown.is_empty(), "{shown:?}");
        }
    }
    let one = ids(&["desk"]);
    assert!(other_cameras(&split, Some("desk"), None, &one, |_| true).is_empty());

    let free = json!({
        "layoutPreset": "camera-only", "arrangementMode": "freeform",
        "sourceTransformOverrides": {
            "source:base": {}, "source:camera": {},
            "source:camera:overhead": {}, "source:camera:wide": {}, "source:camera:gone": {}
        }
    });
    assert_eq!(
        others(free.clone(), Some("desk"), None, &[]),
        ["wide", "overhead"]
    );
    assert_eq!(others(free, Some("wide"), None, &[]), ["overhead"]);
}

#[test]
fn a_second_camera_never_replaces_the_scenes_own_one() {
    let mut library = library();
    library.scenes[0].cameras = vec![camera("wide")];
    let id = library.scenes[0].id.clone();
    // "wide" is away and "desk" stands in for it.
    let next =
        remember_second_camera(&library, &id, &camera("desk"), &camera("overhead"), "now").unwrap();
    assert_eq!(next.scenes[0].cameras, [camera("wide"), camera("overhead")]);
    assert_eq!(
        remember_second_camera(&next, &id, &camera("desk"), &camera("overhead"), "now"),
        None
    );
}

/// A twin plugged in while a show runs: the scene finds its camera, under the
/// id it is ready under.
#[test]
fn a_scene_finds_its_camera_under_the_id_it_runs_by() {
    let mut library = library();
    library.scenes[0].cameras = vec![camera("desk")];
    let now = Device {
        alternate_id: Some("desk".into()),
        ..device("desk~1", DeviceStatus::Available)
    };
    let choice = |ready: &[String]| {
        CameraChoice {
            ready,
            devices: &[now.clone(), device("overhead", DeviceStatus::Available)],
            sources: &json!({ "cameraId": "overhead" }),
        }
        .sources_for(&library.scenes[0], &library)
    };
    let sources = choice(&ids(&["desk", "overhead"]));
    assert_eq!(sources["cameraId"], "desk");
    assert_eq!(sources["cameraName"], "desk~1 name");
    // And a scene that kept the other id shows the one that runs.
    let mut library = library.clone();
    library.scenes[0].cameras = vec![camera("desk~1")];
    let sources = CameraChoice {
        ready: &ids(&["desk", "overhead"]),
        devices: std::slice::from_ref(&now),
        sources: &json!({ "cameraId": "overhead" }),
    }
    .sources_for(&library.scenes[0], &library);
    assert_eq!(sources["cameraId"], "desk");
}

#[test]
fn a_scene_remembers_the_close_up_with_its_camera_even_with_one_camera() {
    let ready = ids(&["desk"]);
    let close = SceneCamera {
        close_up: true,
        ..camera("desk")
    };
    let library = remember_scene_camera(
        &library(),
        "drawing",
        Some(&camera("desk")),
        &close,
        &ready,
        "now",
    )
    .expect("a change");
    let read = hydrate_scenes(Some(&library.to_json())).library.unwrap();
    assert_eq!(read, library, "it survives the store");
    let whole = json!({ "cameraId": "desk", "cameraName": "desk name" });
    let mut framed = whole.clone();
    framed["cameraCloseUp"] = json!("desk");
    assert_eq!(camera_of(&library, 1, &["desk"], &whole), framed);
    // The other scene keeps the whole camera.
    assert_eq!(camera_of(&library, 0, &["desk"], &framed), whole);
    // Back to the whole camera is a change of its own.
    let back = remember_scene_camera(&library, "drawing", None, &camera("desk"), &ready, "later");
    assert!(back.is_some_and(|library| !library.scenes[1].cameras[0].close_up));
}
