//! A camera's background (plan 258, `lib/camera-background.ts`): the
//! normalizers the capture config's loader and the settings read (plan 260
//! S1.6a). One background per camera, kept beside the camera looks in
//! `videorc.settings` (`cameraBackgrounds`), and put on the layout only at
//! the output boundary, so the store never holds it on the layout.
//!
//! S1.6b part 4: the output half (`cameraBackgroundLayout`, the key taken
//! from the camera once the D4 migration settled, `cameraOutputLayout`).

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use videorc_protocol::{Device, DeviceKind};

use super::js_value::{clamp_number, finite_number, is_object_like, round, string, truthy};
use crate::scenes::model::camera_base_name;

/// `CAMERA_BACKGROUND_MODES` (`shared/backend.ts`).
pub const MODES: [&str; 7] = ["off", "blur", "image", "video", "cutout", "green", "blue"];
/// `CAMERA_BACKGROUND_EDGES`.
pub const EDGES: [&str; 3] = ["soft", "balanced", "sharp"];
/// `CAMERA_BACKGROUND_STRONG_BLUR_PCT`: `DEFAULT_CAMERA_BACKGROUND`'s blur.
pub const STRONG_BLUR_PCT: f64 = 70.0;
/// `CAMERA_KEY_EDGE_MAX_PCT`: Hide edges' most per side (plan 227 B).
pub const KEY_EDGE_MAX_PCT: f64 = 25.0;
/// `ASSET_ID_MAX`.
const ASSET_ID_MAX: usize = 256;
/// `DEFAULT_KEY`: the scene key's defaults, for a key stored without one.
const DEFAULT_KEY: [(&str, f64); 3] = [
    ("similarityPct", 40.0),
    ("smoothnessPct", 8.0),
    ("spillPct", 10.0),
];
const SIDES: [&str; 4] = ["leftPct", "topPct", "rightPct", "bottomPct"];

/// `clampInt` (`lib/camera-background.ts`): a finite number, rounded and
/// clamped; anything else (a string included) is the fallback.
fn clamp_int(value: Option<&Value>, fallback: f64, min: f64, max: f64) -> f64 {
    match finite_number(value) {
        Some(number) => max.min(min.max(round(number))),
        None => fallback,
    }
}

fn whole(number: f64) -> Value {
    json!(number as i64)
}

/// `normalizeCameraKeyEdges` (`lib/capture.ts`): the layout's Hide edges,
/// each side a whole percent in 0–25 (`clampNumber`, so `"12"` reads as 12),
/// or `None` when every side is 0, so a layout without edges matches one
/// saved before them.
pub fn normalize_camera_key_edges(raw: Option<&Value>) -> Option<Value> {
    let value = if truthy(raw) && is_object_like(raw) {
        raw
    } else {
        None
    };
    edges_from(|side| clamp_number(value.and_then(|v| v.get(side)), 0.0, 0.0, KEY_EDGE_MAX_PCT))
}

/// `normalizeHideEdges`: a key's Hide edges (`clampInt`).
pub fn normalize_hide_edges(raw: Option<&Value>) -> Option<Value> {
    if !(truthy(raw) && is_object_like(raw)) {
        return None;
    }
    edges_from(|side| clamp_int(raw.and_then(|v| v.get(side)), 0.0, 0.0, KEY_EDGE_MAX_PCT))
}

fn edges_from(side: impl Fn(&str) -> f64) -> Option<Value> {
    let values: Vec<f64> = SIDES.iter().map(|name| side(name)).collect();
    if values.iter().all(|pct| *pct <= 0.0) {
        return None;
    }
    let mut edges = Map::new();
    for (name, pct) in SIDES.iter().zip(values) {
        edges.insert((*name).to_string(), whole(pct));
    }
    Some(Value::Object(edges))
}

/// `normalizeKey`: a green or blue screen's tuning.
pub fn normalize_key(raw: Option<&Value>) -> Option<Value> {
    if !(truthy(raw) && is_object_like(raw)) {
        return None;
    }
    let mut key = Map::new();
    for (name, fallback) in DEFAULT_KEY {
        key.insert(
            name.to_string(),
            whole(clamp_int(
                raw.and_then(|v| v.get(name)),
                fallback,
                0.0,
                100.0,
            )),
        );
    }
    if let Some(edges) = normalize_hide_edges(raw.and_then(|v| v.get("hideEdges"))) {
        key.insert("hideEdges".into(), edges);
    }
    Some(Value::Object(key))
}

/// `normalizeCameraBackground`: a stored or received background, bounded;
/// `None` when it isn't one (not an object, or an array). An unknown mode
/// reads as Off, never as an effect it might not be.
pub fn normalize_camera_background(raw: Option<&Value>) -> Option<Value> {
    let object = raw.and_then(Value::as_object)?;
    let field = |name: &str| object.get(name);
    let mode = string(field("mode"))
        .filter(|mode| MODES.contains(mode))
        .unwrap_or("off");
    let edges = string(field("edges"))
        .filter(|edges| EDGES.contains(edges))
        .unwrap_or("balanced");
    let mut out = Map::new();
    out.insert("mode".into(), json!(mode));
    out.insert(
        "blurPct".into(),
        whole(clamp_int(field("blurPct"), STRONG_BLUR_PCT, 0.0, 100.0)),
    );
    out.insert("edges".into(), json!(edges));
    if let Some(asset_id) = string(field("assetId"))
        .filter(|id| !id.is_empty() && id.encode_utf16().count() <= ASSET_ID_MAX)
    {
        out.insert("assetId".into(), json!(asset_id));
    }
    if let Some(key) = normalize_key(field("key")) {
        out.insert("key".into(), key);
    }
    Some(Value::Object(out))
}

/// `normalizeStoredCameraBackground`: a persisted `cameraBackgrounds` entry.
/// Keeps the plain background fields from [`normalize_camera_background`] plus
/// the stored metadata (`cameraName`, and `coversIds` on `off` entries) used
/// by [`read_camera_background`] and [`save_camera_background`]. Never send
/// the result to the backend: [`normalize_camera_background`] strips those
/// fields before any layout or RPC leaves the app.
pub fn normalize_stored_camera_background(raw: Option<&Value>) -> Option<Value> {
    let mut out = normalize_camera_background(raw)?.as_object()?.clone();
    let object = raw?.as_object()?;
    if let Some(name) = string(object.get("cameraName"))
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.encode_utf16().count() <= ASSET_ID_MAX)
    {
        out.insert("cameraName".into(), json!(name));
    }
    if out.get("mode").and_then(Value::as_str) == Some("off")
        && let Some(covers) = object.get("coversIds").and_then(Value::as_array)
    {
        let ids: BTreeSet<&str> = covers
            .iter()
            .filter_map(Value::as_str)
            .filter(|id| !id.is_empty())
            .collect();
        out.insert(
            "coversIds".into(),
            Value::Array(ids.into_iter().map(|id| json!(id)).collect()),
        );
    }
    Some(Value::Object(out))
}

/// `normalizeCameraBackgrounds`: every camera's stored background, bounded
/// (keeping `cameraName` and `coversIds` on stored entries); cameras with
/// nothing usable are dropped, and `None` when none is left.
pub fn normalize_camera_backgrounds(raw: Option<&Value>) -> Option<Value> {
    let object = raw.and_then(Value::as_object)?;
    let mut out = Map::new();
    for (camera_id, stored) in object {
        if camera_id.is_empty() {
            continue;
        }
        if let Some(background) = normalize_stored_camera_background(Some(stored)) {
            out.insert(camera_id.clone(), background);
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// Plan 279 M1: the result of reading a camera's background under the
/// fail-closed twin-camera rule.
///
/// Both `Effect` and `CoveredOff` carry a plain background normalized by
/// [`normalize_camera_background`] (no `cameraName` or `coversIds`), so it
/// parses into `videorc_protocol::CameraBackground` and can leave the app.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedCameraBackground {
    /// An active background (`mode != "off"`) saved under the camera's id,
    /// one of its other ids, or another camera of the same base name.
    Effect(Value),
    /// A saved `off` under one of this camera's ids whose `coversIds` covers
    /// every id the camera has now.
    CoveredOff(Value),
    /// Neither a covering `off` nor an active effect is saved (including an
    /// `off` that does not cover all of this camera's current ids).
    NothingSaved,
}

fn windows_dshow_lone_id(id: &str) -> Option<&str> {
    let prefix = "camera:windows-dshow:";
    let rest = id.strip_prefix(prefix)?;
    let tilde = rest.find('~')?;
    (tilde > 0 && tilde + 1 < rest.len()).then_some(&id[..prefix.len() + tilde])
}

pub(crate) fn decode_windows_dshow_camera_name(id: &str) -> Option<String> {
    let rest = id.strip_prefix("camera:windows-dshow:")?;
    let hex = rest.split('~').next()?;
    if hex.is_empty() || !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().as_chunks::<2>().0 {
        let text = std::str::from_utf8(pair).ok()?;
        let byte = u8::from_str_radix(text, 16).ok()?;
        bytes.push(byte);
    }
    let decoded = String::from_utf8(bytes).ok()?;
    let trimmed = decoded.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn matched_camera<'a>(camera_id: &str, devices: &'a [Device]) -> Option<&'a Device> {
    if let Some(exact) = devices
        .iter()
        .find(|device| device.kind == DeviceKind::Camera && device.id == camera_id)
    {
        return Some(exact);
    }
    let mut by_alt = devices.iter().filter(|device| {
        device.kind == DeviceKind::Camera && device.alternate_id.as_deref() == Some(camera_id)
    });
    let first = by_alt.next()?;
    by_alt.next().is_none().then_some(first)
}

fn is_privacy_effect_mode(mode: &str) -> bool {
    matches!(mode, "blur" | "image" | "video" | "cutout")
}

struct CameraIdentity {
    /// The id in use plus the matched listed device's `id` and `alternate_id`.
    own_ids: BTreeSet<String>,
    /// `own_ids` plus the Windows lone id (`camera:windows-dshow:<hex>`) of any
    /// twin id in `own_ids`.
    all_ids: BTreeSet<String>,
    /// Base camera name (from the listed device when present; otherwise from
    /// the saved selection `camera_name` or decoded Windows DirectShow id).
    base_name: Option<String>,
}

fn camera_identity(
    camera_id: &str,
    camera_name: Option<&str>,
    devices: &[Device],
) -> CameraIdentity {
    let mut own_ids = BTreeSet::new();
    own_ids.insert(camera_id.to_string());
    let device = matched_camera(camera_id, devices);
    if let Some(device) = device {
        own_ids.insert(device.id.clone());
        if let Some(alt) = device.alternate_id.as_deref().filter(|alt| !alt.is_empty()) {
            own_ids.insert(alt.to_string());
        }
    }
    let mut all_ids = own_ids.clone();
    let lone_ids: Vec<String> = all_ids
        .iter()
        .filter_map(|id| windows_dshow_lone_id(id).map(str::to_string))
        .collect();
    all_ids.extend(lone_ids);

    // Use the saved selection's `camera_name` only when the camera is not in
    // `devices` (for example unplugged mid-show), never overriding a listed
    // device's own name.
    let base_name = device
        .map(|device| camera_base_name(&device.name).to_string())
        .or_else(|| {
            camera_name
                .map(camera_base_name)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
        })
        .or_else(|| {
            decode_windows_dshow_camera_name(camera_id)
                .map(|decoded| camera_base_name(&decoded).to_string())
        })
        .filter(|name| !name.is_empty());

    CameraIdentity {
        own_ids,
        all_ids,
        base_name,
    }
}

fn stored_covered_ids(key: &str, stored: &Value) -> BTreeSet<String> {
    if let Some(covers) = stored.get("coversIds").and_then(Value::as_array) {
        covers
            .iter()
            .filter_map(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        BTreeSet::from([key.to_string()])
    }
}

/// Plan 279 M1: reads a camera's background under the fail-closed rule.
///
/// - A privacy effect (`blur`, `image`, `video`, `cutout`) goes out plain only
///   if one saved `off` under one of the camera's current ids covers every id
///   it has now, or if no privacy effect is saved under any of its ids or for
///   any camera of the same base name.
/// - Green and blue screen keys do not spread to other cameras: they match
///   only the camera's own ids (`camera_id` and the matched device's `id` /
///   `alternate_id`), never a Windows twin's lone prefix or another camera by
///   name.
/// - `camera_name` (from `sources.cameraName`) is used only when the camera is
///   not listed in `devices` (for example unplugged during a show), so a
///   mid-show layout change never drops a blur matched by name.
/// - An `off` that does not cover every id the camera has now returns
///   [`ResolvedCameraBackground::NothingSaved`] when no active effect is found,
///   never [`ResolvedCameraBackground::CoveredOff`].
pub fn read_camera_background(
    camera_id: Option<&str>,
    camera_name: Option<&str>,
    devices: &[Device],
    backgrounds: Option<&Value>,
) -> ResolvedCameraBackground {
    let Some(camera_id) = camera_id.filter(|id| !id.is_empty()) else {
        return ResolvedCameraBackground::NothingSaved;
    };
    let Some(map) = backgrounds.and_then(Value::as_object) else {
        return ResolvedCameraBackground::NothingSaved;
    };

    let identity = camera_identity(camera_id, camera_name, devices);
    let base_name = identity.base_name.or_else(|| {
        map.get(camera_id)
            .and_then(|entry| string(entry.get("cameraName")))
            .map(camera_base_name)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
    });

    // Check `camera_id` first, then the remaining ids in deterministic order.
    let ordered_all = std::iter::once(camera_id).chain(
        identity
            .all_ids
            .iter()
            .map(String::as_str)
            .filter(|id| *id != camera_id),
    );

    for id in ordered_all.clone() {
        let Some(stored) = normalize_stored_camera_background(map.get(id)) else {
            continue;
        };
        if string(stored.get("mode")) != Some("off") {
            continue;
        }
        let covered = stored_covered_ids(id, &stored);
        if identity.all_ids.iter().all(|need| covered.contains(need))
            && let Some(plain) = normalize_camera_background(Some(&stored))
        {
            return ResolvedCameraBackground::CoveredOff(plain);
        }
    }

    // Own ids (`camera_id` first, then matched device's `id`/`alternate_id`):
    // any active mode (privacy effect OR green/blue screen) counts.
    let ordered_own = std::iter::once(camera_id).chain(
        identity
            .own_ids
            .iter()
            .map(String::as_str)
            .filter(|id| *id != camera_id),
    );
    for id in ordered_own {
        if let Some(plain) = normalize_camera_background(map.get(id))
            && string(plain.get("mode")) != Some("off")
        {
            return ResolvedCameraBackground::Effect(plain);
        }
    }

    // Remaining ids (the Windows lone prefix before `~` when not in `own_ids`):
    // privacy effects only; green/blue screens never spread across twins.
    for id in ordered_all.filter(|id| !identity.own_ids.contains(*id)) {
        if let Some(plain) = normalize_camera_background(map.get(id))
            && string(plain.get("mode")).is_some_and(is_privacy_effect_mode)
        {
            return ResolvedCameraBackground::Effect(plain);
        }
    }

    // Same base name: privacy effects only; green/blue screens never spread.
    if let Some(target_base) = base_name.as_deref() {
        let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
        keys.sort_unstable();
        for key in keys {
            let Some(stored) = normalize_stored_camera_background(map.get(key)) else {
                continue;
            };
            if !string(stored.get("mode")).is_some_and(is_privacy_effect_mode) {
                continue;
            }
            let stored_base = string(stored.get("cameraName"))
                .map(camera_base_name)
                .filter(|name| !name.is_empty());
            if stored_base == Some(target_base)
                && let Some(plain) = normalize_camera_background(Some(&stored))
            {
                return ResolvedCameraBackground::Effect(plain);
            }
        }
    }

    ResolvedCameraBackground::NothingSaved
}

/// Plan 279 M1: saves a camera's background choice under the fail-closed rule.
///
/// - Choosing a privacy effect (`blur`, `image`, `video`, `cutout`) stores it
///   under every id the camera has now (including a Windows twin's lone prefix,
///   with `cameraName`) and removes those ids from `coversIds` on every saved
///   `off` entry.
/// - Choosing a screen key (`green`, `blue`) stores it under the camera's own
///   ids only (`camera_id` and its matched device's `id`/`alternate_id`, never
///   under the prefix before `~`) and removes only those own ids from every
///   saved `off` entry, so it never spreads to or invalidates another twin.
/// - Choosing `off` stores it under `camera_id` only (with `cameraName` and
///   `coversIds` covering all of the camera's current ids) and leaves every
///   other entry alone.
pub fn save_camera_background(
    backgrounds: Option<&Value>,
    devices: &[Device],
    camera_id: &str,
    camera_name: Option<&str>,
    choice: &Value,
) -> Option<Value> {
    if camera_id.is_empty() {
        return None;
    }
    let plain = normalize_camera_background(Some(choice))?;
    let mut map = normalize_camera_backgrounds(backgrounds)
        .and_then(|all| all.as_object().cloned())
        .unwrap_or_default();
    let identity = camera_identity(camera_id, camera_name, devices);
    let mut entry = plain.as_object()?.clone();
    if let Some(name) = identity.base_name {
        entry.insert("cameraName".into(), json!(name));
    }

    let mode = string(plain.get("mode")).unwrap_or("off");
    if mode == "off" {
        entry.insert(
            "coversIds".into(),
            Value::Array(identity.all_ids.into_iter().map(|id| json!(id)).collect()),
        );
        map.insert(camera_id.to_string(), Value::Object(entry));
    } else {
        let target_ids = if is_privacy_effect_mode(mode) {
            identity.all_ids
        } else {
            identity.own_ids
        };
        for (key, value) in map.iter_mut() {
            if target_ids.contains(key) || string(value.get("mode")) != Some("off") {
                continue;
            }
            let mut covered = stored_covered_ids(key, value);
            if target_ids.iter().any(|id| covered.contains(id)) {
                for id in &target_ids {
                    covered.remove(id);
                }
                if let Some(object) = value.as_object_mut() {
                    object.insert(
                        "coversIds".into(),
                        Value::Array(covered.into_iter().map(|id| json!(id)).collect()),
                    );
                }
            }
        }
        let stored = Value::Object(entry);
        for id in target_ids {
            map.insert(id, stored.clone());
        }
    }

    Some(Value::Object(map))
}

/// The saved backgrounds with a name beside each blur, picture or cutout that
/// has none (saved before 0.40.0). A Mac gives a USB camera a new id in another
/// port, and then only the name finds its effect. `None` when nothing is missing
/// or no name is known.
pub fn name_camera_backgrounds(
    backgrounds: Option<&Value>,
    devices: &[Device],
    saved_name: impl Fn(&str) -> Option<String>,
) -> Option<Value> {
    let mut all = normalize_camera_backgrounds(backgrounds)?;
    let mut named = false;
    for (id, stored) in all.as_object_mut()? {
        if stored.get("cameraName").is_some()
            || !string(stored.get("mode")).is_some_and(is_privacy_effect_mode)
        {
            continue;
        }
        if let Some(name) = camera_identity(id, saved_name(id).as_deref(), devices).base_name {
            stored["cameraName"] = json!(name);
            named = true;
        }
    }
    named.then_some(all)
}

/// `DEFAULT_CAMERA_BACKGROUND`: what a camera has before anything is
/// picked: Off, with Strong blur ready.
pub fn default_camera_background() -> Value {
    json!({"mode": "off", "blurPct": STRONG_BLUR_PCT as i64, "edges": "balanced"})
}

/// `KEY_HEX`: the two screen colours as the key's hex.
const KEY_HEX: [(&str, &str); 2] = [("green", "#00FF00"), ("blue", "#0000FF")];

/// `cameraKeyLayout`: the layout's key fields from the camera's choice
/// (D4): on, with the colour and tuning, for Green or Blue screen; off for
/// anything else, so a key never runs with a blur or a picture. Only the
/// switch changes for Off, so the fields a rollback reads keep their last
/// tuning.
fn camera_key_layout(
    mut base: Map<String, Value>,
    background: Option<&Value>,
) -> Map<String, Value> {
    let mode = background.and_then(|background| string(background.get("mode")));
    let Some(hex) = KEY_HEX
        .iter()
        .find(|(screen, _)| Some(*screen) == mode)
        .map(|(_, hex)| *hex)
    else {
        if truthy(base.get("cameraChromaKeyEnabled")) {
            base.insert("cameraChromaKeyEnabled".into(), json!(false));
        }
        return base;
    };
    let key = background.and_then(|background| background.get("key"));
    let tuning = |name: &str| -> Value {
        key.and_then(|key| key.get(name))
            .cloned()
            .unwrap_or_else(|| {
                let fallback = DEFAULT_KEY
                    .iter()
                    .find(|(field, _)| *field == name)
                    .map_or(0.0, |(_, value)| *value);
                whole(fallback)
            })
    };
    base.remove("cameraChromaKeyEdges");
    base.insert("cameraChromaKeyEnabled".into(), json!(true));
    base.insert("cameraChromaKeyColor".into(), json!(hex));
    base.insert(
        "cameraChromaKeySimilarityPct".into(),
        tuning("similarityPct"),
    );
    base.insert(
        "cameraChromaKeySmoothnessPct".into(),
        tuning("smoothnessPct"),
    );
    base.insert("cameraChromaKeySpillPct".into(), tuning("spillPct"));
    if let Some(edges) = key.and_then(|key| key.get("hideEdges")) {
        base.insert("cameraChromaKeyEdges".into(), edges.clone());
    }
    base
}

/// `cameraBackgroundLayout`: the layout an output gets, with the selected
/// camera's background on it, or none while that camera's is Off (so
/// layouts from before plan 258 go out as they were). A previous camera's
/// background never carries over. With `key_from_camera` (the D4 migration
/// settled) the key fields come from the camera's choice too.
pub fn camera_background_layout(
    layout: &Value,
    camera_id: Option<&str>,
    camera_name: Option<&str>,
    backgrounds: Option<&Value>,
    devices: &[Device],
    key_from_camera: bool,
) -> Value {
    let mut rest = layout.as_object().cloned().unwrap_or_default();
    rest.remove("cameraBackground");
    let background = match read_camera_background(camera_id, camera_name, devices, backgrounds) {
        ResolvedCameraBackground::Effect(background)
        | ResolvedCameraBackground::CoveredOff(background) => Some(background),
        ResolvedCameraBackground::NothingSaved => None,
    };
    let mut base = if key_from_camera {
        camera_key_layout(rest, background.as_ref())
    } else {
        rest
    };
    if let Some(background) = background.filter(|background| background["mode"] != "off") {
        base.insert("cameraBackground".into(), background);
    }
    Value::Object(base)
}

/// `cameraOutputLayout`: the output boundary. The selected camera's look and
/// background go on the layout, from the settings that keep them per camera,
/// and its close-up while it is the framing in use (`in_close_up`).
/// Every session start, live layout change and Preview update goes through
/// here.
pub fn camera_output_layout(
    layout: &Value,
    camera_id: Option<&str>,
    camera_name: Option<&str>,
    in_close_up: bool,
    studio: &super::settings::StudioSettings,
    devices: &[Device],
) -> Value {
    let mut looked = layout.as_object().cloned().unwrap_or_default();
    crate::cameras::close_up::put_on_layout(&mut looked, camera_id, in_close_up, studio, devices);
    looked.remove("cameraLook");
    if let Some(look) = studio.camera_look(camera_id) {
        looked.insert("cameraLook".into(), look);
    }
    camera_background_layout(
        &Value::Object(looked),
        camera_id,
        camera_name,
        studio.get("cameraBackgrounds"),
        devices,
        studio.camera_background_migrated(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_background_is_bounded_and_an_unknown_mode_is_off() {
        assert_eq!(normalize_camera_background(None), None);
        assert_eq!(normalize_camera_background(Some(&json!([]))), None);
        assert_eq!(normalize_camera_background(Some(&json!("blur"))), None);
        assert_eq!(
            normalize_camera_background(Some(&json!({}))),
            Some(json!({"mode": "off", "blurPct": 70, "edges": "balanced"}))
        );
        assert_eq!(
            normalize_camera_background(Some(&json!({
                "mode": "sparkle", "blurPct": 140.6, "edges": "jagged", "assetId": ""
            }))),
            Some(json!({"mode": "off", "blurPct": 100, "edges": "balanced"}))
        );
        assert_eq!(
            normalize_camera_background(Some(&json!({
                "mode": "green", "blurPct": "30", "edges": "sharp", "assetId": "bg-1",
                "key": {"similarityPct": 55.4, "spillPct": -3,
                        "hideEdges": {"leftPct": 30, "topPct": 0}}
            }))),
            Some(json!({
                "mode": "green", "blurPct": 70, "edges": "sharp", "assetId": "bg-1",
                "key": {"similarityPct": 55, "smoothnessPct": 8, "spillPct": 0,
                        "hideEdges": {"leftPct": 25, "topPct": 0, "rightPct": 0, "bottomPct": 0}}
            }))
        );
        let long = "a".repeat(257);
        assert!(
            normalize_camera_background(Some(&json!({"mode": "image", "assetId": long})))
                .is_some_and(|background| background.get("assetId").is_none())
        );
    }

    #[test]
    fn layout_key_edges_read_numbers_like_clamp_number_and_vanish_at_zero() {
        assert_eq!(normalize_camera_key_edges(None), None);
        assert_eq!(
            normalize_camera_key_edges(Some(&json!({"leftPct": 0}))),
            None
        );
        assert_eq!(
            normalize_camera_key_edges(Some(
                &json!({"leftPct": "12", "bottomPct": 99, "topPct": 2.4})
            )),
            Some(json!({"leftPct": 12, "topPct": 2, "rightPct": 0, "bottomPct": 25}))
        );
    }

    #[test]
    fn cameras_with_nothing_usable_are_dropped() {
        assert_eq!(
            normalize_camera_backgrounds(Some(&json!({"": {}, "cam": 3}))),
            None
        );
        assert_eq!(
            normalize_camera_backgrounds(Some(&json!({"cam": {"mode": "blur"}}))),
            Some(json!({"cam": {"mode": "blur", "blurPct": 70, "edges": "balanced"}}))
        );
    }

    fn fixture() -> Value {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../protocol-fixtures/camera-background.json");
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn layout() -> Value {
        crate::studio::capture_config::default_capture_config("2026-11-24T00:00:00.000Z")["layout"]
            .clone()
    }

    fn studio(settings: Value) -> crate::studio::settings::StudioSettings {
        crate::studio::settings::StudioSettings::load(Some(&Value::String(settings.to_string())))
    }

    #[test]
    fn the_output_follows_the_selected_camera_and_leaves_off_off_the_wire() {
        let minimal = fixture()["minimal"].clone();
        let mut off = minimal.clone();
        off["mode"] = json!("off");
        let backgrounds = json!({"camera-a": minimal, "camera-b": off});
        let with_a = camera_background_layout(
            &layout(),
            Some("camera-a"),
            None,
            Some(&backgrounds),
            &[],
            false,
        );
        assert_eq!(with_a["cameraBackground"], minimal);
        for camera in [Some("camera-b"), Some("camera-c"), None] {
            let out =
                camera_background_layout(&with_a, camera, None, Some(&backgrounds), &[], false);
            assert!(out.get("cameraBackground").is_none(), "{camera:?}");
        }
    }

    #[test]
    fn the_look_and_the_background_go_on_together_each_per_camera() {
        let full = fixture()["full"].clone();
        let look = json!({"brightness": 0.1, "contrast": 1, "saturation": 1});
        let out = camera_output_layout(
            &layout(),
            Some("camera-a"),
            None,
            false,
            &studio(json!({"cameraLooks": {"camera-a": look},
                           "cameraBackgrounds": {"camera-a": full}})),
            &[],
        );
        assert!(out.get("cameraLook").is_some());
        assert_eq!(out["cameraBackground"], full);
        // Before the D4 migration the scene's own key goes out as it was.
        assert_eq!(
            out["cameraChromaKeyEnabled"],
            layout()["cameraChromaKeyEnabled"]
        );
    }

    #[test]
    fn once_migrated_the_cameras_choice_is_what_keys() {
        let mut keyed = layout();
        keyed["cameraChromaKeyEnabled"] = json!(true);
        keyed["cameraChromaKeyColor"] = json!("#00FF00");
        keyed["cameraChromaKeySimilarityPct"] = json!(12);
        keyed["cameraChromaKeyEdges"] =
            json!({"leftPct": 9, "topPct": 0, "rightPct": 0, "bottomPct": 0});
        let edges = json!({"leftPct": 3, "topPct": 1, "rightPct": 0, "bottomPct": 0});
        let blue = json!({"mode": "blue", "blurPct": 70, "edges": "balanced",
            "key": {"similarityPct": 44, "smoothnessPct": 5, "spillPct": 21, "hideEdges": edges}});
        let migrated = |backgrounds: Value| {
            studio(json!({"cameraBackgrounds": backgrounds, "cameraBackgroundMigration": 1}))
        };
        let out = camera_output_layout(
            &keyed,
            Some("camera-a"),
            None,
            false,
            &migrated(json!({"camera-a": blue})),
            &[],
        );
        assert_eq!(out["cameraChromaKeyEnabled"], true);
        assert_eq!(out["cameraChromaKeyColor"], "#0000FF");
        assert_eq!(out["cameraChromaKeySimilarityPct"], 44);
        assert_eq!(out["cameraChromaKeySmoothnessPct"], 5);
        assert_eq!(out["cameraChromaKeySpillPct"], 21);
        assert_eq!(out["cameraChromaKeyEdges"], edges);
        assert_eq!(out["cameraBackground"], blue);
        // Without its own Hide edges the scene's are dropped, not kept.
        let green = json!({"mode": "green", "blurPct": 70, "edges": "balanced"});
        let plain = camera_output_layout(
            &keyed,
            Some("camera-a"),
            None,
            false,
            &migrated(json!({"camera-a": green})),
            &[],
        );
        assert_eq!(plain["cameraChromaKeyColor"], "#00FF00");
        assert_eq!(plain["cameraChromaKeySimilarityPct"], 40);
        assert!(plain.get("cameraChromaKeyEdges").is_none());
        // A blur, a picture, Off, another camera's pick or no camera: never a key.
        let mut off = blue.clone();
        off["mode"] = json!("off");
        for (camera, backgrounds) in [
            (Some("camera-a"), json!({"camera-a": {"mode": "blur"}})),
            (
                Some("camera-a"),
                json!({"camera-a": {"mode": "image", "assetId": "loft"}}),
            ),
            (Some("camera-a"), json!({"camera-a": off})),
            (Some("camera-b"), json!({"camera-a": blue})),
            (None, json!({"camera-a": blue})),
        ] {
            let out = camera_output_layout(
                &keyed,
                camera,
                None,
                false,
                &migrated(backgrounds.clone()),
                &[],
            );
            assert_eq!(out["cameraChromaKeyEnabled"], false, "{backgrounds}");
            // Off touches only the switch: a rollback still reads the tuning.
            assert_eq!(out["cameraChromaKeySimilarityPct"], 12);
        }
    }

    #[test]
    fn every_commit_takes_the_background_from_the_settings() {
        let strong = json!({"mode": "blur", "blurPct": 70, "edges": "balanced"});
        let stored = studio(json!({"cameraBackgrounds": {"camera-a": strong},
                                   "cameraBackgroundMigration": 1}));
        let mut from_scene = layout();
        from_scene["layoutPreset"] = json!("camera-only");
        assert!(from_scene.get("cameraBackground").is_none());
        assert_eq!(
            camera_output_layout(&from_scene, Some("camera-a"), None, false, &stored, &[])["cameraBackground"],
            strong
        );
        let mut stale = from_scene.clone();
        stale["cameraBackground"] = json!({"mode": "off", "blurPct": 70, "edges": "balanced"});
        assert_eq!(
            camera_output_layout(&stale, Some("camera-a"), None, false, &stored, &[])["cameraBackground"],
            strong
        );
    }

    #[test]
    fn stored_normalizer_keeps_metadata_while_plain_normalizer_strips_it() {
        let raw = json!({
            "mode": "off",
            "blurPct": 70,
            "edges": "balanced",
            "cameraName": "USB Camera",
            "coversIds": ["id-b", "id-a", "", "id-a"]
        });
        let plain = normalize_camera_background(Some(&raw)).unwrap();
        assert!(plain.get("cameraName").is_none());
        assert!(plain.get("coversIds").is_none());
        let parsed: videorc_protocol::CameraBackground =
            serde_json::from_value(plain).expect("plain background parses into protocol type");
        assert_eq!(parsed.mode, videorc_protocol::CameraBackgroundMode::Off);

        let stored = normalize_stored_camera_background(Some(&raw)).unwrap();
        assert_eq!(stored["cameraName"], "USB Camera");
        assert_eq!(stored["coversIds"], json!(["id-a", "id-b"]));

        // An empty coversIds array stays present on Off so it never falls back
        // to covering its own key like a pre-M1 entry without coversIds.
        let empty_covers = json!({
            "mode": "off",
            "blurPct": 70,
            "edges": "balanced",
            "coversIds": []
        });
        let stored_empty = normalize_stored_camera_background(Some(&empty_covers)).unwrap();
        assert_eq!(stored_empty["coversIds"], json!([]));

        let all = normalize_camera_backgrounds(Some(&json!({"cam-1": raw}))).unwrap();
        assert_eq!(all["cam-1"]["cameraName"], "USB Camera");
        assert_eq!(all["cam-1"]["coversIds"], json!(["id-a", "id-b"]));
    }

    #[test]
    fn read_distinguishes_effect_covered_off_and_nothing_saved_and_strips_metadata() {
        let leg = "camera:windows-dshow:5553422043616d657261";
        let t1 = "camera:windows-dshow:5553422043616d657261~1111111111111111";
        let t2 = "camera:windows-dshow:5553422043616d657261~2222222222222222";
        let dev = |id: &str, name: &str, alt: Option<&str>| Device {
            id: id.to_string(),
            name: name.to_string(),
            kind: DeviceKind::Camera,
            status: videorc_protocol::DeviceStatus::Available,
            alternate_id: alt.map(str::to_string),
            app: None,
            window_title: None,
            display_uuid: None,
            builtin: None,
            only_known_display: None,
            detail: None,
            width: None,
            height: None,
        };
        let twin_devices = vec![
            dev(t1, "USB Camera (1)", Some(leg)),
            dev(t2, "USB Camera (2)", None),
        ];

        // Pre-M1 Off under `leg` (no coversIds) covers only `{leg}`, not `{t1, leg}`.
        // With no blur saved for this name, Read must answer NothingSaved, not CoveredOff.
        let legacy_off = json!({ leg: {"mode": "off", "blurPct": 70, "edges": "balanced"} });
        assert_eq!(
            read_camera_background(Some(t1), None, &twin_devices, Some(&legacy_off)),
            ResolvedCameraBackground::NothingSaved
        );

        // Save Blur on t1: writes to {t1, leg} with cameraName; both t1 and t2 read Effect
        // stripped of metadata (valid protocol::CameraBackground).
        let blur = json!({"mode": "blur", "blurPct": 75, "edges": "balanced"});
        let saved_blur =
            save_camera_background(Some(&legacy_off), &twin_devices, t1, None, &blur).unwrap();
        for cam in [t1, leg, t2] {
            let ResolvedCameraBackground::Effect(bg) =
                read_camera_background(Some(cam), None, &twin_devices, Some(&saved_blur))
            else {
                panic!("expected Effect for {cam}");
            };
            assert_eq!(bg, blur);
            let parsed: videorc_protocol::CameraBackground =
                serde_json::from_value(bg).expect("Effect must parse without unknown fields");
            assert_eq!(parsed.mode, videorc_protocol::CameraBackgroundMode::Blur);
        }

        // Save Off on t2: covers {t2, leg}; t2 is CoveredOff while t1 still gets blur.
        let off = json!({"mode": "off", "blurPct": 75, "edges": "balanced"});
        let saved_t2_off =
            save_camera_background(Some(&saved_blur), &twin_devices, t2, None, &off).unwrap();
        let ResolvedCameraBackground::CoveredOff(t2_off) =
            read_camera_background(Some(t2), None, &twin_devices, Some(&saved_t2_off))
        else {
            panic!("expected CoveredOff for t2");
        };
        assert_eq!(t2_off, off);
        let parsed_off: videorc_protocol::CameraBackground =
            serde_json::from_value(t2_off).expect("CoveredOff must parse without unknown fields");
        assert_eq!(parsed_off.mode, videorc_protocol::CameraBackgroundMode::Off);
        assert!(matches!(
            read_camera_background(Some(t1), None, &twin_devices, Some(&saved_t2_off)),
            ResolvedCameraBackground::Effect(_)
        ));
    }

    #[test]
    fn unplugged_camera_keeps_name_matched_blur_during_layout_change() {
        let dev = |id: &str, name: &str| Device {
            id: id.to_string(),
            name: name.to_string(),
            kind: DeviceKind::Camera,
            status: videorc_protocol::DeviceStatus::Available,
            alternate_id: None,
            app: None,
            window_title: None,
            display_uuid: None,
            builtin: None,
            only_known_display: None,
            detail: None,
            width: None,
            height: None,
        };
        let port_a = "camera:avfoundation-native:0x1100000012345678";
        let port_b = "camera:avfoundation-native:0x1200000012345678";
        let blur = json!({"mode": "blur", "blurPct": 70, "edges": "balanced"});

        // 1. USB camera gets blur in port A.
        let saved = save_camera_background(None, &[dev(port_a, "USB Camera")], port_a, None, &blur)
            .unwrap();
        let stored = studio(json!({
            "cameraBackgrounds": saved,
            "cameraBackgroundMigration": 1
        }));
        // 2. Moved to port B (new id): blur comes from the name match.
        let listed_b = [dev(port_b, "USB Camera")];
        assert_eq!(
            camera_output_layout(
                &layout(),
                Some(port_b),
                Some("USB Camera"),
                false,
                &stored,
                &listed_b
            )["cameraBackground"],
            blur
        );
        // 3. Unplugged during a show: not in devices, layout changes ->
        //    saved sources.cameraName keeps the blur on the output layout.
        assert_eq!(
            camera_output_layout(
                &layout(),
                Some(port_b),
                Some("USB Camera"),
                false,
                &stored,
                &[]
            )["cameraBackground"],
            blur
        );
        // 4. Listed device's own name always overrides a stale selection name.
        let other = [dev(port_b, "Logitech BRIO")];
        assert!(
            camera_output_layout(
                &layout(),
                Some(port_b),
                Some("USB Camera"),
                false,
                &stored,
                &other
            )
            .get("cameraBackground")
            .is_none()
        );
    }

    #[test]
    fn green_and_blue_screens_never_spread_across_identical_cameras() {
        let dev = |id: &str, name: &str| Device {
            id: id.to_string(),
            name: name.to_string(),
            kind: DeviceKind::Camera,
            status: videorc_protocol::DeviceStatus::Available,
            alternate_id: None,
            app: None,
            window_title: None,
            display_uuid: None,
            builtin: None,
            only_known_display: None,
            detail: None,
            width: None,
            height: None,
        };
        for (one, two) in [
            (
                "camera:windows-dshow:43616d~1111111111111111",
                "camera:windows-dshow:43616d~2222222222222222",
            ),
            (
                "camera:avfoundation-native:01",
                "camera:avfoundation-native:02",
            ),
        ] {
            let devices = [dev(one, "Cam (1)"), dev(two, "Cam (2)")];
            for screen in ["green", "blue"] {
                // Twin 1 has nothing saved; Twin 2 sets green/blue -> Twin 1 stays NothingSaved.
                let saved =
                    save_camera_background(None, &devices, two, None, &json!({"mode": screen}))
                        .unwrap();
                assert!(
                    saved.get("camera:windows-dshow:43616d").is_none(),
                    "screen key must not be stored under the Windows lone prefix before ~"
                );
                assert_eq!(
                    read_camera_background(Some(one), None, &devices, Some(&saved)),
                    ResolvedCameraBackground::NothingSaved
                );
                assert!(matches!(
                    read_camera_background(Some(two), None, &devices, Some(&saved)),
                    ResolvedCameraBackground::Effect(ref bg) if bg["mode"] == screen
                ));

                // Twin 1 explicitly set to Off; Twin 2 sets green/blue -> Twin 1 stays CoveredOff.
                let off_first =
                    save_camera_background(None, &devices, one, None, &json!({"mode": "off"}))
                        .unwrap();
                let after_two = save_camera_background(
                    Some(&off_first),
                    &devices,
                    two,
                    None,
                    &json!({"mode": screen}),
                )
                .unwrap();
                assert!(matches!(
                    read_camera_background(Some(one), None, &devices, Some(&after_two)),
                    ResolvedCameraBackground::CoveredOff(_)
                ));
                assert!(matches!(
                    read_camera_background(Some(two), None, &devices, Some(&after_two)),
                    ResolvedCameraBackground::Effect(ref bg) if bg["mode"] == screen
                ));

                // Picking green/blue on Twin 1 itself clears Twin 1's own Off so it takes effect.
                let on_one = save_camera_background(
                    Some(&off_first),
                    &devices,
                    one,
                    None,
                    &json!({"mode": screen}),
                )
                .unwrap();
                assert!(matches!(
                    read_camera_background(Some(one), None, &devices, Some(&on_one)),
                    ResolvedCameraBackground::Effect(ref bg) if bg["mode"] == screen
                ));
            }
        }
    }

    #[test]
    fn a_blur_saved_without_a_name_gets_one() {
        let desk: Device = serde_json::from_value(json!({
            "id": "camera:1", "name": "USB Camera", "kind": "camera", "status": "available"
        }))
        .unwrap();
        let blur = json!({"mode": "blur", "blurPct": 40, "edges": "balanced"});
        let mut other = blur.clone();
        other["cameraName"] = json!("Brio");
        let saved = json!({
            "camera:1": blur, "camera:2": blur, "camera:3": blur, "camera:4": other,
            "camera:5": {"mode": "off", "blurPct": 40, "edges": "balanced"},
        });
        let known = |id: &str| (id == "camera:2").then(|| "Desk Camera".to_string());
        let named =
            name_camera_backgrounds(Some(&saved), std::slice::from_ref(&desk), known).unwrap();
        let names = ["1", "2", "3", "4", "5"]
            .map(|id| named[format!("camera:{id}")]["cameraName"].as_str());
        // From the list, from what the app saved, unknown, its own, and an Off,
        // which is never found by name.
        assert_eq!(
            names,
            [
                Some("USB Camera"),
                Some("Desk Camera"),
                None,
                Some("Brio"),
                None
            ]
        );
        assert_eq!(named["camera:3"], saved["camera:3"]);
        assert_eq!(
            name_camera_backgrounds(Some(&named), &[desk], known),
            None,
            "once"
        );
        assert_eq!(name_camera_backgrounds(None, &[], known), None);
    }

    #[test]
    fn a_blur_picked_while_the_camera_is_unplugged_keeps_its_name() {
        let dev = |id: &str| -> Device {
            serde_json::from_value(json!({
                "id": id, "name": "USB Camera", "kind": "camera", "status": "available"
            }))
            .unwrap()
        };
        let (port_a, port_b) = (
            "camera:avfoundation-native:0x11",
            "camera:avfoundation-native:0x12",
        );
        let blur = json!({"mode": "blur", "blurPct": 40, "edges": "balanced"});
        let listed =
            save_camera_background(None, &[dev(port_a)], port_a, Some("USB Camera"), &blur);
        for before in [None, listed.as_ref()] {
            let saved =
                save_camera_background(before, &[], port_a, Some("USB Camera"), &blur).unwrap();
            // Plugged back into another port: a new id, so only the name finds it.
            assert_eq!(
                read_camera_background(
                    Some(port_b),
                    Some("USB Camera"),
                    &[dev(port_b)],
                    Some(&saved)
                ),
                ResolvedCameraBackground::Effect(blur.clone())
            );
        }
    }
}
