//! `lib/camera-background-view.test.ts`, case for case.

use serde_json::json;
use videorc_protocol::{CameraBackgroundMode, CameraBackgroundStageState, CameraBackgroundStatus};

use super::*;

fn off() -> Value {
    default_camera_background()
}

fn with(fields: Value) -> Value {
    let mut out = off();
    for (key, value) in fields.as_object().unwrap() {
        out[key] = value.clone();
    }
    out
}

fn images() -> Vec<Image> {
    vec![
        Image {
            asset_id: "builtin-bg-01".into(),
            name: "Dusk".into(),
            picture: Some("/assets/dusk.webp".into()),
        },
        Image {
            asset_id: "builtin-bg-06".into(),
            name: "Loft".into(),
            picture: None,
        },
        Image {
            asset_id: "imported-1".into(),
            name: "My office".into(),
            picture: None,
        },
    ]
}

#[test]
fn each_tile_makes_one_background_keeping_the_rest_of_the_pick() {
    let tuned = with(
        json!({"blurPct": 55, "key": {"similarityPct": 44, "smoothnessPct": 5, "spillPct": 21}}),
    );
    let mut slight = tuned.clone();
    slight["mode"] = json!("blur");
    slight["blurPct"] = json!(30);
    assert_eq!(background_for_choice(&tuned, &ChoiceId::SlightBlur), slight);
    let strong = background_for_choice(&tuned, &ChoiceId::StrongBlur);
    assert_eq!(
        (strong["mode"].clone(), strong["blurPct"].clone()),
        (json!("blur"), json!(70))
    );
    let mut blue = tuned.clone();
    blue["mode"] = json!("blue");
    assert_eq!(background_for_choice(&tuned, &ChoiceId::Blue), blue);
    let mut back_off = tuned.clone();
    back_off["mode"] = json!("off");
    assert_eq!(background_for_choice(&blue, &ChoiceId::Off), back_off);
    let mut image = tuned.clone();
    image["mode"] = json!("image");
    image["assetId"] = json!("builtin-bg-06");
    assert_eq!(
        background_for_choice(&tuned, &ChoiceId::Image("builtin-bg-06".into())),
        image
    );
}

#[test]
fn the_pick_lights_its_tile_and_the_nearer_blur_mark() {
    assert_eq!(choice_id(&off()), Some(ChoiceId::Off));
    assert_eq!(
        choice_id(&with(json!({"mode": "blur", "blurPct": 30}))),
        Some(ChoiceId::SlightBlur)
    );
    assert_eq!(
        choice_id(&with(json!({"mode": "blur", "blurPct": 50}))),
        Some(ChoiceId::SlightBlur)
    );
    assert_eq!(
        choice_id(&with(json!({"mode": "blur", "blurPct": 51}))),
        Some(ChoiceId::StrongBlur)
    );
    assert_eq!(
        choice_id(&with(json!({"mode": "image", "assetId": "loft"}))),
        Some(ChoiceId::Image("loft".into()))
    );
    assert_eq!(choice_id(&with(json!({"mode": "image"}))), None);
    assert_eq!(
        choice_id(&with(json!({"mode": "green"}))),
        Some(ChoiceId::Green)
    );
    assert_eq!(choice_id(&with(json!({"mode": "video"}))), None);
    assert_eq!(choice_id(&with(json!({"mode": "cutout"}))), None);
    assert_eq!(ChoiceId::Image("loft".into()).as_string(), "image:loft");
}

#[test]
fn the_pick_in_words() {
    let label = |fields: Value| value_label(&with(fields), &images());
    assert_eq!(label(json!({})), "Off");
    assert_eq!(label(json!({"mode": "blur", "blurPct": 30})), "Slight blur");
    assert_eq!(label(json!({"mode": "blur", "blurPct": 70})), "Strong blur");
    assert_eq!(label(json!({"mode": "blur", "blurPct": 64})), "Blur 64%");
    assert_eq!(
        label(json!({"mode": "image", "assetId": "imported-1"})),
        "My office"
    );
    assert_eq!(
        label(json!({"mode": "image", "assetId": "gone"})),
        "Picture"
    );
    assert_eq!(label(json!({"mode": "green"})), "Green screen");
    assert_eq!(label(json!({"mode": "blue"})), "Blue screen");
}

fn input<'a>(images: &'a [Image], camera: bool, room: bool, platform: &'a str) -> ChoicesInput<'a> {
    ChoicesInput {
        images,
        camera_selected: camera,
        effects_lock: effects_lock(room, None),
        platform: Some(platform),
        image_limit: None,
    }
}

#[test]
fn off_the_blurs_the_pictures_and_the_screens_in_groups() {
    let images = images();
    let choices = choices(&ChoicesInput {
        image_limit: Some(2),
        ..input(&images, true, false, "darwin")
    });
    let rows: Vec<(&str, &str)> = choices
        .iter()
        .map(|choice| (choice.group.label(), choice.label.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            ("Blur", "Off"),
            ("Blur", "Slight blur"),
            ("Blur", "Strong blur"),
            ("Images", "Dusk"),
            ("Images", "Loft"),
            ("Screen behind you", "Green screen"),
            ("Screen behind you", "Blue screen"),
        ]
    );
    assert!(
        choices
            .iter()
            .all(|choice| choice.disabled_reason.is_none())
    );
    assert_eq!(choices[3].picture.as_deref(), Some("/assets/dusk.webp"));
}

#[test]
fn an_open_room_disables_the_effects_only() {
    let images = images();
    let reasons: Vec<(String, Option<&str>)> = choices(&input(&images, true, true, "darwin"))
        .into_iter()
        .map(|choice| (choice.id.as_string(), choice.disabled_reason))
        .collect();
    let room = Some(ROOM_BACKGROUND_UNAVAILABLE);
    assert_eq!(
        reasons,
        [
            ("off".to_string(), None),
            ("slight-blur".to_string(), room),
            ("strong-blur".to_string(), room),
            ("image:builtin-bg-01".to_string(), room),
            ("image:builtin-bg-06".to_string(), room),
            ("image:imported-1".to_string(), room),
            ("green".to_string(), None),
            ("blue".to_string(), None),
        ]
    );
}

/// Plan 279: the cameras with an effect took every place.
#[test]
fn a_camera_over_the_limit_keeps_off_and_the_screens() {
    let images = images();
    for (limit, words) in [
        (1, "Background effects run on one camera at a time."),
        (2, "Background effects run on two cameras at a time."),
    ] {
        let lock = effects_lock(false, Some(limit));
        assert_eq!(lock, Some(words));
        let choices = choices(&ChoicesInput {
            effects_lock: lock,
            ..input(&images, true, false, "darwin")
        });
        for choice in &choices {
            let free = matches!(choice.id, ChoiceId::Off | ChoiceId::Green | ChoiceId::Blue);
            assert_eq!(
                choice.disabled_reason,
                (!free).then_some(words),
                "{}",
                choice.label
            );
        }
        // The Scene page's section and Images' door say the same.
        let section = background_section_view(&off(), &images, true, lock, Some("darwin"));
        assert_eq!(section.reason, Some(words));
        assert_eq!(
            use_as_camera_background_reason(&off(), "imported-1", true, lock, Some("darwin")),
            Some(words)
        );
    }
    // A room closes every effect, so it is said first.
    assert_eq!(
        effects_lock(true, Some(2)),
        Some(ROOM_BACKGROUND_UNAVAILABLE)
    );
    assert_eq!(effects_lock(false, None), None);
}

#[test]
fn waits_for_the_platforms_stage_and_for_a_camera() {
    assert_eq!(platform_reason(Some("darwin")), None);
    assert_eq!(
        platform_reason(Some("win32")),
        Some("Background effects come to Windows in a later update.")
    );
    assert_eq!(
        platform_reason(Some("linux")),
        Some("Background effects come to Linux in a later update.")
    );
    let images = images();
    let open: Vec<String> = choices(&input(&images, true, false, "win32"))
        .into_iter()
        .filter(|choice| choice.disabled_reason.is_none())
        .map(|choice| choice.id.as_string())
        .collect();
    assert_eq!(open, ["off", "green", "blue"]);
    assert!(
        choices(&input(&images, false, false, "darwin"))
            .iter()
            .all(|choice| choice.disabled_reason == Some("Choose a camera first."))
    );
}

#[test]
fn the_picked_picture_comes_first() {
    let names = |picked: Option<&str>| -> Vec<String> {
        images_picked_first(&images(), picked)
            .into_iter()
            .map(|image| image.name)
            .collect()
    };
    assert_eq!(names(Some("imported-1")), ["My office", "Dusk", "Loft"]);
    assert_eq!(names(None), ["Dusk", "Loft", "My office"]);
    assert_eq!(names(Some("gone")), ["Dusk", "Loft", "My office"]);
}

#[test]
fn the_lock_line_names_the_computer_it_runs_on() {
    assert_eq!(lock_line(Some("darwin")), LOCK_LINE);
    assert_eq!(lock_line(None), LOCK_LINE);
    assert_eq!(hint(Some("darwin")), HINT);
    assert_eq!(
        lock_line(Some("win32")),
        "Done on this PC, before anything is recorded or sent."
    );
    assert_eq!(
        hint(Some("win32")),
        "Works best with light on your face. Done on this PC, before anything is recorded or sent."
    );
    assert_eq!(
        lock_line(Some("linux")),
        "Done on this computer, before anything is recorded or sent."
    );
}

#[test]
fn the_words_say_where_it_runs_and_what_a_blur_can_still_show() {
    assert_eq!(
        DESCRIPTION,
        "Blurs or replaces what's behind you in the recording, the livestream, Clips, Videorc Camera and the room. This camera keeps it in every scene."
    );
    assert_eq!(
        HINT,
        "Works best with light on your face. Done on this Mac, before anything is recorded or sent."
    );
    assert_eq!(
        LOCK_LINE,
        "Done on this Mac, before anything is recorded or sent."
    );
    assert_eq!(
        BLUR_CAVEAT,
        "A blur can still show large shapes and colors behind you. For full privacy, pick a picture."
    );
}

#[test]
fn command_k_offers_blur_or_turn_off_by_state() {
    assert_eq!(command(&off()), ("Blur background", ChoiceId::StrongBlur));
    assert_eq!(
        command(&with(json!({"mode": "green"}))),
        ("Blur background", ChoiceId::StrongBlur)
    );
    for mode in ["blur", "image", "video", "cutout"] {
        assert_eq!(
            command(&with(json!({"mode": mode}))),
            ("Turn off background effect", ChoiceId::Off)
        );
    }
    for word in [
        "blur",
        "virtual background",
        "background blur",
        "replace background",
    ] {
        assert!(KEYWORDS.contains(&word));
    }
}

fn status(
    mode: CameraBackgroundMode,
    state: CameraBackgroundStageState,
    cover_for_ms: Option<u64>,
) -> CameraBackgroundStatus {
    serde_json::from_value(json!({
        "mode": mode, "state": state, "processedFrames": 10, "coverFrames": 0,
        "coverForMs": cover_for_ms
    }))
    .unwrap()
}

#[test]
fn the_stage_line_says_nothing_while_it_runs() {
    use CameraBackgroundMode::*;
    use CameraBackgroundStageState::*;
    assert_eq!(stage_line(None), None);
    assert_eq!(stage_line(Some(&status(Blur, Running, None))), None);
    assert_eq!(stage_line(Some(&status(Blur, Cover, Some(1999)))), None);
    assert_eq!(stage_line(Some(&status(Blur, Cover, None))), None);
    assert_eq!(stage_line(Some(&status(Green, Cover, Some(9000)))), None);
}

#[test]
fn the_stage_line_says_what_viewers_see_while_the_cover_stands_in() {
    use CameraBackgroundMode::*;
    use CameraBackgroundStageState::*;
    assert_eq!(
        stage_line(Some(&status(Blur, Cover, Some(2000)))).as_deref(),
        Some("Background is catching up. Viewers see your whole camera blurred until it's back.")
    );
    assert_eq!(
        stage_line(Some(&status(Image, Cover, Some(5000)))).as_deref(),
        Some("Background is catching up. Viewers see only your picture until it's back.")
    );
    assert_eq!(
        stage_line(Some(&status(Blur, Unavailable, None))).as_deref(),
        Some(
            "Background effects can't run on this Mac right now. Viewers see your whole camera blurred until you turn the effect off."
        )
    );
}

#[test]
fn the_selected_cameras_background_or_off_with_strong_blur_ready() {
    let backgrounds = json!({"camera-a": {"mode": "blue"}});
    assert_eq!(
        background_for(Some(&backgrounds), Some("camera-a"), None, &[])["mode"],
        "blue"
    );
    assert_eq!(
        background_for(Some(&backgrounds), Some("camera-b"), None, &[]),
        off()
    );
    assert_eq!(background_for(None, None, None, &[]), off());
    assert_eq!(
        key_of(&off()),
        json!({"similarityPct": 40, "smoothnessPct": 8, "spillPct": 10})
    );
}

#[test]
fn a_typed_edge_is_a_whole_percent_from_0_to_25() {
    assert_eq!(parse_key_edge_pct("2"), Some(2.0));
    assert_eq!(parse_key_edge_pct(" 3 % "), Some(3.0));
    assert_eq!(parse_key_edge_pct("1,6"), Some(2.0));
    assert_eq!(parse_key_edge_pct("90"), Some(25.0));
    assert_eq!(parse_key_edge_pct("-4"), Some(0.0));
    assert_eq!(parse_key_edge_pct(""), None);
    assert_eq!(parse_key_edge_pct("left"), None);
}

#[test]
fn one_side_is_patched_and_a_no_op_ignored() {
    let none = json!({"leftPct": 0, "topPct": 0, "rightPct": 0, "bottomPct": 0});
    assert_eq!(
        key_edges_patch(&none, "leftPct", "2"),
        Some(json!({"leftPct": 2, "topPct": 0, "rightPct": 0, "bottomPct": 0}))
    );
    let left = json!({"leftPct": 2, "topPct": 0, "rightPct": 0, "bottomPct": 0});
    assert_eq!(key_edges_patch(&left, "leftPct", "2"), None);
    assert_eq!(key_edges_patch(&none, "bottomPct", "x"), None);
    assert_eq!(key_edges_of(None), none);
    assert!(!key_edges_set(&none));
    assert!(key_edges_set(&json!({"topPct": 1})));
}

#[test]
fn the_key_colour_in_either_case_and_its_words() {
    assert!(green_screen_is_blue(
        &json!({"cameraChromaKeyColor": "#0000FF"})
    ));
    assert!(green_screen_is_blue(
        &json!({"cameraChromaKeyColor": "#0000ff"})
    ));
    assert!(!green_screen_is_blue(
        &json!({"cameraChromaKeyColor": "#00ff00"})
    ));
    let blue_on = json!({"cameraChromaKeyColor": "#0000FF", "cameraChromaKeyEnabled": true});
    let blue_off = json!({"cameraChromaKeyColor": "#0000FF", "cameraChromaKeyEnabled": false});
    assert_eq!(green_screen_label(&blue_on), "Blue screen");
    assert_eq!(green_screen_label(&blue_off), "Green screen");
    assert_eq!(green_screen_command_label(&blue_on), "Turn off blue screen");
    assert_eq!(
        green_screen_command_label(&blue_off),
        "Turn on green screen"
    );
}

#[test]
fn a_draft_shows_for_its_camera_and_a_stale_drop_commits_nothing() {
    let backgrounds = json!({"camera-a": {"mode": "blur", "blurPct": 70}});
    let mut draft = BackgroundDraft::default();
    let dragged = with(json!({"mode": "blur", "blurPct": 40}));
    draft.hold(Some("camera-a"), dragged.clone());
    assert_eq!(
        draft.shown(Some(&backgrounds), Some("camera-a"), None, &[]),
        dragged
    );
    assert_eq!(
        draft.shown(Some(&backgrounds), Some("camera-b"), None, &[]),
        off()
    );
    assert_eq!(draft.commit(Some("camera-b"), dragged.clone()), None);
    draft.hold(Some("camera-a"), dragged.clone());
    assert_eq!(
        draft.commit(Some("camera-a"), dragged.clone()),
        Some(dragged)
    );
    assert_eq!(draft, BackgroundDraft::default());
}

#[test]
fn the_background_section_shows_the_pick_its_tuning_and_its_hint() {
    let images = images();
    let blur = with(json!({"mode": "blur", "blurPct": 55}));
    let view = background_section_view(&blur, &images, true, None, Some("darwin"));
    assert_eq!(view.label, "Background");
    assert_eq!(view.selected, Some(ChoiceId::StrongBlur));
    assert_eq!(view.blur_pct, Some(55.0));
    assert_eq!(view.screen, None);
    assert_eq!(
        view.hint.as_deref(),
        Some(format!("{HINT} {BLUR_CAVEAT}").as_str())
    );
    // Two pictures in the row.
    assert_eq!(
        view.tiles
            .iter()
            .filter(|tile| tile.group == Group::Images)
            .count(),
        2
    );
    // The picked picture comes first, even past the row's two.
    let office = with(json!({"mode": "image", "assetId": "imported-1"}));
    let picked = background_section_view(&office, &images, true, None, Some("darwin"));
    let first_image = picked
        .tiles
        .iter()
        .find(|tile| tile.group == Group::Images)
        .unwrap();
    assert_eq!(first_image.label, "My office");
    assert_eq!(picked.hint.as_deref(), Some(HINT));
    // A screen shows its tuning with the defaults, and the screen hint.
    let green = background_section_view(
        &with(json!({"mode": "green"})),
        &images,
        true,
        None,
        Some("darwin"),
    );
    let tuning = green.screen.unwrap();
    assert_eq!(
        (
            tuning.similarity_pct,
            tuning.smoothness_pct,
            tuning.spill_pct
        ),
        (40.0, 8.0, 10.0)
    );
    assert_eq!(tuning.hide_edges["leftPct"], 0);
    assert_eq!(green.hint.as_deref(), Some(SCREEN_HINT));
    // No camera: nothing can be picked, and no hint.
    let none = background_section_view(&off(), &images, false, None, Some("darwin"));
    assert_eq!(none.reason, Some(NO_CAMERA));
    assert!(!none.choose_image);
    assert_eq!(none.hint, None);
    // Off the Mac the effects wait for their stage.
    let windows = background_section_view(&off(), &images, true, None, Some("win32"));
    assert_eq!(
        windows.reason,
        Some("Background effects come to Windows in a later update.")
    );
    // A key's tuning changes in place.
    let keyed = background_with_key(
        &with(json!({"mode": "blue"})),
        &json!({"spillPct": 30}).as_object().cloned().unwrap(),
    );
    assert_eq!(
        keyed["key"],
        json!({"similarityPct": 40, "smoothnessPct": 8, "spillPct": 30})
    );
}

#[test]
fn shipped_camera_images_reach_the_full_picker_and_keep_the_selected_image_first() {
    let root = tempfile::tempdir().unwrap();
    assert!(bundled_images(root.path()).is_empty());
    for (_, file) in crate::scenes::background::BUNDLED_BACKGROUNDS {
        std::fs::write(root.path().join(file), b"fixture").unwrap();
    }
    let images = bundled_images(root.path());
    assert_eq!(images.len(), 10);
    assert_eq!(images[5].asset_id, "builtin-bg-06");
    assert_eq!(images[5].name, "Podcast");
    let all = choices(&input(&images, true, false, "darwin"));
    assert!(all.iter().any(
        |choice| choice.id == ChoiceId::Image("builtin-bg-06".into())
            && choice.disabled_reason.is_none()
    ));
    let chosen = background_for_choice(&off(), &ChoiceId::Image("builtin-bg-06".into()));
    assert_eq!(value_label(&chosen, &images), "Podcast");
    let shown = images_picked_first(&images, Some("builtin-bg-06"));
    assert_eq!(shown[0].asset_id, "builtin-bg-06");
    assert_eq!(shown[1].asset_id, "builtin-bg-01");
    std::fs::remove_file(root.path().join("podcast.webp")).unwrap();
    assert!(
        !bundled_images(root.path())
            .iter()
            .any(|image| image.asset_id == "builtin-bg-06")
    );
}

/// Plan 264 C1: the camera lists the Images library, imports included.
#[test]
fn library_images_list_the_ready_slots_with_imports_under_their_names() {
    use crate::assets::{
        create_default_registry, create_imported_asset, import_into_slot, remove_slot_asset,
        rename_asset,
    };
    let bundled = tempfile::tempdir().unwrap();
    let imported = tempfile::tempdir().unwrap();
    for (_, file) in crate::scenes::background::BUNDLED_BACKGROUNDS {
        std::fs::write(bundled.path().join(file), b"fixture").unwrap();
    }
    // A fresh profile: the same ten pictures, in the same order and names,
    // as the bundled list the pickers used before.
    let fresh = create_default_registry();
    let listed = library_images(&fresh, bundled.path(), imported.path());
    assert_eq!(listed, bundled_images(bundled.path()));

    // An import replaces slot 3; a rename keeps the built-in's file; an
    // emptied slot drops out.
    // The real `backgrounds.import` shape: the copy and its thumbnail.
    let office_id = "7d0f3c2a-1b2c-4d5e-8f90-123456789abc";
    std::fs::write(imported.path().join(format!("{office_id}.jpg")), b"jpg").unwrap();
    std::fs::write(
        imported.path().join(format!("{office_id}.thumb.jpg")),
        b"thumb",
    )
    .unwrap();
    let office = create_imported_asset(
        office_id,
        "My office",
        format!("videorc-asset://background/{office_id}.jpg"),
        Some(format!("videorc-asset://background/{office_id}.thumb.jpg")),
        "2026-12-15T00:00:00.000Z",
    );
    let registry = import_into_slot(&fresh, "bg-03", office);
    let registry = rename_asset(&registry, "builtin-bg-01", "Desk");
    let registry = remove_slot_asset(&registry, "bg-10");
    let listed = library_images(&registry, bundled.path(), imported.path());
    let ids: Vec<&str> = listed.iter().map(|image| image.asset_id.as_str()).collect();
    assert_eq!(listed.len(), 9);
    assert_eq!(ids[0], "builtin-bg-01");
    assert_eq!(listed[0].name, "Desk");
    assert_eq!(ids[2], office_id);
    assert_eq!(listed[2].name, "My office");
    // The tile shows the thumbnail; the check is on the copy itself.
    let office_file = imported.path().join(format!("{office_id}.jpg"));
    let office_thumb = imported.path().join(format!("{office_id}.thumb.jpg"));
    assert_eq!(
        listed[2].picture,
        Some(office_thumb.to_string_lossy().into_owned())
    );
    let asset = registry.assets.get(office_id).unwrap();
    assert_eq!(
        picture_file(asset, bundled.path(), imported.path()),
        Some(office_file.clone())
    );

    // Two slots naming one asset (a damaged profile) list it once.
    let mut doubled = registry.clone();
    doubled.slots[4].asset_id = Some(office_id.to_string());
    let listed_twice = library_images(&doubled, bundled.path(), imported.path());
    assert_eq!(
        listed_twice
            .iter()
            .filter(|image| image.asset_id == office_id)
            .count(),
        1
    );
    assert!(!ids.contains(&"builtin-bg-10"));
    let chosen = background_for_choice(&off(), &ChoiceId::Image(office_id.into()));
    assert_eq!(value_label(&chosen, &listed), "My office");

    // A picture whose copy is gone is no choice, even with its thumbnail
    // still there (the backend never registers a thumbnail).
    std::fs::remove_file(&office_file).unwrap();
    assert!(office_thumb.is_file());
    assert_eq!(picture_file(asset, bundled.path(), imported.path()), None);
    assert!(
        !library_images(&registry, bundled.path(), imported.path())
            .iter()
            .any(|image| image.asset_id == office_id)
    );

    // A symlink in its place is refused, as the registration refuses it.
    #[cfg(unix)]
    {
        let elsewhere = imported.path().join("elsewhere.jpg");
        std::fs::write(&elsewhere, b"jpg").unwrap();
        std::os::unix::fs::symlink(&elsewhere, &office_file).unwrap();
        assert_eq!(picture_file(asset, bundled.path(), imported.path()), None);
    }

    // An import whose file is not named after its id never resolves on the
    // backend (it registers by stem), so it is no choice either.
    std::fs::write(imported.path().join("renamed.jpg"), b"jpg").unwrap();
    let stray = create_imported_asset(
        "some-other-id",
        "Stray",
        "videorc-asset://background/renamed.jpg",
        None,
        "2026-12-15T00:00:00.000Z",
    );
    assert_eq!(picture_file(&stray, bundled.path(), imported.path()), None);

    // A type the app never registers is no choice.
    std::fs::write(imported.path().join("moving.gif"), b"gif").unwrap();
    let gif = create_imported_asset(
        "moving",
        "Moving",
        "videorc-asset://background/moving.gif",
        None,
        "2026-12-15T00:00:00.000Z",
    );
    assert_eq!(picture_file(&gif, bundled.path(), imported.path()), None);
}

#[test]
fn use_as_camera_background_waits_for_a_camera_the_platform_and_the_room() {
    let office = "7d0f3c2a";
    let reason = |background: &Value, camera, room, platform| {
        use_as_camera_background_reason(
            background,
            office,
            camera,
            effects_lock(room, None),
            Some(platform),
        )
    };
    assert_eq!(reason(&off(), false, false, "darwin"), Some(NO_CAMERA));
    assert_eq!(
        reason(&off(), true, false, "win32"),
        platform_reason(Some("win32"))
    );
    assert_eq!(
        reason(&off(), true, false, "linux"),
        platform_reason(Some("linux"))
    );
    assert_eq!(
        reason(&off(), true, true, "darwin"),
        Some(ROOM_BACKGROUND_UNAVAILABLE)
    );
    assert_eq!(reason(&off(), true, false, "darwin"), None);
    let picked = background_for_choice(&off(), &ChoiceId::Image(office.into()));
    assert_eq!(
        reason(&picked, true, false, "darwin"),
        Some(ALREADY_CAMERA_BACKGROUND)
    );
    let other = background_for_choice(&off(), &ChoiceId::Image("builtin-bg-06".into()));
    assert_eq!(reason(&other, true, false, "darwin"), None);
    // A blur on the camera: the picture replaces it.
    let blur = background_for_choice(&off(), &ChoiceId::StrongBlur);
    assert_eq!(reason(&blur, true, false, "darwin"), None);
}

/// Plan 264 C2: a picture leaving the library turns off every camera that
/// shows it, and only those.
#[test]
fn a_picture_leaving_the_library_turns_off_the_cameras_that_show_it() {
    use crate::assets::{
        create_default_registry, create_imported_asset, import_into_slot, remove_slot_asset,
    };
    let office = create_imported_asset(
        "office-1",
        "My office",
        "videorc-asset://background/office-1.jpg",
        None,
        "2026-12-15T00:00:00.000Z",
    );
    let library = import_into_slot(&create_default_registry(), "bg-03", office);

    // Remove: the import leaves; Replace: the built-in it replaced leaves.
    let removed = remove_slot_asset(&library, "bg-03");
    assert_eq!(
        pictures_leaving_library(&library, &removed),
        ["office-1".to_string()].into_iter().collect()
    );
    assert_eq!(
        pictures_leaving_library(&create_default_registry(), &library),
        ["builtin-bg-03".to_string()].into_iter().collect()
    );
    // A rename or a style change keeps every picture.
    assert!(pictures_leaving_library(&library, &library).is_empty());

    let office_pick = background_for_choice(&off(), &ChoiceId::Image("office-1".into()));
    let backgrounds = json!({
        "cam-a": office_pick,
        "cam-b": office_pick,
        "cam-c": background_for_choice(&off(), &ChoiceId::Image("builtin-bg-06".into())),
        "cam-d": background_for_choice(&off(), &ChoiceId::StrongBlur),
    });
    assert_eq!(
        camera_pictures_in_use(Some(&backgrounds)),
        ["builtin-bg-06".to_string(), "office-1".to_string()]
            .into_iter()
            .collect()
    );
    let gone = pictures_leaving_library(&library, &removed);
    let next = backgrounds_without_pictures(Some(&backgrounds), &gone).unwrap();
    assert_eq!(next["cam-a"]["mode"], "off");
    assert_eq!(next["cam-b"]["mode"], "off");
    assert_eq!(next["cam-c"], backgrounds["cam-c"]);
    assert_eq!(next["cam-d"], backgrounds["cam-d"]);
    assert_eq!(choice_id(&next["cam-a"]), Some(ChoiceId::Off));
    assert!(!camera_pictures_in_use(Some(&next)).contains("office-1"));

    // No camera shows a leaving picture: nothing to write.
    let other: std::collections::BTreeSet<String> = ["builtin-bg-01".to_string()].into();
    assert_eq!(
        backgrounds_without_pictures(Some(&backgrounds), &other),
        None
    );
    assert_eq!(backgrounds_without_pictures(None, &gone), None);
    // A camera that is Off with an old asset id kept is not "in use".
    assert_eq!(camera_pictures_in_use(Some(&next)).len(), 1);
}

/// Plan 264 C2: Images warns about a camera only when the slot is the last
/// one holding the picture, as the Studio turns it off only then.
#[test]
fn a_picture_leaves_with_its_slot_only_when_no_other_slot_holds_it() {
    use crate::assets::{create_default_registry, remove_slot_asset};
    let mut registry = create_default_registry();
    assert_eq!(
        picture_leaving_with_slot(&registry, "bg-06"),
        Some("builtin-bg-06")
    );
    registry.slots[1].asset_id = Some("builtin-bg-06".to_string());
    assert_eq!(picture_leaving_with_slot(&registry, "bg-06"), None);
    assert_eq!(picture_leaving_with_slot(&registry, "bg-02"), None);
    let after = remove_slot_asset(&registry, "bg-06");
    assert!(pictures_leaving_library(&registry, &after).is_empty());
    assert_eq!(picture_leaving_with_slot(&after, "bg-06"), None);
    assert_eq!(picture_leaving_with_slot(&registry, "no-such-slot"), None);
}

/// W428: on Windows and Linux, a Mac-only background effect stays on (camera
/// stays covered) and camera settings explain why with one button to turn it
/// off. Green and blue screen still work there, so they get no cover notice.
#[test]
fn platform_cover_notice_explains_blur_and_other_effects_on_windows_and_linux() {
    let images = images();
    let blur = with(json!({"mode": "blur", "blurPct": 70}));
    let image = with(json!({"mode": "image", "assetId": "builtin-bg-01"}));
    let video = with(json!({"mode": "video"}));
    let cutout = with(json!({"mode": "cutout"}));
    let green = with(json!({"mode": "green"}));
    let blue = with(json!({"mode": "blue"}));

    let expected_blur = BackgroundCoverNotice {
        title: "Your camera is covered",
        description: "Background blur only works on a Mac. Videorc keeps your camera covered here so your room doesn't show. Turn blur off to show the camera as it is.",
        action_label: "Turn blur off",
    };
    let expected_other = BackgroundCoverNotice {
        title: "Your camera is covered",
        description: "Background effects only work on a Mac. Videorc keeps your camera covered here so your room doesn't show. Turn the background off to show the camera as it is.",
        action_label: "Turn background off",
    };

    for platform in ["win32", "linux"] {
        assert_eq!(
            platform_cover_notice(&blur, Some(platform)),
            Some(expected_blur),
            "{platform}"
        );
        for effect in [&image, &video, &cutout] {
            assert_eq!(
                platform_cover_notice(effect, Some(platform)),
                Some(expected_other),
                "{platform}: {effect}"
            );
        }
        for allowed in [&off(), &green, &blue] {
            assert_eq!(
                platform_cover_notice(allowed, Some(platform)),
                None,
                "{platform}: {allowed}"
            );
        }

        // Camera settings explain the cover, keep blur selected (never turned
        // off automatically), and hide the blur strength slider while covered.
        let view = background_section_view(&blur, &images, true, None, Some(platform));
        assert_eq!(view.cover_notice, Some(expected_blur), "{platform}");
        assert_eq!(view.selected, Some(ChoiceId::StrongBlur), "{platform}");
        assert_eq!(view.blur_pct, None, "{platform}");
        assert_eq!(view.hint, None, "{platform}");

        // Without a camera selected, no camera is covered.
        let no_cam = background_section_view(&blur, &images, false, None, Some(platform));
        assert_eq!(no_cam.cover_notice, None, "{platform}");
    }

    // On macOS (or unknown platform), no platform cover notice is shown.
    for platform in [Some("darwin"), None] {
        assert_eq!(platform_cover_notice(&blur, platform), None);
        assert_eq!(platform_cover_notice(&image, platform), None);
        let view = background_section_view(&blur, &images, true, None, platform);
        assert_eq!(view.cover_notice, None);
        assert_eq!(view.blur_pct, Some(70.0));
    }
}
