use super::*;
use crate::studio::capture_config::default_layout;

fn layout(edit: Value) -> Value {
    let mut layout = default_layout();
    layout
        .as_object_mut()
        .unwrap()
        .extend(edit.as_object().unwrap().clone());
    layout
}

fn patch(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

#[test]
fn options_are_bounded_and_a_plain_camera_has_none() {
    assert_eq!(normalize_camera_options(None), None);
    assert_eq!(normalize_camera_options(Some(&json!([]))), None);
    assert_eq!(
        normalize_camera_options(Some(
            &json!({"camera:b": {"zoom": 100, "mirror": false}, "": {"mirror": true}, "camera:c": 4})
        )),
        None
    );
    assert_eq!(
        normalize_camera_options(Some(&json!({
            "camera:b": {"shape": "star", "aspect": "square", "zoom": 900, "offsetX": -400,
                         "cornerRadiusPct": 80, "mirror": "yes"}
        }))),
        Some(json!({"camera:b": {
            "aspect": "square", "cornerRadiusPct": 50, "mirror": false,
            "zoom": 200, "offsetX": -100, "offsetY": 0
        }}))
    );
}

#[test]
fn a_patch_for_another_camera_never_touches_the_main_one() {
    let base = layout(json!({"layoutPreset": "camera-pip"}));
    let out = patch_for_camera(
        &base,
        "camera:b",
        patch(json!({"cameraMirror": true, "cameraShape": "circle", "cameraCorner": "top-left"})),
    );
    assert_eq!(
        out["cameraCorner"], "top-left",
        "where it sits is the layout's"
    );
    assert!(out.get("cameraMirror").is_none() && out.get("cameraShape").is_none());
    assert_eq!(out["cameraOptions"]["camera:b"]["mirror"], true);
    assert_eq!(out["cameraOptions"]["camera:b"]["shape"], "circle");

    // Back to plain: the entry goes, and the patch says so.
    let mut set = base.clone();
    set.as_object_mut().unwrap().extend(patch_for_camera(
        &base,
        "camera:b",
        patch(json!({"cameraMirror": true})),
    ));
    let cleared = patch_for_camera(&set, "camera:b", patch(json!({"cameraMirror": false})));
    assert_eq!(cleared["cameraOptions"], json!({}));
}

#[test]
fn another_cameras_box_reads_its_own_picture() {
    let base = layout(json!({
        "layoutPreset": "camera-pip", "cameraMirror": true, "cameraShape": "circle",
        "cameraOptions": {"camera:b": {"zoom": 140}}
    }));
    let source = |id: &str, device: &str| -> SceneSource {
        let whole = json!({"x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0});
        serde_json::from_value(json!({
            "id": id, "name": "Camera", "kind": "camera", "deviceId": device,
            "defaultTransform": whole, "transform": {"x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0,
                          "cropLeft": 0.0, "cropTop": 0.0, "cropRight": 0.0, "cropBottom": 0.0},
            "visible": true, "locked": false
        }))
        .unwrap()
    };
    let main = source("source:camera", "camera:a");
    assert_eq!(other_camera_of(&main), None);
    assert!(matches!(layout_for_source(&base, &main), Cow::Borrowed(_)));
    let own = layout_for_source(&base, &source("source:camera:camera:b", "camera:b")).into_owned();
    assert_eq!(own["cameraZoom"], 140);
    assert_eq!(own["cameraMirror"], false, "never the main camera's");
    assert_eq!(own["cameraShape"], "circle", "the layout's box");
    assert_eq!(own["layoutPreset"], "screen-camera", "the box's own rules");
}

#[test]
fn looks_and_green_screens_come_from_the_camera() {
    let studio = StudioSettings::load(Some(&json!({
        "cameraLooks": {"camera:b": {"contrast": 1.25}},
        "cameraBackgrounds": {
            "camera:b": {"mode": "green", "key": {"similarityPct": 55}},
            "camera:c": {"mode": "blur", "blurPct": 70}
        },
        "cameraBackgroundMigration": 1
    })));
    let others = ["camera:b".to_string(), "camera:c".to_string()];
    let base = layout(json!({"layoutPreset": "dual-split"}));
    let out = with_camera_looks(&base, &others, &studio, &[]);
    assert_eq!(out["cameraOptions"]["camera:b"]["look"]["contrast"], 1.25);
    assert_eq!(out["cameraOptions"]["camera:b"]["key"]["color"], "#00FF00");
    assert_eq!(out["cameraOptions"]["camera:b"]["key"]["similarityPct"], 55);
    assert!(
        out["cameraOptions"].get("camera:c").is_none(),
        "a blur runs in the camera"
    );
    // What went out never sticks: with the look reset it is plain again.
    let plain = with_camera_looks(&out, &others, &StudioSettings::default(), &[]);
    assert!(plain.get("cameraOptions").is_none());
    assert_eq!(with_camera_looks(&base, &[], &studio, &[]), base);
}

#[test]
fn both_streams_show_a_camera_the_same_way_round() {
    let program = layout(json!({"cameraOptions": {"camera:b": {"mirror": true, "zoom": 150}}}));
    let mut leg = layout(json!({"cameraOptions": {"camera:b": {"zoom": 120}}}));
    with_program_mirrors(&mut leg, &program);
    assert_eq!(leg["cameraOptions"]["camera:b"]["mirror"], true);
    assert_eq!(
        leg["cameraOptions"]["camera:b"]["zoom"], 120,
        "its own framing"
    );
}

#[test]
fn freeform_keeps_the_large_picture_square_cornered() {
    let others = ["camera:b".to_string()];
    let mut pip = layout(json!({"layoutPreset": "camera-pip", "cameraShape": "circle"}));
    shapes_for_freeform(&mut pip, &others);
    assert_eq!(pip["cameraShape"], "rectangle");
    assert_eq!(pip["cameraOptions"]["camera:b"]["shape"], "circle");

    let mut split = layout(json!({"layoutPreset": "dual-split", "cameraShape": "circle"}));
    shapes_for_freeform(&mut split, &others);
    assert_eq!(split["cameraShape"], "rectangle");
    assert_eq!(split["cameraOptions"]["camera:b"]["shape"], "rectangle");

    let mut one = layout(json!({"layoutPreset": "screen-camera", "cameraShape": "circle"}));
    let before = one.clone();
    shapes_for_freeform(&mut one, &others);
    assert_eq!(one, before, "a one-camera layout is left alone");
}

#[test]
fn a_change_to_the_main_camera_stays_its_own() {
    let others = ["camera:b".to_string(), "camera:c".to_string()];
    let base = layout(json!({
        "layoutPreset": "camera-pip", "cameraShape": "circle",
        "cameraOptions": {"camera:c": {"fit": "fill", "zoom": 120}}
    }));
    let fit = patch_for_main(&base, &others, patch(json!({"cameraFit": "fit"})));
    assert_eq!(fit["cameraFit"], "fit");
    assert_eq!(fit["cameraOptions"]["camera:b"]["fit"], "fill");
    assert_eq!(fit["cameraOptions"]["camera:c"]["fit"], "fill");
    assert_eq!(fit["cameraOptions"]["camera:c"]["zoom"], 120);
    assert!(fit["cameraOptions"]["camera:b"].get("shape").is_none());

    // What no other camera borrows goes as it is, and so does a lone camera's.
    let zoom = patch(json!({"cameraZoom": 150}));
    assert_eq!(patch_for_main(&base, &others, zoom.clone()), zoom);
    let shape = patch(json!({"cameraShape": "circle"}));
    assert_eq!(patch_for_main(&base, &[], shape.clone()), shape);
}

#[test]
fn a_reset_reaches_only_its_camera() {
    let keys = |preset: &str, camera: Option<&str>| {
        let patch = camera_reset_patch(&layout(json!({"layoutPreset": preset})), camera);
        (patch.contains_key("cameraCorner"), patch.len())
    };
    assert_eq!(
        keys("screen-camera", None),
        (true, camera_settings_defaults().len())
    );
    assert_eq!(
        keys("camera-pip", None),
        (false, 9),
        "the corner is the small one's"
    );
    assert!(keys("vertical-camera-pip", Some("camera:b")).0);
    assert_eq!(keys("dual-split", Some("camera:b")), (false, 8));
    let mut freeform = layout(json!({"layoutPreset": "camera-pip"}));
    freeform["arrangementMode"] = json!("freeform");
    assert!(!camera_reset_patch(&freeform, Some("camera:b")).contains_key("cameraCorner"));
    assert!(camera_reset_patch(&freeform, None).contains_key("cameraCorner"));
}

#[test]
fn a_picture_reads_the_way_round_viewers_see_it() {
    let layout = layout(json!({
        "cameraMirror": true, "cameraOptions": {"camera:c": {"mirror": true}}
    }));
    let others = ["camera:b".to_string()];
    assert!(is_mirrored(&layout, &others, "camera:a"));
    assert!(!is_mirrored(&layout, &others, "camera:b"));
    assert!(is_mirrored(&layout, &["camera:c".to_string()], "camera:c"));
}
