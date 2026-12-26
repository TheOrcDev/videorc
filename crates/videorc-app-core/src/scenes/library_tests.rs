//! `hooks/use-scenes.ts`' loading and edits, as pure state.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::library::*;
use crate::scenes::migration::{StoredForMigration, default_scenes};
use crate::scenes::model::{NAME_TAKEN_ERROR, WORKING_SCENE_KEY};
use crate::scenes::v2::{
    DELETE_ON_STREAM_REASON, KEEP_ONE_SCENE_REASON, MainDisplay, SCENES_KEY, SceneLibrary,
    SceneShows,
};
use crate::studio::capture_config::default_capture_config;

const NOW: &str = "2026-11-15T12:00:00.000Z";

fn fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/desktop/src/renderer/src/lib/__fixtures__/scenes")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn load(scenes: Option<&Value>, storage: &Value) -> Loaded {
    let config = default_capture_config(NOW);
    load_scenes(&StoredScenes {
        scenes,
        migration: StoredForMigration {
            read_only: false,
            v1_library: storage.get("videorc.scene-presets.v1"),
            working_scene: storage.get(WORKING_SCENE_KEY),
            capture_config: &config,
            global_shortcuts: storage
                .get("videorc.settings")
                .and_then(|settings| settings.get("globalShortcuts")),
            now: NOW,
            platform: None,
        },
    })
}

fn display_one() -> MainDisplay {
    MainDisplay {
        id: "screen:1".into(),
        name: "Display 1".into(),
        display_uuid: None,
    }
}

fn state() -> ScenesState {
    ScenesState {
        library: SceneLibrary {
            scenes: default_scenes(Some(&display_one()), NOW),
            on_stream_id: "default-screen-camera".into(),
            pending_shortcuts: None,
            vertical_layouts_repaired: true,
            camera: None,
            kept: Default::default(),
        },
        read_only: false,
        error: None,
        migrated_shortcuts: None,
        unwritten: false,
    }
}

fn ids(library: &SceneLibrary) -> Vec<&str> {
    library
        .scenes
        .iter()
        .map(|scene| scene.id.as_str())
        .collect()
}

#[test]
fn a_stored_library_loads_as_it_is() {
    let stored = state().library.to_json();
    let loaded = load(Some(&stored), &json!({}));
    assert_eq!(loaded.repair, None);
    assert_eq!(loaded.state, state());
}

#[test]
fn a_library_from_0_34_is_repaired_before_the_studio_reads_it() {
    let owner = fixture("v2-vertical-camera-only");
    let loaded = load(owner.get(SCENES_KEY), &owner);
    let repair = loaded.repair.expect("a repair to store first");
    assert_eq!(
        repair.repaired,
        ["default-screen-camera", "default-side-by-side"]
    );
    assert!(loaded.state.library.vertical_layouts_repaired);
    assert!(!loaded.state.unwritten);
}

#[test]
fn no_library_migrates_and_keeps_the_moved_keys_until_settled() {
    let storage = fixture("builtin-user-layout-keys");
    let loaded = load(None, &storage);
    assert_eq!(loaded.repair, None);
    let state = loaded.state;
    assert!(state.unwritten);
    assert!(!state.read_only);
    let keys = state.migrated_shortcuts.clone().unwrap();
    assert_eq!(state.library.pending_shortcuts.as_ref(), Some(&keys));
    assert_eq!(keys["scenes"]["default-screen-camera"], "Control+Alt+1");
    // The migration is stored once, with its keys, until the settings hold
    // them.
    assert_eq!(state.pending_write(), Some(state.library.clone()));
    let settled = state.settle_shortcuts().unwrap().unwrap();
    assert_eq!(settled.pending_shortcuts, None);
    let mut after = state.clone();
    after.shortcuts_settled(settled.clone());
    assert_eq!(after.migrated_shortcuts, None);
    assert!(!after.unwritten);
    assert_eq!(after.settle_shortcuts(), Ok(None));
    // A later launch replays keys a launch never settled.
    let replay = load(Some(&state.library.to_json()), &json!({}));
    assert_eq!(replay.state.migrated_shortcuts, Some(keys));
}

#[test]
fn an_unknown_version_is_today_s_setup_in_memory_never_written() {
    let unknown = fixture("unknown-version");
    let loaded = load(unknown.get(SCENES_KEY), &unknown);
    let state = loaded.state;
    assert!(state.read_only);
    assert!(!state.unwritten);
    assert_eq!(state.migrated_shortcuts, None);
    assert_eq!(state.library.pending_shortcuts, None);
    assert_eq!(state.pending_write(), None);
    assert_eq!(
        state.move_scene("default-screen-only", 0),
        Err(Refused::ReadOnly)
    );
    assert_eq!(state.name_main_display(&display_one()), None);
}

#[test]
fn new_scenes_go_at_the_end_and_a_duplicate_after_its_original() {
    let state = state();
    let mut added = state.library.scenes[1].clone();
    added.id = "figma".into();
    added.name = "Figma".into();
    let at_end = state.insert(std::slice::from_ref(&added), None).unwrap();
    assert_eq!(ids(&at_end).last(), Some(&"figma"));
    let after = state
        .insert(std::slice::from_ref(&added), Some("default-screen-camera"))
        .unwrap();
    assert_eq!(ids(&after)[1], "figma");
    // A taken name or id is refused, never renamed here.
    let mut taken = added.clone();
    taken.name = "screen only".into();
    assert_eq!(
        state.insert(&[taken], None),
        Err(Refused::Name(NAME_TAKEN_ERROR))
    );
    let mut same_id = added;
    same_id.id = "default-screen-only".into();
    assert_eq!(state.insert(&[same_id], None), Err(Refused::Invalid));
}

#[test]
fn a_scene_is_replaced_and_renamed_in_its_place() {
    let state = state();
    let mut edited = state.library.scenes[2].clone();
    edited.shows = SceneShows::TestPattern;
    let replaced = state.replace(&edited).unwrap();
    assert_eq!(replaced.scenes[2].shows, SceneShows::TestPattern);
    let renamed = state
        .rename("default-camera-only", "  Talk  ", "later")
        .unwrap();
    assert_eq!(renamed.scenes[2].name, "Talk");
    assert_eq!(renamed.scenes[2].updated_at, "later");
    assert_eq!(
        state.rename("default-camera-only", "Screen only", "later"),
        Err(Refused::Name(NAME_TAKEN_ERROR))
    );
    assert_eq!(state.rename("gone", "Talk", "later"), Err(Refused::Nothing));
}

#[test]
fn reordering_and_the_scene_on_stream() {
    let state = state();
    let moved = state.move_scene("default-side-by-side", 0).unwrap();
    assert_eq!(ids(&moved)[0], "default-side-by-side");
    assert_eq!(
        state.move_scene("default-screen-camera", 0),
        Err(Refused::Nothing)
    );
    assert_eq!(state.set_on_stream("default-screen-camera"), Ok(None));
    let on = state.set_on_stream("default-camera-only").unwrap().unwrap();
    assert_eq!(on.on_stream_id, "default-camera-only");
    assert_eq!(state.set_on_stream("gone"), Err(Refused::Nothing));
}

#[test]
fn deleting_the_scene_on_stream_names_the_one_before_it_in_the_same_write() {
    let mut state = state();
    state.library.on_stream_id = "default-camera-only".into();
    let removed = state.remove("default-camera-only", false).unwrap();
    assert_eq!(removed.on_stream_id, "default-screen-only");
    assert!(!ids(&removed).contains(&"default-camera-only"));
    assert_eq!(
        state.remove("default-camera-only", true),
        Err(Refused::Delete(Some(DELETE_ON_STREAM_REASON)))
    );
    let other = state.remove("default-side-by-side", true).unwrap();
    assert_eq!(other.on_stream_id, "default-camera-only");
    let mut last = state.clone();
    last.library.scenes.truncate(1);
    last.library.on_stream_id = last.library.scenes[0].id.clone();
    assert_eq!(
        last.remove("default-screen-camera", false),
        Err(Refused::Delete(Some(KEEP_ONE_SCENE_REASON)))
    );
}

#[test]
fn the_main_display_is_named_once_and_first_run_edits_keep_the_scenes() {
    let mut waiting = state();
    waiting.library.scenes = default_scenes(None, NOW);
    let named = waiting.name_main_display(&display_one()).unwrap();
    assert_eq!(named.scenes, default_scenes(Some(&display_one()), NOW));
    waiting.written(named);
    assert_eq!(waiting.name_main_display(&display_one()), None);
    let state = state();
    let looked = state
        .replace_all(|scenes| {
            scenes
                .iter()
                .cloned()
                .map(|mut scene| {
                    scene.horizontal["cameraShape"] = json!("circle");
                    scene
                })
                .collect()
        })
        .unwrap();
    assert!(
        looked
            .scenes
            .iter()
            .all(|scene| scene.horizontal["cameraShape"] == "circle")
    );
    assert_eq!(
        state.replace_all(|scenes| scenes[..1].to_vec()),
        Err(Refused::Invalid)
    );
}

#[test]
fn picking_a_windows_screen_in_one_scene_leaves_other_old_scenes_unchanged() {
    use crate::scenes::model::{GapSource, GapState, SourceGap, scene_source_gaps};
    use crate::scenes::v2::Orientation;
    use crate::scenes::view::{saved_scene_view, scene_display_refreshed, scene_with_shows};
    use videorc_protocol::{Device, DeviceKind, DeviceStatus};

    const OLD_A: &str = "screen:dxgi:0000000000006021:0";
    const OLD_B: &str = "screen:dxgi:0000000000006021:1";
    const MON_A: &str = "screen:dxgi:monitor:00112233445566778899aabbccddeeff";
    const MON_B: &str = "screen:dxgi:monitor:ffeeddccbbaa99887766554433221100";

    let screen = |id: &str, name: &str, only_known_display: Option<bool>| Device {
        app: None,
        window_title: None,
        display_uuid: None,
        alternate_id: None,
        builtin: None,
        only_known_display,
        id: id.into(),
        name: name.into(),
        kind: DeviceKind::Screen,
        status: DeviceStatus::Available,
        detail: None,
        width: Some(1920),
        height: Some(1080),
    };
    let camera = Device {
        app: None,
        window_title: None,
        display_uuid: None,
        alternate_id: None,
        builtin: None,
        only_known_display: None,
        id: "camera:1".into(),
        name: "Webcam".into(),
        kind: DeviceKind::Camera,
        status: DeviceStatus::Available,
        detail: None,
        width: Some(1920),
        height: Some(1080),
    };
    let shared_camera = json!({ "cameraId": "camera:1", "cameraName": "Webcam" });

    let old_a = MainDisplay {
        id: OLD_A.into(),
        name: "Display 1".into(),
        display_uuid: None,
    };
    let mut scenes = default_scenes(Some(&old_a), NOW);
    // Custom scene holding the same old 0.39.16 screen ID.
    let mut custom_same = scenes[1].clone();
    custom_same.id = "custom-same-old".into();
    custom_same.name = "Coding".into();
    scenes.push(custom_same);
    // Custom scene holding a different old 0.39.16 screen ID.
    let mut custom_other = scenes[1].clone();
    custom_other.id = "custom-other-old".into();
    custom_other.name = "Notes".into();
    custom_other.shows = SceneShows::Display {
        screen_id: OLD_B.into(),
        screen_name: Some("Display 2".into()),
        screen_uuid: None,
    };
    scenes.push(custom_other);

    let library = SceneLibrary {
        scenes,
        on_stream_id: "default-screen-only".into(),
        pending_shortcuts: None,
        vertical_layouts_repaired: true,
        camera: None,
        kept: Default::default(),
    };

    // 1. With one known monitor (`only_known_display: Some(true)`), every old
    //    display scene (all three defaults + custom scenes) keeps the screen
    //    without asking.
    let one_monitor = [screen(MON_A, "QEMU Monitor", Some(true)), camera.clone()];
    for scene in &library.scenes {
        if matches!(scene.shows, SceneShows::Display { .. }) {
            let view = saved_scene_view(scene, Orientation::Horizontal, &shared_camera);
            assert_eq!(
                scene_source_gaps(&view.visual, &one_monitor),
                vec![],
                "scene {} should resolve without asking on a single-monitor PC",
                scene.id
            );
            let refreshed = scene_display_refreshed(scene, &one_monitor).unwrap();
            assert_eq!(
                refreshed.shows,
                SceneShows::Display {
                    screen_id: MON_A.into(),
                    screen_name: Some("QEMU Monitor".into()),
                    screen_uuid: None,
                }
            );
        }
    }

    // 2. With two real monitors (`only_known_display: None`), picking a screen
    //    for one scene updates only that scene and leaves every other old scene
    //    unchanged (both scenes with the same old ID and scenes with a
    //    different old ID), because an old LUID+output ID can mean two
    //    different monitors across boots or reorders.
    let mut state = ScenesState {
        library,
        read_only: false,
        error: None,
        migrated_shortcuts: None,
        unwritten: false,
    };
    let active = state
        .library
        .scenes
        .iter()
        .find(|scene| scene.id == "default-screen-only")
        .unwrap()
        .clone();
    let picked = scene_with_shows(
        &active,
        SceneShows::Display {
            screen_id: MON_A.into(),
            screen_name: Some("Acme 27 (1)".into()),
            screen_uuid: None,
        },
        "2026-12-25T05:00:00.000Z",
    )
    .unwrap();
    let updated = state.replace(&picked).unwrap();
    state.written(updated);

    let shows_of = |id: &str| {
        state
            .library
            .scenes
            .iter()
            .find(|scene| scene.id == id)
            .unwrap()
            .shows
            .clone()
    };
    assert_eq!(
        shows_of("default-screen-only"),
        SceneShows::Display {
            screen_id: MON_A.into(),
            screen_name: Some("Acme 27 (1)".into()),
            screen_uuid: None,
        }
    );
    for unchanged_same_old in [
        "default-screen-camera",
        "default-side-by-side",
        "custom-same-old",
    ] {
        assert_eq!(
            shows_of(unchanged_same_old),
            SceneShows::Display {
                screen_id: OLD_A.into(),
                screen_name: Some("Display 1".into()),
                screen_uuid: None,
            },
            "{unchanged_same_old} must keep its old ID until the user picks for it"
        );
    }
    assert_eq!(
        shows_of("custom-other-old"),
        SceneShows::Display {
            screen_id: OLD_B.into(),
            screen_name: Some("Display 2".into()),
            screen_uuid: None,
        }
    );
    assert_eq!(shows_of("default-camera-only"), SceneShows::None);

    // Every untouched old scene still asks on a two-monitor PC, while the
    // picked scene stays ready after a restart or monitor reorder.
    let two_monitors_reordered = [
        screen(MON_B, "Acme 27 (2)", None),
        screen(MON_A, "Acme 27 (1)", None),
        camera,
    ];
    let picked_view = saved_scene_view(
        state
            .library
            .scenes
            .iter()
            .find(|scene| scene.id == "default-screen-only")
            .unwrap(),
        Orientation::Horizontal,
        &shared_camera,
    );
    assert_eq!(
        scene_source_gaps(&picked_view.visual, &two_monitors_reordered),
        vec![]
    );
    for untouched in [
        "default-screen-camera",
        "default-side-by-side",
        "custom-same-old",
        "custom-other-old",
    ] {
        let view = saved_scene_view(
            state
                .library
                .scenes
                .iter()
                .find(|scene| scene.id == untouched)
                .unwrap(),
            Orientation::Horizontal,
            &shared_camera,
        );
        assert_eq!(
            scene_source_gaps(&view.visual, &two_monitors_reordered),
            vec![SourceGap {
                source: GapSource::Screen,
                state: GapState::Unavailable,
            }],
            "{untouched} must still require choosing a screen on a two-monitor PC"
        );
    }
}

/// A library with no scene this build can read: the new one is made beside
/// the stored scenes, never in their place.
#[test]
fn a_library_with_no_usable_scene_is_made_anew_beside_the_stored_ones() {
    let mut unread = state().library.scenes[0].to_json();
    unread["background"] = json!({"assetId": "live-not-known-here-calm"});
    let id = unread["id"].clone();
    let stored =
        json!({"version": 2, "scenes": [unread], "onStreamId": id.clone(), "notKnownHere": "kept"});
    let storage = json!({"videorc.settings": {"globalShortcuts": {
        "scenes": {id.as_str().unwrap(): "Control+Alt+9"}
    }}});
    let loaded = load(Some(&stored), &storage);
    assert!(!loaded.state.read_only);
    let library = loaded.state.pending_write().expect("stored once");
    assert!(!library.scenes.is_empty());
    let written = library.to_json();
    assert_eq!(written["scenes"][0], stored["scenes"][0]);
    assert_eq!(written["notKnownHere"], "kept");
    assert_eq!(
        written["scenes"].as_array().unwrap().len(),
        library.scenes.len() + 1
    );
    // Its own id and name: a version that reads both lists both. The stored
    // scene keeps its shortcut.
    let unread = &stored["scenes"][0];
    assert_eq!(library.scenes[0].id, format!("{}-2", id.as_str().unwrap()));
    assert_eq!(library.scenes[0].name, "Screen + camera 2");
    assert_eq!(library.on_stream_id, library.scenes[0].id);
    assert_eq!(
        library.pending_shortcuts.as_ref().unwrap()["scenes"],
        json!({id.as_str().unwrap(): "Control+Alt+9"})
    );
    let written_ids: Vec<&Value> = written["scenes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|scene| scene["id"] == unread["id"] || scene["name"] == unread["name"])
        .collect();
    assert_eq!(written_ids, [unread]);
    // Read again, the new scenes are the ones listed and the old one stays.
    let again = load(Some(&written), &json!({})).state.library;
    assert_eq!(again.scenes, library.scenes);
    assert_eq!(again.to_json()["scenes"][0], stored["scenes"][0]);
}

/// A field this build couldn't read, then set, then cleared, stays cleared:
/// the stored one doesn't come back later in the same session.
#[test]
fn a_cleared_field_never_comes_back_from_the_stored_scene() {
    let mut stored = state().library.to_json();
    stored["scenes"][0]["cloud"] = json!({"version": "newer"});
    stored["scenes"][0]["notKnownHere"] = json!(7);
    let mut state = load(Some(&stored), &json!({})).state;
    let mut scene = state.library.scenes[0].clone();
    assert_eq!(scene.cloud, None);

    let mut save = |scene: &crate::scenes::v2::Scene| {
        let library = state.replace(scene).unwrap();
        let written = library.to_json()["scenes"][0].clone();
        state.written(library);
        written
    };
    // Untouched by another edit.
    scene.name = "Renamed".into();
    assert_eq!(save(&scene)["cloud"], json!({"version": "newer"}));
    scene.cloud = Some(json!({"version": 1}));
    assert_eq!(save(&scene)["cloud"], json!({"version": 1}));
    scene.cloud = None;
    let cleared = save(&scene);
    assert_eq!(cleared.get("cloud"), None);
    assert_eq!(cleared["notKnownHere"], 7);
}
