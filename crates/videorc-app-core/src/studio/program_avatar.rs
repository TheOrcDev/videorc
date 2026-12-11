//! Plan 249 S4/S5 on plan 260 S1.8 (E1 part 2): the avatar a managed
//! show's Program preview draws over its picture (`show-stage.tsx`
//! ProgramAvatar). With the backend holding the host seat there is no
//! renderer avatar publisher to hand the Studio its preview
//! (`RoomAvatarPublisher#makePreview`), so the app reads the content the
//! backend's room sends, `cloud.room.avatar.get` (`{held, content}`), and
//! makes the preview the publisher made: the landscape lane, its atlas
//! variant when there is one (what an animating output draws), nothing when
//! the avatar goes to neither output.
//!
//! The layers are held to the rules a program page holds them to
//! (`parseAvatarSnapshot`, `avatarPng`, `parseAvatarAtlasMeta`); content a
//! page would refuse says "Avatar preview failed". An atlas layer draws its
//! neutral cell at rest (`restingDraw` on the 1920×1080 motion canvas): the
//! motion runs in the backend for the pages, not in this preview.
//!
//! Pure: the GPUI side polls, decodes and draws. [`AvatarPoll`] keeps the
//! last answer so an unchanged one costs no layout, decode or redraw.

use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::captions::decode_base64;
use crate::studio::program_graphics::FractionRect;

/// `cloud.room.avatar.get`.
pub const AVATAR_GET: &str = "cloud.room.avatar.get";
/// The publisher's refresh: once a second while the room is open.
pub const AVATAR_POLL_MS: u64 = 1000;
/// "Avatar preview failed" (`show-stage.tsx`).
pub const AVATAR_PREVIEW_FAILED: &str = "Avatar preview failed";
/// `AVATAR_MOTION_CANVAS.h`: the landscape output the preview shows.
pub const AVATAR_MOTION_CANVAS_H: (f64, f64) = (1920., 1080.);
/// `avatarPng`'s limits.
const AVATAR_PNG_MAX_BASE64: usize = 256 * 1024;
const AVATAR_PNG_MAX_SIDE: u32 = 1024;
/// `parseAvatarAtlasMeta`'s limits.
const ATLAS_MAX_CELLS: usize = 64;
const ATLAS_MIN_CELL_PX: u32 = 32;
const ATLAS_MAX_TALK: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AvatarKind {
    Avatar,
    Bubble,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AvatarAsset {
    pub hash: String,
    pub png: String,
    pub width: u32,
    pub height: u32,
}

/// One `AvatarLayer` of a lane.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvatarContentLayer {
    pub kind: AvatarKind,
    pub rect: FractionRect,
    pub asset: AvatarAsset,
    pub expires_at: Option<f64>,
    /// The pack's meta when the PNG is an atlas; read by [`atlas_meta`].
    #[serde(default)]
    pub atlas: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AvatarLanes {
    pub h: Vec<AvatarContentLayer>,
    pub v: Vec<AvatarContentLayer>,
}

/// `AvatarContent`: what `cloud.room.avatar.set` carries.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AvatarContent {
    pub h: Vec<AvatarContentLayer>,
    pub v: Vec<AvatarContentLayer>,
    pub stream: bool,
    pub recording: bool,
    pub animated: Option<AvatarLanes>,
}

/// The cell of an atlas the preview draws, and its place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AtlasCell {
    /// `[x, y, w, h]` in the atlas PNG's pixels.
    pub rect: [u32; 4],
}

/// A layer as the Program preview draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct AvatarPreviewLayer {
    pub kind: AvatarKind,
    /// Where it is drawn, in fractions of the frame: the layer's rect, or
    /// for an atlas the neutral cell's square at rest.
    pub place: FractionRect,
    pub hash: String,
    pub width: u32,
    pub height: u32,
    pub png: String,
    pub expires_at: Option<f64>,
    /// An atlas: the one cell drawn from it.
    pub cell: Option<AtlasCell>,
}

impl AvatarPreviewLayer {
    /// The picture's key: the PNG, and for an atlas the cell cut from it.
    pub fn image_key(&self) -> String {
        match self.cell {
            Some(AtlasCell { rect: [x, y, w, h] }) => format!("{}#{x},{y},{w},{h}", self.hash),
            None => self.hash.clone(),
        }
    }
}

/// What a poll's answer changed.
#[derive(Debug, Clone, PartialEq)]
pub enum AvatarRead {
    /// The very answer drawn now: no layout, no decode, no redraw.
    Unchanged,
    /// New layers (empty: nothing drawn), or `Err` when the content breaks
    /// a rule a program page holds it to.
    Changed(Result<Vec<AvatarPreviewLayer>, String>),
}

/// The last answer, so the next identical one changes nothing.
#[derive(Debug, Default)]
pub struct AvatarPoll {
    last: Option<Value>,
}

impl AvatarPoll {
    /// Reads `cloud.room.avatar.get`'s answer at `now_ms`.
    pub fn read(&mut self, answer: Value, now_ms: f64) -> AvatarRead {
        if self.last.as_ref() == Some(&answer) {
            return AvatarRead::Unchanged;
        }
        let read = read_avatar_answer(&answer)
            .and_then(|content| preview_layers(content.as_ref(), now_ms));
        self.last = Some(answer);
        AvatarRead::Changed(read)
    }

    /// Forgets the last answer: the next one is read whole.
    pub fn forget(&mut self) {
        self.last = None;
    }
}

/// `{held, content}`: the content, `None` without a seat or an avatar.
pub fn read_avatar_answer(answer: &Value) -> Result<Option<AvatarContent>, String> {
    let held = answer
        .get("held")
        .and_then(Value::as_bool)
        .ok_or("the avatar answer has no `held`")?;
    match answer.get("content") {
        _ if !held => Ok(None),
        None | Some(Value::Null) => Ok(None),
        Some(content) => serde_json::from_value(content.clone())
            .map(Some)
            .map_err(|error| format!("the avatar content didn't read: {error}")),
    }
}

/// `#makePreview` and the view's `commit`: the landscape lane (its atlas
/// variant first) while the avatar goes to an output, expired layers
/// dropped, the avatar under its bubble. `Err` when a page would refuse it.
pub fn preview_layers(
    content: Option<&AvatarContent>,
    now_ms: f64,
) -> Result<Vec<AvatarPreviewLayer>, String> {
    let Some(content) = content else {
        return Ok(Vec::new());
    };
    if !content.stream && !content.recording {
        return Ok(Vec::new());
    }
    let lane = content
        .animated
        .as_ref()
        .map(|animated| &animated.h)
        .unwrap_or(&content.h);
    if lane.len() > 2 {
        return Err("more avatar layers than a page takes".into());
    }
    let mut layers: Vec<AvatarPreviewLayer> = Vec::new();
    for layer in lane {
        let refuse = || format!("an avatar {:?} layer is not one a page takes", layer.kind);
        let asset = &layer.asset;
        if layers.iter().any(|seen| seen.kind == layer.kind)
            || !layer.rect.valid()
            || !valid_hash(&asset.hash)
            || avatar_png(&asset.png, asset.width, asset.height).is_none()
            || layer
                .expires_at
                .is_some_and(|at| !(at.is_finite() && at > 0.))
            || (layer.kind == AvatarKind::Bubble && layer.expires_at.is_none())
        {
            return Err(refuse());
        }
        let cell = match &layer.atlas {
            None => None,
            Some(_) if layer.kind != AvatarKind::Avatar => return Err(refuse()),
            Some(meta) => Some(atlas_meta(meta, asset.width, asset.height).ok_or_else(refuse)?),
        };
        if layer.expires_at.is_some_and(|at| at <= now_ms) {
            continue;
        }
        let place = match cell {
            Some(_) => resting_place(layer.rect),
            None => layer.rect,
        };
        layers.push(AvatarPreviewLayer {
            kind: layer.kind,
            place,
            hash: asset.hash.clone(),
            width: asset.width,
            height: asset.height,
            png: asset.png.clone(),
            expires_at: layer.expires_at,
            cell,
        });
    }
    layers.sort_by_key(|layer| layer.kind == AvatarKind::Bubble);
    Ok(layers)
}

/// The longest the expiry timer waits: a far-off `expiresAt` (the gallery
/// bubble's 9e15) would overflow the platform timer's nanoseconds; the timer
/// fires at this bound and waits again for the same expiry, once an hour.
pub const AVATAR_EXPIRY_WAIT_MAX: Duration = Duration::from_secs(3600);

/// How long the expiry timer waits from `now_ms`: until the next drawn
/// layer's end, at most [`AVATAR_EXPIRY_WAIT_MAX`]. `None`: no timer.
pub fn next_avatar_wait(layers: &[AvatarPreviewLayer], now_ms: f64) -> Option<Duration> {
    let ms = (next_avatar_expiry(layers, now_ms)? - now_ms).ceil();
    Some(Duration::from_millis(
        ms.clamp(0., AVATAR_EXPIRY_WAIT_MAX.as_millis() as f64) as u64,
    ))
}

/// When the next drawn layer expires (the bubble's end): the one redraw it
/// needs.
pub fn next_avatar_expiry(layers: &[AvatarPreviewLayer], now_ms: f64) -> Option<f64> {
    layers
        .iter()
        .filter_map(|layer| layer.expires_at)
        .filter(|at| *at > now_ms)
        .min_by(f64::total_cmp)
}

/// Whether a layer is drawn at `now_ms` (`step()` drops it at its end).
pub fn avatar_layer_shown(layer: &AvatarPreviewLayer, now_ms: f64) -> bool {
    layer.expires_at.is_none_or(|at| at > now_ms)
}

/// A layer's PNG bytes, checked as a page checks them and against the
/// asset's hash (`AvatarReceiver.accept`). The caller decodes them and,
/// for an atlas, cuts the cell.
pub fn avatar_layer_png(layer: &AvatarPreviewLayer) -> Option<Vec<u8>> {
    let bytes = avatar_png(&layer.png, layer.width, layer.height)?;
    (format!("{:x}", Sha256::digest(&bytes)) == layer.hash).then_some(bytes)
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `avatarPng`: a bounded static PNG of the stated size (no APNG), its
/// header checked before anything decodes it.
pub fn avatar_png(png: &str, width: u32, height: u32) -> Option<Vec<u8>> {
    let body = png.trim_end_matches('=');
    if png.len() > AVATAR_PNG_MAX_BASE64
        || png.len() < 44
        || !png.len().is_multiple_of(4)
        || png.len() - body.len() > 2
        || body.is_empty()
        || !body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
    {
        return None;
    }
    let bytes = decode_base64(png)?;
    if bytes.len() < 33 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let word =
        |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    if word(8) != 13
        || word(12) != 0x4948_4452
        || word(16) != width
        || word(20) != height
        || width < 1
        || height < 1
        || width > AVATAR_PNG_MAX_SIDE
        || height > AVATAR_PNG_MAX_SIDE
        || u64::from(width) * u64::from(height) > 1024 * 1024
    {
        return None;
    }
    let mut offset = 8;
    while offset + 12 <= bytes.len() {
        let length = word(offset) as usize;
        let kind = word(offset + 4);
        // acTL, fcTL, fdAT: APNG is not a static bounded raster.
        if length > bytes.len() - offset - 12
            || matches!(kind, 0x6163_544c | 0x6663_544c | 0x6664_4154)
        {
            return None;
        }
        offset += length + 12;
        if kind == 0x4945_4e44 {
            return (offset == bytes.len() && length == 0).then_some(bytes);
        }
    }
    None
}

/// `parseAnimatorPack` + `parseAvatarAtlasMeta` against the PNG's size:
/// the neutral cell, once the whole meta passed (the preview draws only
/// that cell at rest, where the pivot plays no part).
fn atlas_meta(meta: &Value, width: u32, height: u32) -> Option<AtlasCell> {
    let finite = |v: &Value, min: f64, max: f64| {
        v.as_f64()
            .filter(|n| n.is_finite() && (min..=max).contains(n))
    };
    let pair = |v: Option<&Value>, min: f64, max: f64| -> Option<[f64; 2]> {
        let items = v?.as_array()?;
        (items.len() == 2).then_some(())?;
        Some([finite(&items[0], min, max)?, finite(&items[1], min, max)?])
    };
    let cells = meta.get("cells")?.as_array()?;
    if cells.is_empty() || cells.len() > ATLAS_MAX_CELLS {
        return None;
    }
    pair(meta.get("pivot"), 0., 1.)?;
    finite(meta.get("headTop")?, 0., 1.)?;
    let neutral = meta.get("neutral")?.as_str()?;
    let talk = meta.get("talk")?.as_array()?;
    if talk.len() > ATLAS_MAX_TALK {
        return None;
    }
    let mut ids: Vec<&str> = Vec::new();
    let mut neutral_cell = None;
    for cell in cells {
        let id = cell.get("id")?.as_str()?;
        if id.is_empty()
            || id.len() > 40
            || !id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || ids.contains(&id)
        {
            return None;
        }
        let gaze = match cell.get("kind")?.as_str()? {
            "gaze" => {
                pair(cell.get("gaze"), -1., 1.)?;
                true
            }
            "reaction" if cell.get("gaze") == Some(&Value::Null) => false,
            _ => return None,
        };
        let rect = cell.get("rect")?.as_array()?;
        if rect.len() != 4 {
            return None;
        }
        let mut n = [0u32; 4];
        for (slot, value) in n.iter_mut().zip(rect) {
            let value = value.as_u64().filter(|v| *v <= 1024)?;
            *slot = value as u32;
        }
        let [x, y, w, h] = n;
        if w < ATLAS_MIN_CELL_PX || h != w || x + w > width || y + h > height {
            return None;
        }
        if id == neutral {
            if !gaze {
                return None;
            }
            neutral_cell = Some(AtlasCell { rect: n });
        }
        ids.push(id);
    }
    let mut seen: Vec<&str> = Vec::new();
    for id in talk {
        let id = id.as_str()?;
        if !ids.contains(&id) || seen.contains(&id) {
            return None;
        }
        seen.push(id);
    }
    neutral_cell
}

/// `restingDraw` painted by `paintAvatarDraw` with no affine or
/// translation: the neutral cell fills the square of the box's shorter
/// side, centred in the box, on the 1920×1080 canvas.
fn resting_place(box_: FractionRect) -> FractionRect {
    let (width, height) = AVATAR_MOTION_CANVAS_H;
    let (w, h) = (box_.w * width, box_.h * height);
    let size = w.min(h);
    let (cx, cy) = (box_.x * width + w / 2., box_.y * height + h / 2.);
    FractionRect {
        x: (cx - size / 2.) / width,
        y: (cy - size / 2.) / height,
        w: size / width,
        h: size / height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::gallery_show_stage::{GalleryShowStage, gallery_room_avatar};
    use serde_json::json;

    fn answer() -> Value {
        json!({ "held": true, "content": gallery_room_avatar(GalleryShowStage::Program).unwrap() })
    }

    #[test]
    fn an_unchanged_answer_changes_nothing() {
        let mut poll = AvatarPoll::default();
        let AvatarRead::Changed(Ok(layers)) = poll.read(answer(), 0.) else {
            panic!("the first answer is read");
        };
        assert_eq!(layers.len(), 2);
        // The very same answer again: no layout, no decode, no redraw.
        assert_eq!(poll.read(answer(), 1000.), AvatarRead::Unchanged);
        // A changed one is read; so is any answer after `forget`.
        let none = json!({ "held": true, "content": null });
        assert_eq!(
            poll.read(none.clone(), 2000.),
            AvatarRead::Changed(Ok(Vec::new()))
        );
        assert_eq!(poll.read(none.clone(), 3000.), AvatarRead::Unchanged);
        poll.forget();
        assert_eq!(poll.read(none, 4000.), AvatarRead::Changed(Ok(Vec::new())));
    }

    #[test]
    fn without_a_seat_or_an_output_nothing_is_drawn() {
        let content = answer()["content"].clone();
        let unheld = json!({ "held": false, "content": content });
        assert_eq!(read_avatar_answer(&unheld), Ok(None));
        assert!(read_avatar_answer(&json!({ "content": null })).is_err());
        let mut off: AvatarContent = serde_json::from_value(content).unwrap();
        off.stream = false;
        off.recording = false;
        assert_eq!(preview_layers(Some(&off), 0.), Ok(Vec::new()));
        assert_eq!(preview_layers(None, 0.), Ok(Vec::new()));
    }

    #[test]
    fn the_atlas_rests_on_its_neutral_cell_under_the_bubble() {
        let content: AvatarContent = serde_json::from_value(answer()["content"].clone()).unwrap();
        let layers = preview_layers(Some(&content), 0.).unwrap();
        // The animated lane, avatar first.
        assert_eq!(layers[0].kind, AvatarKind::Avatar);
        assert_eq!(
            layers[0].cell,
            Some(AtlasCell {
                rect: [0, 0, 64, 64]
            })
        );
        assert_eq!(layers[1].kind, AvatarKind::Bubble);
        assert_eq!(layers[1].cell, None);
        // A 240×300 px box: the 240 px square centred in it.
        let rest = resting_place(FractionRect {
            x: 960. / 1920.,
            y: 540. / 1080.,
            w: 240. / 1920.,
            h: 300. / 1080.,
        });
        assert!((rest.x * 1920. - 960.).abs() < 1e-9);
        assert!((rest.y * 1080. - 570.).abs() < 1e-9);
        assert!((rest.w * 1920. - 240.).abs() < 1e-9);
        assert!((rest.h * 1080. - 240.).abs() < 1e-9);
        // Without the animated lane: the still.
        let still = AvatarContent {
            animated: None,
            ..content
        };
        let layers = preview_layers(Some(&still), 0.).unwrap();
        assert_eq!(layers[0].cell, None);
        assert_eq!(layers[0].width, 64);
    }

    #[test]
    fn a_bubble_ends_at_its_expiry() {
        let mut content: AvatarContent =
            serde_json::from_value(answer()["content"].clone()).unwrap();
        let lane = &mut content.animated.as_mut().unwrap().h;
        lane[1].expires_at = Some(5000.);
        let layers = preview_layers(Some(&content), 1000.).unwrap();
        assert_eq!(next_avatar_expiry(&layers, 1000.), Some(5000.));
        assert_eq!(
            next_avatar_wait(&layers, 1000.),
            Some(Duration::from_millis(4000))
        );
        assert!(avatar_layer_shown(&layers[1], 4999.));
        assert!(!avatar_layer_shown(&layers[1], 5000.));
        assert!(avatar_layer_shown(&layers[0], 9e15));
        // Already over when read: not drawn at all.
        assert_eq!(preview_layers(Some(&content), 5000.).unwrap().len(), 1);
    }

    #[test]
    fn the_expiry_wait_is_clamped_to_an_hour() {
        let content: AvatarContent = serde_json::from_value(answer()["content"].clone()).unwrap();
        let layers = preview_layers(Some(&content), 1.7e12).unwrap();
        // The gallery bubble ends at 9e15: the timer waits an hour, not
        // 285,000 years of nanoseconds.
        assert_eq!(next_avatar_expiry(&layers, 1.7e12), Some(9e15));
        assert_eq!(
            next_avatar_wait(&layers, 1.7e12),
            Some(AVATAR_EXPIRY_WAIT_MAX)
        );
        // The avatar alone never expires: no timer.
        assert_eq!(next_avatar_wait(&layers[..1], 1.7e12), None);
    }

    #[test]
    fn content_a_page_would_refuse_fails_the_preview() {
        let content: AvatarContent = serde_json::from_value(answer()["content"].clone()).unwrap();
        let broken = |edit: &dyn Fn(&mut AvatarContentLayer)| {
            let mut content = content.clone();
            edit(&mut content.animated.as_mut().unwrap().h[0]);
            preview_layers(Some(&content), 0.)
        };
        assert!(broken(&|layer| layer.asset.hash = "x".into()).is_err());
        assert!(broken(&|layer| layer.asset.width = 65).is_err());
        assert!(broken(&|layer| layer.rect.x = 0.95).is_err());
        assert!(broken(&|layer| layer.kind = AvatarKind::Bubble).is_err());
        assert!(
            broken(&|layer| layer.atlas.as_mut().unwrap()["neutral"] = json!("blink")).is_err()
        );
        assert!(
            broken(
                &|layer| layer.atlas.as_mut().unwrap()["cells"][0]["rect"] = json!([0, 0, 16, 16])
            )
            .is_err()
        );
        let mut bubble = content.clone();
        bubble.animated.as_mut().unwrap().h[1].expires_at = None;
        assert!(preview_layers(Some(&bubble), 0.).is_err());
        let mut three = content.clone();
        let extra = three.h[0].clone();
        three.animated.as_mut().unwrap().h.push(extra);
        assert!(preview_layers(Some(&three), 0.).is_err());
    }

    #[test]
    fn a_layers_png_is_read_only_when_its_hash_holds() {
        let content: AvatarContent = serde_json::from_value(answer()["content"].clone()).unwrap();
        let layers = preview_layers(Some(&content), 0.).unwrap();
        assert!(avatar_layer_png(&layers[0]).is_some_and(|bytes| bytes.starts_with(b"\x89PNG")));
        let mut wrong = layers[0].clone();
        wrong.hash = layers[1].hash.clone();
        assert_eq!(avatar_layer_png(&wrong), None);
        assert_ne!(layers[0].image_key(), layers[0].hash);
        assert_eq!(layers[1].image_key(), layers[1].hash);
    }
}
