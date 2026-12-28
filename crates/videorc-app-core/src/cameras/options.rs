//! How a scene shows its other cameras (plan 279 M5 and M6): the layout's
//! `cameraOptions`, one entry per camera. A scene with one camera has none.
//!
//! The box fields (shape, corner radius, aspect, Fit) fall back to the
//! layout's; mirror, zoom and pan never do. The look and the green screen
//! belong to the camera, not to the scene, so they are put on when a layout
//! goes out ([`with_camera_looks`]).

use std::borrow::Cow;

use serde_json::{Map, Value, json};
use videorc_protocol::cameras::{is_other_camera_source_id, other_camera_source_id};
use videorc_protocol::{Device, LayoutSettings, SceneSource, SceneSourceKind};

use crate::editor::inspector::camera_settings_defaults;
use crate::studio::camera_background::camera_background_layout;
use crate::studio::capture_config::{TWO_CAMERA_LAYOUT_PRESETS, normalize_camera_look};
use crate::studio::js_value::{clamp_number, finite_number, get, number_value, string};
use crate::studio::settings::StudioSettings;

pub const CAMERA_OPTIONS_KEY: &str = "cameraOptions";

/// A layout's camera fields and what an option calls them.
const FIELDS: [(&str, &str); 8] = [
    ("cameraShape", "shape"),
    ("cameraCornerRadiusPct", "cornerRadiusPct"),
    ("cameraAspect", "aspect"),
    ("cameraFit", "fit"),
    ("cameraMirror", "mirror"),
    ("cameraZoom", "zoom"),
    ("cameraOffsetX", "offsetX"),
    ("cameraOffsetY", "offsetY"),
];

/// A layout's green screen fields and what an option's `key` calls them.
const KEY_FIELDS: [(&str, &str); 5] = [
    ("cameraChromaKeyColor", "color"),
    ("cameraChromaKeySimilarityPct", "similarityPct"),
    ("cameraChromaKeySmoothnessPct", "smoothnessPct"),
    ("cameraChromaKeySpillPct", "spillPct"),
    ("cameraChromaKeyEdges", "edges"),
];

/// One camera's options with everything in range, as the backend writes
/// them back.
fn normalize_option(raw: &Value) -> Value {
    let mut out = Map::new();
    let field = |name: &str| get(Some(raw), name);
    for (name, allowed) in [
        ("shape", ["rectangle", "rounded", "circle"].as_slice()),
        ("aspect", ["source", "square", "portrait"].as_slice()),
        ("fit", ["fit", "fill"].as_slice()),
    ] {
        if let Some(value) = string(field(name)).filter(|value| allowed.contains(value)) {
            out.insert(name.into(), json!(value));
        }
    }
    if let Some(radius) = finite_number(field("cornerRadiusPct")) {
        out.insert(
            "cornerRadiusPct".into(),
            number_value(radius.clamp(0.0, 50.0).round()),
        );
    }
    out.insert(
        "mirror".into(),
        json!(field("mirror") == Some(&Value::Bool(true))),
    );
    for (name, fallback, min, max) in [
        ("zoom", 100.0, 100.0, 200.0),
        ("offsetX", 0.0, -100.0, 100.0),
        ("offsetY", 0.0, -100.0, 100.0),
    ] {
        let value = clamp_number(field(name), fallback, min, max).round();
        out.insert(name.into(), number_value(value));
    }
    if let Some(look) = normalize_camera_look(field("look")) {
        out.insert("look".into(), look);
    }
    if let Some(key) = field("key").filter(|key| key.is_object()) {
        out.insert("key".into(), key.clone());
    }
    Value::Object(out)
}

/// A layout's stored options; `None` when no camera differs from the plain
/// one, so a scene with one camera keeps its wire.
pub fn normalize_camera_options(raw: Option<&Value>) -> Option<Value> {
    let plain = normalize_option(&json!({}));
    let out: Map<String, Value> = raw?
        .as_object()?
        .iter()
        .filter(|(id, value)| !id.is_empty() && value.is_object())
        .map(|(id, value)| (id.clone(), normalize_option(value)))
        .filter(|(_, value)| *value != plain)
        .collect();
    (!out.is_empty()).then_some(Value::Object(out))
}

/// The camera of a box that is one of the scene's others.
pub fn other_camera_of(source: &SceneSource) -> Option<&str> {
    (source.kind == SceneSourceKind::Camera && is_other_camera_source_id(&source.id))
        .then_some(source.device_id.as_deref())
        .flatten()
}

/// The id a layout keeps `source`'s place under: the box's, by the app's own
/// name for the camera ([`super::ids::name_scene`]).
pub fn box_id(source: &SceneSource) -> String {
    other_camera_of(source).map_or_else(|| source.id.clone(), other_camera_source_id)
}

/// `layout` as another camera's box reads it: the backend's own rule
/// ([`LayoutSettings::for_other_camera`]).
pub fn layout_for_camera(layout: &Value, camera_id: &str) -> Option<Value> {
    let typed: LayoutSettings = serde_json::from_value(layout.clone()).ok()?;
    serde_json::to_value(typed.for_other_camera(camera_id)).ok()
}

/// `layout` as `source`'s box reads it: itself, but for another camera.
pub fn layout_for_source<'a>(layout: &'a Value, source: &SceneSource) -> Cow<'a, Value> {
    match other_camera_of(source).and_then(|id| layout_for_camera(layout, id)) {
        Some(own) => Cow::Owned(own),
        None => Cow::Borrowed(layout),
    }
}

/// A camera's options after `edit`, as the layout patch that stores them.
fn edited(layout: &Value, camera_id: &str, edit: impl FnOnce(&mut Map<String, Value>)) -> Value {
    let mut all = get(Some(layout), CAMERA_OPTIONS_KEY)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut own = all
        .remove(camera_id)
        .and_then(|own| own.as_object().cloned())
        .unwrap_or_default();
    edit(&mut own);
    all.insert(camera_id.to_string(), Value::Object(own));
    // `{}` clears the last entry: a patch can't take a key away.
    normalize_camera_options(Some(&Value::Object(all))).unwrap_or_else(|| json!({}))
}

/// Whether viewers see `camera_id` the other way round: its own mirror while
/// it stands beside the main camera, else the layout's, which a cut to it
/// keeps.
pub fn is_mirrored(layout: &Value, others: &[String], camera_id: &str) -> bool {
    let mirror = if others.iter().any(|id| id == camera_id) {
        &layout[CAMERA_OPTIONS_KEY][camera_id]["mirror"]
    } else {
        &layout["cameraMirror"]
    };
    *mirror == Value::Bool(true)
}

/// A layout patch written for the main camera, for another one: its own
/// fields go to its options, and the rest (where the small camera sits) stays
/// the layout's.
pub fn patch_for_camera(
    layout: &Value,
    camera_id: &str,
    patch: Map<String, Value>,
) -> Map<String, Value> {
    let mut rest = Map::new();
    let mut own = Vec::new();
    for (key, value) in patch {
        match FIELDS.iter().find(|(field, _)| *field == key) {
            Some((_, name)) => own.push(((*name).to_string(), value)),
            None => {
                rest.insert(key, value);
            }
        }
    }
    if !own.is_empty() {
        let options = edited(layout, camera_id, |options| options.extend(own));
        rest.insert(CAMERA_OPTIONS_KEY.into(), options);
    }
    rest
}

/// Whether the layout is one of the two-camera ones, not Freeform.
pub fn is_two_camera_layout(layout: &Value) -> bool {
    string(get(Some(layout), "arrangementMode")) != Some("freeform")
        && string(get(Some(layout), "layoutPreset"))
            .is_some_and(|preset| TWO_CAMERA_LAYOUT_PRESETS.contains(&preset))
}

/// The main camera's layout patch while `others` show beside it: a box field
/// they only borrow becomes their own first, so the change stays the main
/// camera's.
pub fn patch_for_main(
    layout: &Value,
    others: &[String],
    mut patch: Map<String, Value>,
) -> Map<String, Value> {
    let borrowed: Vec<_> = FIELDS[..4]
        .iter()
        .filter(|(field, _)| patch.contains_key(*field))
        .collect();
    if borrowed.is_empty() || others.is_empty() {
        return patch;
    }
    let mut kept = layout.clone();
    for id in others {
        let options = edited(&kept, id, |own| {
            for (field, name) in &borrowed {
                if let Some(value) = layout.get(*field) {
                    own.entry(*name).or_insert_with(|| value.clone());
                }
            }
        });
        put_options(&mut kept, options);
    }
    if let Some(options) = kept.get(CAMERA_OPTIONS_KEY) {
        patch.insert(CAMERA_OPTIONS_KEY.into(), options.clone());
    }
    patch
}

/// Reset camera settings, for the main camera (`None`) or another one. Where
/// the small camera of Picture in picture sits is reset with that camera.
pub fn camera_reset_patch(layout: &Value, camera_id: Option<&str>) -> Map<String, Value> {
    let mut patch = camera_settings_defaults();
    let small = string(get(Some(layout), "layoutPreset"))
        .is_some_and(|preset| preset.ends_with("camera-pip"));
    let has_the_box = match camera_id {
        None => !is_two_camera_layout(layout),
        Some(_) => is_two_camera_layout(layout) && small,
    };
    if !has_the_box {
        patch.retain(|key, _| {
            FIELDS.iter().any(|(field, _)| field == key)
                || (camera_id.is_none() && key == "verticalCameraFraming")
        });
    }
    patch
}

/// `layout` with the look and the green screen of each of `others` on it, from
/// the settings that keep them per camera. A blur or a picture is not here: it
/// runs in the camera itself, from the ready list.
pub fn with_camera_looks(
    layout: &Value,
    others: &[String],
    studio: &StudioSettings,
    devices: &[Device],
) -> Value {
    let mut out = layout.clone();
    for id in others {
        let key = camera_background_layout(
            &json!({}),
            Some(id),
            // A green screen is never found by a camera's name.
            None,
            studio.get("cameraBackgrounds"),
            devices,
            studio.camera_background_migrated(),
        );
        let key =
            (get(Some(&key), "cameraChromaKeyEnabled") == Some(&Value::Bool(true))).then(|| {
                KEY_FIELDS
                    .iter()
                    .filter_map(|(field, name)| {
                        Some(((*name).to_string(), key.get(*field)?.clone()))
                    })
                    .collect::<Map<_, _>>()
            });
        let look = studio.camera_look(Some(id));
        let options = edited(&out, id, |own| {
            own.remove("look");
            own.remove("key");
            own.extend(look.map(|look| ("look".to_string(), look)));
            own.extend(key.map(|key| ("key".to_string(), Value::Object(key))));
        });
        put_options(&mut out, options);
    }
    out
}

fn put_options(layout: &mut Value, options: Value) {
    let Value::Object(map) = layout else {
        return;
    };
    if options.as_object().is_some_and(Map::is_empty) {
        map.remove(CAMERA_OPTIONS_KEY);
    } else {
        map.insert(CAMERA_OPTIONS_KEY.into(), options);
    }
}

/// The options of a scene's 9:16 layout with the program's mirrors: one
/// camera reads the same on both streams.
pub fn with_program_mirrors(leg: &mut Value, program: &Value) {
    let Some(options) = get(Some(program), CAMERA_OPTIONS_KEY).and_then(Value::as_object) else {
        return;
    };
    for (id, own) in options {
        let mirror = own.get("mirror").cloned().unwrap_or(json!(false));
        let next = edited(leg, id, |options| {
            options.insert("mirror".into(), mirror);
        });
        put_options(leg, next);
    }
}

/// `layout`'s boxes when it goes from two cameras to Freeform, where every
/// camera box has a shape: the small camera keeps its own, and the main
/// picture, which had none, stays a rectangle.
pub fn shapes_for_freeform(layout: &mut Value, others: &[String]) {
    let shape = string(get(Some(layout), "layoutPreset"))
        .filter(|preset| TWO_CAMERA_LAYOUT_PRESETS.contains(preset))
        .map(|preset| !preset.ends_with("camera-pip"));
    let Some(halves) = shape else {
        return;
    };
    for id in others {
        let Some(own) = layout_for_camera(layout, id) else {
            continue;
        };
        let options = edited(layout, id, |options| {
            for (field, name) in &FIELDS[..4] {
                if let Some(value) = own.get(*field) {
                    options.insert((*name).into(), value.clone());
                }
            }
            if halves {
                options.insert("shape".into(), json!("rectangle"));
            }
        });
        put_options(layout, options);
    }
    if let Value::Object(map) = layout {
        map.insert("cameraShape".into(), json!("rectangle"));
        map.insert("cameraAspect".into(), json!("source"));
    }
}

#[cfg(test)]
#[path = "options_tests.rs"]
mod tests;
