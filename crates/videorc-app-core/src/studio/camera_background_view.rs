//! Plan 258 S5 (`lib/camera-background-view.ts`): the words and the rules of
//! the camera's Background control, one module for every place it shows
//! (the Studio's Camera row, the Scene page's Background section, ⌘K and the
//! room). Backgrounds are the normalized JSON
//! ([`super::camera_background::normalize_camera_background`]).

use serde_json::{Value, json};
use videorc_protocol::{
    CameraBackgroundMode, CameraBackgroundStageState, CameraBackgroundStatus, Device,
};

use super::camera_background::{
    ResolvedCameraBackground, STRONG_BLUR_PCT, default_camera_background, read_camera_background,
};
use super::js_value::{finite_number, string};

/// `CAMERA_BACKGROUND_SLIGHT_BLUR_PCT`.
pub const SLIGHT_BLUR_PCT: f64 = 30.0;

pub const LABEL: &str = "Background";
pub const SETTINGS_LABEL: &str = "Background settings";
pub const CHOOSE_IMAGE_LABEL: &str = "Choose image…";
/// The popover's narrow Choose image… tile (`camera-background-tiles.tsx`).
pub const CHOOSE_COMPACT_LABEL: &str = "Choose…";
pub const BLUR_STRENGTH_LABEL: &str = "Blur strength";
pub const WHAT_VIEWERS_SEE_LABEL: &str = "What viewers see";
pub const LOCK_LINE: &str = "Done on this Mac, before anything is recorded or sent.";
/// The popover's Settings door (`camera-background-picker.tsx`).
pub const SETTINGS_BUTTON: &str = "Settings";
/// "Choose an image" dialog (`camera-background-image-dialog.tsx`).
pub const CHOOSE_IMAGE_TITLE: &str = "Choose an image";
pub const CHOOSE_IMAGE_DESCRIPTION: &str = "It shows behind you on this camera, in every scene.";
pub const CHOOSE_IMAGE_EMPTY: &str = "No images yet. Add one in Images.";
pub const OPEN_IMAGES_LABEL: &str = "Open Images";
pub const DONE_LABEL: &str = "Done";
pub const DESCRIPTION: &str = "Blurs or replaces what's behind you in the recording, the livestream, Clips, Videorc Camera and the room. This camera keeps it in every scene.";
pub const HINT: &str =
    "Works best with light on your face. Done on this Mac, before anything is recorded or sent.";
/// [`LOCK_LINE`] on this platform: the computer the effect runs on, by the
/// platform's own noun (`format::device_noun`). Electron says "Mac"
/// everywhere; on Windows that named the wrong computer. An unknown
/// platform keeps the Mac words.
pub fn lock_line(platform: Option<&str>) -> String {
    match platform {
        None | Some("darwin") => LOCK_LINE.to_string(),
        Some(platform) => format!(
            "Done on this {}, before anything is recorded or sent.",
            crate::format::device_noun(platform)
        ),
    }
}

/// [`HINT`] on this platform (see [`lock_line`]).
pub fn hint(platform: Option<&str>) -> String {
    format!(
        "Works best with light on your face. {}",
        lock_line(platform)
    )
}
/// The blur caveat: a blur never promises the room is gone.
pub const BLUR_CAVEAT: &str =
    "A blur can still show large shapes and colors behind you. For full privacy, pick a picture.";
pub const SCREEN_HINT: &str = "Needs an evenly lit green or blue screen behind you.";
pub const NO_CAMERA: &str = "Choose a camera first.";
/// Rooms before S8: the effects are disabled while a room is open.
pub const ROOM_BACKGROUND_UNAVAILABLE: &str = "Background effects come to rooms in a later update.";
pub const ROOM_CAMERA_OFF_FOR_BACKGROUND: &str = "Background effects come to rooms in a later update, so your camera is off in the room. Turn off the background effect to show it.";
/// Plan 279: as many cameras have an effect as this computer can take (two on
/// a Mac, one elsewhere).
pub fn background_limit_line(limit: u32) -> &'static str {
    match limit {
        1 => "Background effects run on one camera at a time.",
        2 => "Background effects run on two cameras at a time.",
        3 => "Background effects run on three cameras at a time.",
        _ => "Background effects already run on as many cameras as they can.",
    }
}

/// Why no effect can be turned on now, whatever the platform: an open room,
/// or `limit`, set by the backend while this camera can't have one.
pub fn effects_lock(room_open: bool, limit: Option<u32>) -> Option<&'static str> {
    if room_open {
        Some(ROOM_BACKGROUND_UNAVAILABLE)
    } else {
        limit.map(background_limit_line)
    }
}

/// `COVER_LINE_AFTER_MS`: how long the cover stands in before the Studio says so.
pub const COVER_LINE_AFTER_MS: u64 = 2000;
/// `CAMERA_BACKGROUND_KEYWORDS`: what people type for it in ⌘K.
pub const KEYWORDS: [&str; 8] = [
    "background",
    "blur",
    "background blur",
    "blur background",
    "virtual background",
    "replace background",
    "background image",
    "privacy",
];

/// The groups, in the order the popover and the Scene page show them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Blur,
    Images,
    Screens,
}

impl Group {
    /// `CAMERA_BACKGROUND_GROUP_LABELS`.
    pub fn label(self) -> &'static str {
        match self {
            Group::Blur => "Blur",
            Group::Images => "Images",
            Group::Screens => "Screen behind you",
        }
    }
}

/// `CameraBackgroundChoiceId`: the tile a pick lights up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChoiceId {
    Off,
    SlightBlur,
    StrongBlur,
    Green,
    Blue,
    /// A picture: its asset's id.
    Image(String),
}

impl ChoiceId {
    /// As Electron spells it (`image:<assetId>` for a picture).
    pub fn as_string(&self) -> String {
        match self {
            ChoiceId::Off => "off".into(),
            ChoiceId::SlightBlur => "slight-blur".into(),
            ChoiceId::StrongBlur => "strong-blur".into(),
            ChoiceId::Green => "green".into(),
            ChoiceId::Blue => "blue".into(),
            ChoiceId::Image(id) => format!("image:{id}"),
        }
    }
}

/// `CameraBackgroundImage`: one picture from the Images library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub asset_id: String,
    pub name: String,
    pub picture: Option<String>,
}

/// Pictures shipped in the Images library, in the same order and with the
/// same names. Missing packaged files must not produce selectable tiles.
pub fn bundled_images(root: &std::path::Path) -> Vec<Image> {
    crate::scenes::background::BUNDLED_BACKGROUNDS
        .iter()
        .filter_map(|(id, file)| {
            let path = root.join(file);
            let name = crate::scenes::background::bundled_background_name(id)?;
            path.is_file().then(|| Image {
                asset_id: (*id).to_string(),
                name: name.to_string(),
                picture: Some(path.to_string_lossy().into_owned()),
            })
        })
        .collect()
}

/// The picture types an import may be (`SUPPORTED_BACKGROUND_EXTENSIONS`),
/// the ones the app registers with the backend.
pub const PICTURE_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

/// Plan 264 C1: the picture's own file on disk, the one the backend
/// registers for the camera (never its thumbnail), or none when it is not
/// there. A built-in is its bundled file; an import is the managed copy in
/// `imported_dir`, a regular file (a symlink is refused, as the app's
/// registration refuses it) of a supported type named after the asset's id
/// (a valid asset id), since the app registers an import under its file's
/// stem with exactly these rules.
pub fn picture_file(
    asset: &crate::assets::BackgroundAsset,
    bundled_dir: &std::path::Path,
    imported_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    use crate::assets::{BackgroundAssetKind, managed_file_name_from_path};
    if asset.kind == BackgroundAssetKind::Builtin {
        let (_, file) = crate::scenes::background::BUNDLED_BACKGROUNDS
            .iter()
            .find(|(id, _)| *id == asset.id)?;
        let path = bundled_dir.join(file);
        return path.is_file().then_some(path);
    }
    let file = managed_file_name_from_path(asset.asset_path.as_deref()?)?;
    let (stem, extension) = file.rsplit_once('.')?;
    let valid_id = !stem.is_empty()
        && stem.len() <= 128
        && stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    let supported = PICTURE_EXTENSIONS
        .iter()
        .any(|ext| extension.eq_ignore_ascii_case(ext));
    if stem != asset.id || !valid_id || !supported {
        return None;
    }
    let path = imported_dir.join(&file);
    std::fs::symlink_metadata(&path)
        .is_ok_and(|meta| meta.is_file())
        .then_some(path)
}

/// Plan 264 C1 (`useCameraBackgroundImages`): the Images library's pictures
/// the camera can use, in slot order under each slot's own name: the ten
/// slots' built-ins on a fresh profile, and the streamer's imports in the
/// slots they replaced. Empty, missing and unsupported slots drop out, so
/// does a picture whose own file ([`picture_file`]) is not on disk, and a
/// second slot naming the same asset. The tile shows the thumbnail when
/// there is one.
pub fn library_images(
    registry: &crate::assets::BackgroundAssetRegistry,
    bundled_dir: &std::path::Path,
    imported_dir: &std::path::Path,
) -> Vec<Image> {
    use crate::assets::{can_apply_slot, resolve_asset_disk_path, slot_asset};
    let mut seen = std::collections::HashSet::new();
    registry
        .slots
        .iter()
        .filter(|slot| can_apply_slot(slot))
        .filter_map(|slot| {
            let asset = slot_asset(slot, registry)?;
            let file = picture_file(asset, bundled_dir, imported_dir)?;
            if !seen.insert(asset.id.clone()) {
                return None;
            }
            let picture = resolve_asset_disk_path(asset, bundled_dir, imported_dir)
                .filter(|path| path.is_file())
                .unwrap_or(file);
            Some(Image {
                asset_id: asset.id.clone(),
                name: asset.name.clone(),
                picture: Some(picture.to_string_lossy().into_owned()),
            })
        })
        .collect()
}

/// Plan 264 C1: Images' "Use as camera background" (a picture tile's ⋯).
pub const USE_AS_CAMERA_BACKGROUND: &str = "Use as camera background";
/// The badge on the tile the selected camera uses.
pub const ON_CAMERA_BADGE: &str = "On camera";
/// Why "Use as camera background" waits: the picture already is.
pub const ALREADY_CAMERA_BACKGROUND: &str = "This is your camera background.";
/// Why it waits on a slot whose file is missing or unsupported (its ⋯ has
/// Replace image… for that).
pub const PICTURE_UNAVAILABLE: &str = "Replace this picture first.";

/// Why Images' "Use as camera background" can't run for `asset_id` now, or
/// none when it can. The same rules as the picture tiles in the camera's
/// Background section: a camera first, then the platform's stage, then
/// [`effects_lock`]; a picture that already is the pick says so.
pub fn use_as_camera_background_reason(
    background: &Value,
    asset_id: &str,
    camera_selected: bool,
    effects_lock: Option<&'static str>,
    platform: Option<&str>,
) -> Option<&'static str> {
    if !camera_selected {
        return Some(NO_CAMERA);
    }
    if let Some(reason) = platform_reason(platform).or(effects_lock) {
        return Some(reason);
    }
    (choice_id(background) == Some(ChoiceId::Image(asset_id.to_string())))
        .then_some(ALREADY_CAMERA_BACKGROUND)
}

/// Plan 264 C2: the line a Remove or Replace confirmation adds when some
/// camera uses the picture as its Background.
pub const CAMERA_PICTURE_TURNS_OFF: &str = "Your camera uses this picture as its background. Its background turns off, so viewers see the room behind you.";
/// Plan 264 C2: the Replace image… confirmation's title, before the name.
pub const REPLACE_CAMERA_PICTURE_TITLE_PREFIX: &str = "Replace ";
/// Plan 264 C2: its confirm button: the next step picks the new image.
pub const REPLACE_CAMERA_PICTURE_CONFIRM: &str = "Choose image…";

/// Plan 264 C2: the pictures (asset ids) any camera's Background shows:
/// every camera's, not only the selected one, since each keeps its own.
pub fn camera_pictures_in_use(backgrounds: Option<&Value>) -> std::collections::BTreeSet<String> {
    backgrounds
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|cameras| cameras.values())
        .filter(|background| mode(background) == "image")
        .filter_map(|background| string(background.get("assetId")))
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect()
}

/// Plan 264 C2: the picture `slot_id` holds when no other slot holds it
/// too, so emptying or replacing this slot takes it out of the library
/// (what [`pictures_leaving_library`] will find). Images warns about a
/// camera only then.
pub fn picture_leaving_with_slot<'a>(
    registry: &'a crate::assets::BackgroundAssetRegistry,
    slot_id: &str,
) -> Option<&'a str> {
    let asset_id = registry.slot(slot_id)?.asset_id.as_deref()?;
    let elsewhere = registry
        .slots
        .iter()
        .any(|slot| slot.id != slot_id && slot.asset_id.as_deref() == Some(asset_id));
    (!elsewhere).then_some(asset_id)
}

/// Plan 264 C2: the assets some slot of `before` holds and no slot of
/// `after` does (a Remove, a Replace image…, a Replace which background?,
/// an OBS import into a full slot). The file stays on disk and registers
/// again at the next launch, so a camera still naming one would keep
/// showing a picture the library no longer has.
pub fn pictures_leaving_library(
    before: &crate::assets::BackgroundAssetRegistry,
    after: &crate::assets::BackgroundAssetRegistry,
) -> std::collections::BTreeSet<String> {
    let kept: std::collections::BTreeSet<&str> = after
        .slots
        .iter()
        .filter_map(|slot| slot.asset_id.as_deref())
        .collect();
    before
        .slots
        .iter()
        .filter_map(|slot| slot.asset_id.as_deref())
        .filter(|id| !kept.contains(id))
        .map(str::to_string)
        .collect()
}

/// Plan 264 C2: the cameras' Backgrounds with every picture in `gone`
/// turned Off (each keeps the rest of its setting, as the Off tile does),
/// or none when no camera shows one of them.
pub fn backgrounds_without_pictures(
    backgrounds: Option<&Value>,
    gone: &std::collections::BTreeSet<String>,
) -> Option<Value> {
    let cameras = backgrounds?.as_object()?;
    let mut changed = false;
    let next: serde_json::Map<String, Value> = cameras
        .iter()
        .map(|(camera, background)| {
            let uses_gone = mode(background) == "image"
                && string(background.get("assetId")).is_some_and(|id| gone.contains(id));
            if uses_gone {
                changed = true;
                (
                    camera.clone(),
                    background_for_choice(background, &ChoiceId::Off),
                )
            } else {
                (camera.clone(), background.clone())
            }
        })
        .collect();
    changed.then_some(Value::Object(next))
}

/// `CameraBackgroundChoice`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub id: ChoiceId,
    pub group: Group,
    pub label: String,
    pub picture: Option<String>,
    /// Why it can't be picked now.
    pub disabled_reason: Option<&'static str>,
}

fn mode(background: &Value) -> &str {
    string(background.get("mode")).unwrap_or("off")
}

fn blur_pct(background: &Value) -> f64 {
    finite_number(background.get("blurPct")).unwrap_or(STRONG_BLUR_PCT)
}

/// `cameraBackgroundIsEffect`: a blur, a picture, a video or Cut out (what
/// the effect stage draws), as opposed to Off or a screen key.
pub fn is_effect(background: Option<&Value>) -> bool {
    background
        .is_some_and(|background| matches!(mode(background), "blur" | "image" | "video" | "cutout"))
}

/// `cameraBackgroundFor`: the selected camera's background, Off with Strong
/// blur ready when it has none.
pub fn background_for(
    backgrounds: Option<&Value>,
    camera_id: Option<&str>,
    camera_name: Option<&str>,
    devices: &[Device],
) -> Value {
    match read_camera_background(camera_id, camera_name, devices, backgrounds) {
        ResolvedCameraBackground::Effect(background)
        | ResolvedCameraBackground::CoveredOff(background) => background,
        ResolvedCameraBackground::NothingSaved => default_camera_background(),
    }
}

/// `platformBackgroundReason` (D13): the stage runs on macOS first.
pub fn platform_reason(platform: Option<&str>) -> Option<&'static str> {
    match platform {
        Some("win32") => Some("Background effects come to Windows in a later update."),
        Some("linux") => Some("Background effects come to Linux in a later update."),
        _ => None,
    }
}

/// W428: why a camera is covered on Windows or Linux when a Mac-only
/// background effect is saved for it, with the one button that turns it off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackgroundCoverNotice {
    pub title: &'static str,
    pub description: &'static str,
    pub action_label: &'static str,
}

/// W428: when a Mac-only background effect reaches Windows or Linux (copied
/// settings or a scene file), the engine keeps the camera covered so the room
/// never shows by surprise. Returns the plain-English explanation and button
/// label for that camera, or `None` on a Mac or when no Mac-only effect is on.
pub fn platform_cover_notice(
    background: &Value,
    platform: Option<&str>,
) -> Option<BackgroundCoverNotice> {
    platform_reason(platform)?;
    match mode(background) {
        "blur" => Some(BackgroundCoverNotice {
            title: "Your camera is covered",
            description: "Background blur only works on a Mac. Videorc keeps your camera covered here so your room doesn't show. Turn blur off to show the camera as it is.",
            action_label: "Turn blur off",
        }),
        "image" | "video" | "cutout" => Some(BackgroundCoverNotice {
            title: "Your camera is covered",
            description: "Background effects only work on a Mac. Videorc keeps your camera covered here so your room doesn't show. Turn the background off to show the camera as it is.",
            action_label: "Turn background off",
        }),
        _ => None,
    }
}

/// `cameraBackgroundChoiceId`: the tile the background lights (the nearer
/// blur mark for a slider value), or none for one no tile shows.
pub fn choice_id(background: &Value) -> Option<ChoiceId> {
    match mode(background) {
        "off" => Some(ChoiceId::Off),
        "blur" => Some(
            if blur_pct(background) <= (SLIGHT_BLUR_PCT + STRONG_BLUR_PCT) / 2.0 {
                ChoiceId::SlightBlur
            } else {
                ChoiceId::StrongBlur
            },
        ),
        "image" => string(background.get("assetId"))
            .filter(|id| !id.is_empty())
            .map(|id| ChoiceId::Image(id.to_string())),
        "green" => Some(ChoiceId::Green),
        "blue" => Some(ChoiceId::Blue),
        _ => None,
    }
}

/// `cameraBackgroundForChoice`: the background a pick makes. Off keeps
/// everything else; a screen keeps its key; Slight and Strong set the
/// strength at their marks.
pub fn background_for_choice(current: &Value, choice: &ChoiceId) -> Value {
    let mut next = current.clone();
    let (mode, blur, asset) = match choice {
        ChoiceId::Off => ("off", None, None),
        ChoiceId::SlightBlur => ("blur", Some(SLIGHT_BLUR_PCT), None),
        ChoiceId::StrongBlur => ("blur", Some(STRONG_BLUR_PCT), None),
        ChoiceId::Green => ("green", None, None),
        ChoiceId::Blue => ("blue", None, None),
        ChoiceId::Image(id) => ("image", None, Some(id.as_str())),
    };
    next["mode"] = json!(mode);
    if let Some(blur) = blur {
        next["blurPct"] = json!(blur as i64);
    }
    if let Some(asset) = asset {
        next["assetId"] = json!(asset);
    }
    next
}

/// `cameraBackgroundValueLabel`: the pick in words.
pub fn value_label(background: &Value, images: &[Image]) -> String {
    match mode(background) {
        "blur" => {
            let pct = blur_pct(background);
            if pct == SLIGHT_BLUR_PCT {
                "Slight blur".into()
            } else if pct == STRONG_BLUR_PCT {
                "Strong blur".into()
            } else {
                format!("Blur {pct}%")
            }
        }
        "image" => {
            let asset = string(background.get("assetId"));
            images
                .iter()
                .find(|image| Some(image.asset_id.as_str()) == asset)
                .map_or_else(|| "Picture".into(), |image| image.name.clone())
        }
        "video" => "Video".into(),
        "cutout" => "Cut out".into(),
        "green" => "Green screen".into(),
        "blue" => "Blue screen".into(),
        _ => "Off".into(),
    }
}

/// `cameraBackgroundChoices`' input.
pub struct ChoicesInput<'a> {
    pub images: &'a [Image],
    pub camera_selected: bool,
    /// [`effects_lock`].
    pub effects_lock: Option<&'static str>,
    pub platform: Option<&'a str>,
    pub image_limit: Option<usize>,
}

/// `cameraBackgroundChoices`: every tile, grouped, with why one can't be
/// picked now. Effects wait for the platform's stage and for [`effects_lock`];
/// Off and the two screens always stay. With no camera nothing can be picked.
pub fn choices(input: &ChoicesInput) -> Vec<Choice> {
    let effect_reason = if !input.camera_selected {
        Some(NO_CAMERA)
    } else {
        platform_reason(input.platform).or(input.effects_lock)
    };
    let any_reason = (!input.camera_selected).then_some(NO_CAMERA);
    let images = match input.image_limit {
        Some(limit) => &input.images[..limit.min(input.images.len())],
        None => input.images,
    };
    let tile = |id: ChoiceId, group: Group, label: &str, reason: Option<&'static str>| Choice {
        id,
        group,
        label: label.into(),
        picture: None,
        disabled_reason: reason,
    };
    let mut out = vec![
        tile(ChoiceId::Off, Group::Blur, "Off", any_reason),
        tile(
            ChoiceId::SlightBlur,
            Group::Blur,
            "Slight blur",
            effect_reason,
        ),
        tile(
            ChoiceId::StrongBlur,
            Group::Blur,
            "Strong blur",
            effect_reason,
        ),
    ];
    out.extend(images.iter().map(|image| Choice {
        id: ChoiceId::Image(image.asset_id.clone()),
        group: Group::Images,
        label: image.name.clone(),
        picture: image.picture.clone(),
        disabled_reason: effect_reason,
    }));
    out.push(tile(
        ChoiceId::Green,
        Group::Screens,
        "Green screen",
        any_reason,
    ));
    out.push(tile(
        ChoiceId::Blue,
        Group::Screens,
        "Blue screen",
        any_reason,
    ));
    out
}

/// `imagesPickedFirst`: the picked picture first, then the rest in library
/// order, so the pick never hides behind Choose image….
pub fn images_picked_first(images: &[Image], picked: Option<&str>) -> Vec<Image> {
    let Some(index) = images
        .iter()
        .position(|image| Some(image.asset_id.as_str()) == picked)
    else {
        return images.to_vec();
    };
    let mut out = vec![images[index].clone()];
    out.extend(
        images
            .iter()
            .enumerate()
            .filter(|(at, _)| *at != index)
            .map(|(_, image)| image.clone()),
    );
    out
}

/// `cameraBackgroundStageLine`: the line under the Camera row (never a
/// toast): the cover after 2 s, or a stage that can't run here. None while
/// it runs, or for Off and a screen. Always a warning.
pub fn stage_line(status: Option<&CameraBackgroundStatus>) -> Option<String> {
    let status = status?;
    let sees = match status.mode {
        CameraBackgroundMode::Blur => "Viewers see your whole camera blurred",
        CameraBackgroundMode::Cutout => "Viewers see your scene without you",
        CameraBackgroundMode::Image | CameraBackgroundMode::Video => {
            "Viewers see only your picture"
        }
        _ => return None,
    };
    match status.state {
        CameraBackgroundStageState::Unavailable => Some(format!(
            "Background effects can't run on this Mac right now. {sees} until you turn the effect off."
        )),
        CameraBackgroundStageState::Cover
            if status.cover_for_ms.unwrap_or(0) >= COVER_LINE_AFTER_MS =>
        {
            Some(format!(
                "Background is catching up. {sees} until it's back."
            ))
        }
        _ => None,
    }
}

/// `cameraBackgroundCommand`: ⌘K's quick command by state.
pub fn command(background: &Value) -> (&'static str, ChoiceId) {
    if is_effect(Some(background)) {
        ("Turn off background effect", ChoiceId::Off)
    } else {
        ("Blur background", ChoiceId::StrongBlur)
    }
}

/// `cameraBackgroundKeyOf`: a screen's tuning, with the scene key's defaults
/// for a camera that never had one.
pub fn key_of(background: &Value) -> Value {
    background
        .get("key")
        .filter(|key| key.is_object())
        .cloned()
        .unwrap_or_else(|| json!({"similarityPct": 40, "smoothnessPct": 8, "spillPct": 10}))
}

// --- Hide edges (`components/scene/camera-key-edges.ts`, plan 227 B) ---

/// `CAMERA_KEY_EDGE_IDS` with `CAMERA_KEY_EDGE_LABELS`, in the order the
/// screen's Crop fields use.
pub const KEY_EDGES: [(&str, &str); 4] = [
    ("leftPct", "Left"),
    ("topPct", "Top"),
    ("rightPct", "Right"),
    ("bottomPct", "Bottom"),
];

/// `cameraKeyEdgesOf`: a key's edges, every side present (none set reads
/// as all 0).
pub fn key_edges_of(edges: Option<&Value>) -> Value {
    let mut out = serde_json::Map::new();
    for (side, _) in KEY_EDGES {
        let pct = edges
            .and_then(|edges| edges.get(side))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        out.insert(side.into(), json!(pct as i64));
    }
    Value::Object(out)
}

/// `parseCameraKeyEdgePct`: a typed side as a whole percent in 0–25, or
/// none when the text is not a number. Accepts a trailing % and a comma
/// decimal.
pub fn parse_key_edge_pct(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    let cleaned = trimmed
        .strip_suffix('%')
        .unwrap_or(trimmed)
        .trim()
        .replacen(',', ".", 1);
    if cleaned.is_empty() {
        return None;
    }
    let parsed = super::js_value::to_number(Some(&Value::String(cleaned)));
    parsed.is_finite().then(|| {
        super::camera_background::KEY_EDGE_MAX_PCT.min(0f64.max(super::js_value::round(parsed)))
    })
}

/// `cameraKeyEdgesPatch`: the edges with one side changed, or none when
/// nothing changes.
pub fn key_edges_patch(edges: &Value, side: &str, text: &str) -> Option<Value> {
    let pct = parse_key_edge_pct(text)?;
    let all = key_edges_of(Some(edges));
    if all.get(side).and_then(Value::as_f64) == Some(pct) {
        return None;
    }
    let mut next = all;
    next[side] = json!(pct as i64);
    Some(next)
}

/// `cameraKeyEdgesSet`: some side hides something.
pub fn key_edges_set(edges: &Value) -> bool {
    KEY_EDGES.iter().any(|(side, _)| {
        edges
            .get(side)
            .and_then(Value::as_f64)
            .is_some_and(|pct| pct > 0.0)
    })
}

// --- green screen in reach (`lib/green-screen.ts`) ---

pub const CHROMA_KEY_GREEN: &str = "#00FF00";
pub const CHROMA_KEY_BLUE: &str = "#0000FF";
/// `GREEN_SCREEN_KEYWORDS`.
pub const GREEN_SCREEN_KEYWORDS: [&str; 10] = [
    "green screen",
    "greenscreen",
    "blue screen",
    "bluescreen",
    "chroma",
    "chroma key",
    "key out",
    "remove background",
    "background removal",
    "transparent background",
];

/// `greenScreenColor`: the key's colour; the stored hex may be either case.
pub fn green_screen_is_blue(layout: &Value) -> bool {
    string(layout.get("cameraChromaKeyColor"))
        .is_some_and(|hex| hex.eq_ignore_ascii_case(CHROMA_KEY_BLUE))
}

/// `greenScreenLabel`: "Blue screen" once a blue key is on, else "Green
/// screen".
pub fn green_screen_label(layout: &Value) -> &'static str {
    if layout["cameraChromaKeyEnabled"] == Value::Bool(true) && green_screen_is_blue(layout) {
        "Blue screen"
    } else {
        "Green screen"
    }
}

/// `greenScreenCommandLabel`: ⌘K's words for the switch.
pub fn green_screen_command_label(layout: &Value) -> String {
    if layout["cameraChromaKeyEnabled"] == Value::Bool(true) {
        format!("Turn off {}", green_screen_label(layout).to_lowercase())
    } else {
        "Turn on green screen".into()
    }
}

// --- the control's state (`components/camera-background/use-camera-background.ts`) ---

/// A slider's value mid-drag, for the camera it was dragged on: the control
/// shows it until the drop, and a drop after the camera changed commits
/// nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BackgroundDraft(Option<(String, Value)>);

impl BackgroundDraft {
    /// The background the control shows for `camera_id`.
    pub fn shown(
        &self,
        backgrounds: Option<&Value>,
        camera_id: Option<&str>,
        camera_name: Option<&str>,
        devices: &[Device],
    ) -> Value {
        match &self.0 {
            Some((camera, value)) if Some(camera.as_str()) == camera_id => value.clone(),
            _ => background_for(backgrounds, camera_id, camera_name, devices),
        }
    }

    /// `set(next, {commit: false})`: held for this camera.
    pub fn hold(&mut self, camera_id: Option<&str>, value: Value) {
        if let Some(camera) = camera_id.filter(|id| !id.is_empty()) {
            self.0 = Some((camera.to_string(), value));
        }
    }

    /// `set(next)` / `choose`: the draft goes; the value to apply, or none
    /// when the draft belonged to another camera.
    pub fn commit(&mut self, camera_id: Option<&str>, value: Value) -> Option<Value> {
        let stale = self
            .0
            .as_ref()
            .is_some_and(|(camera, _)| Some(camera.as_str()) != camera_id);
        self.0 = None;
        (!stale).then_some(value)
    }
}

// --- the Scene page's Background section (`camera-background-section.tsx`) ---

/// `SECTION_IMAGES`: the pictures the section's row shows before Choose image….
pub const SECTION_IMAGES: usize = 2;
/// `POPOVER_IMAGES`: the pictures the Studio popover shows before Choose….
pub const POPOVER_IMAGES: usize = 3;
/// `BLUR_MARKS` and the slider's range.
pub const BLUR_MARKS: [(f64, &str); 2] = [(SLIGHT_BLUR_PCT, "Slight"), (STRONG_BLUR_PCT, "Strong")];
pub const BLUR_MIN_PCT: f64 = 10.0;
pub const BLUR_MAX_PCT: f64 = 100.0;

/// A screen's tuning, as its sliders and Hide edges show it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenTuningView {
    pub similarity_pct: f64,
    pub smoothness_pct: f64,
    pub spill_pct: f64,
    /// Every side present (`NO_CAMERA_KEY_EDGES` when none is set).
    pub hide_edges: Value,
}

/// The camera's Background section on the Scene page.
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundSectionView {
    pub label: &'static str,
    pub description: &'static str,
    /// Off, the blurs, the first two pictures (the picked one first), the
    /// screens.
    pub tiles: Vec<Choice>,
    pub selected: Option<ChoiceId>,
    /// W428: shown on Windows or Linux when a Mac-only background effect is
    /// saved for this camera, keeping it covered until the user turns it off.
    pub cover_notice: Option<BackgroundCoverNotice>,
    /// Why the effects can't be picked (no camera first).
    pub reason: Option<&'static str>,
    /// Choose image… opens the Images list (a camera is selected).
    pub choose_image: bool,
    /// Blur strength, for a blur.
    pub blur_pct: Option<f64>,
    /// The key's tuning, for Green or Blue screen.
    pub screen: Option<ScreenTuningView>,
    /// The line under the section: the hint, with the blur caveat for a blur
    /// and the screen hint for a key; none without a camera.
    pub hint: Option<String>,
}

/// The section for the selected camera's background (the shown one: a
/// draft mid-drag, else the stored pick).
pub fn background_section_view(
    background: &Value,
    images: &[Image],
    camera_selected: bool,
    effects_lock: Option<&'static str>,
    platform: Option<&str>,
) -> BackgroundSectionView {
    let shown_images = images_picked_first(images, string(background.get("assetId")));
    let tiles = choices(&ChoicesInput {
        images: &shown_images,
        camera_selected,
        effects_lock,
        platform,
        image_limit: Some(SECTION_IMAGES),
    });
    let effect_reason = platform_reason(platform).or(effects_lock);
    let mode = mode(background);
    let screen = matches!(mode, "green" | "blue");
    let cover_notice = camera_selected
        .then(|| platform_cover_notice(background, platform))
        .flatten();
    let key = key_of(background);
    let tuning =
        |name: &str, fallback: f64| key.get(name).and_then(Value::as_f64).unwrap_or(fallback);
    BackgroundSectionView {
        label: LABEL,
        description: DESCRIPTION,
        tiles,
        selected: choice_id(background),
        cover_notice,
        reason: if camera_selected {
            effect_reason
        } else {
            Some(NO_CAMERA)
        },
        choose_image: camera_selected,
        blur_pct: (mode == "blur" && cover_notice.is_none()).then(|| blur_pct(background)),
        screen: screen.then(|| ScreenTuningView {
            similarity_pct: tuning("similarityPct", 40.0),
            smoothness_pct: tuning("smoothnessPct", 8.0),
            spill_pct: tuning("spillPct", 10.0),
            hide_edges: key_edges_of(key.get("hideEdges")),
        }),
        hint: (camera_selected && cover_notice.is_none()).then(|| match mode {
            "blur" => format!("{} {BLUR_CAVEAT}", hint(platform)),
            _ if screen => SCREEN_HINT.to_string(),
            _ => hint(platform),
        }),
    }
}

/// `setKey(patch)`: the background with its key's tuning changed.
pub fn background_with_key(background: &Value, patch: &serde_json::Map<String, Value>) -> Value {
    let mut key = key_of(background).as_object().cloned().unwrap_or_default();
    key.extend(patch.clone());
    let mut next = background.clone();
    next["key"] = Value::Object(key);
    next
}

#[cfg(test)]
#[path = "camera_background_view_tests.rs"]
mod tests;
