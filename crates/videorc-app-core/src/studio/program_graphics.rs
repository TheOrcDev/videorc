//! Plan 249 S9/S15 on plan 260 S1.8: the graphics a managed show's Program
//! preview draws over its picture (P391; `show-stage.tsx` ProgramGraphics).
//! With the backend holding the host seat there is no renderer room client
//! to hand the Studio its preview (`use-talk-show-room.ts` sets
//! `preview: null` then), so the app reads what the room sends itself:
//! `cloud.graphics.snapshot` (`{signature, content}`, the same answer the
//! renderer polled), narrowed as the room narrows it (`roomGraphicsContent`)
//! and as its local preview took it (`graphicsLayers` of the horizontal lane,
//! stream first). Pure: the GPUI side polls, decodes and draws.
//!
//! Each layer is a pre-rendered PNG placed by fractions of the canvas, with
//! an opacity and, for banners, a 200 ms ease-out fade
//! (`shared/cloud-graphics.ts`).

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::captions::decode_base64;

/// `cloud.graphics.snapshot`.
pub const GRAPHICS_SNAPSHOT: &str = "cloud.graphics.snapshot";
/// The renderer's poll: every 500 ms while the room is open.
pub const GRAPHICS_POLL_MS: u64 = 500;
/// `GRAPHICS_MAX_LAYERS`: four banners, caption, curated chat, highlight.
pub const GRAPHICS_MAX_LAYERS: usize = 7;
/// `GRAPHICS_ASSET_BYTES`: one picture's PNG.
pub const GRAPHICS_ASSET_BYTES: usize = 1024 * 1024;
/// "Graphics preview failed" (`show-stage.tsx`).
pub const GRAPHICS_PREVIEW_FAILED: &str = "Graphics preview failed";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GraphicsKind {
    Banner,
    Caption,
    Chat,
    Highlight,
}

impl GraphicsKind {
    /// The native order: banner and chat below the avatar, the highlight
    /// above it (`createGraphicsView`'s slots; the caption sits with them).
    pub fn slot(self) -> u8 {
        match self {
            Self::Banner => 0,
            Self::Caption => 1,
            Self::Chat => 2,
            Self::Highlight => 3,
        }
    }
}

/// A rect in fractions of the canvas (`AvatarRect`).
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct FractionRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl FractionRect {
    /// `avatarRect`: finite, inside the canvas, with a size.
    pub fn valid(&self) -> bool {
        [self.x, self.y, self.w, self.h]
            .iter()
            .all(|n| n.is_finite())
            && self.x >= 0.
            && self.y >= 0.
            && self.w > 0.
            && self.h > 0.
            && self.x + self.w <= 1.00001
            && self.y + self.h <= 1.00001
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GraphicsAsset {
    /// Base64 PNG; absent when answered by reference (never asked for here).
    #[serde(default)]
    pub png: Option<String>,
    pub hash: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Fade {
    pub at: f64,
    pub from: f64,
    pub to: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct OutputRects {
    pub stream: FractionRect,
    pub recording: FractionRect,
}

/// One layer of a lane in `GraphicsContent`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentLayer {
    pub id: String,
    pub kind: GraphicsKind,
    pub rect: FractionRect,
    pub asset: GraphicsAsset,
    pub opacity: f64,
    #[serde(default)]
    pub fade: Option<Fade>,
    #[serde(default)]
    pub expires_at: Option<f64>,
    #[serde(default)]
    pub stream: bool,
    #[serde(default)]
    pub recording: bool,
    #[serde(default)]
    pub output_rects: Option<OutputRects>,
}

/// `GraphicsContent`: the two lanes the room sends.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GraphicsContent {
    pub h: Vec<ContentLayer>,
    pub v: Vec<ContentLayer>,
}

/// The snapshot answer: the content's signature, and the content when it
/// changed since `known` (`null` when it did not).
#[derive(Debug, Clone, PartialEq)]
pub enum SnapshotAnswer {
    Unchanged {
        signature: String,
    },
    Content {
        signature: String,
        content: Option<GraphicsContent>,
    },
}

/// `cloud.graphics.snapshot`'s params. No `held`: every picture comes whole,
/// so nothing depends on what this side kept.
pub fn snapshot_params(show_id: &str, known: Option<&str>) -> Value {
    match known {
        Some(known) => json!({ "showId": show_id, "known": known }),
        None => json!({ "showId": show_id }),
    }
}

/// Reads an answer. `None` is a broken answer (the preview failed).
pub fn read_snapshot_answer(answer: &Value, known: Option<&str>) -> Option<SnapshotAnswer> {
    let signature = answer.get("signature")?.as_str()?.to_string();
    match answer.get("content") {
        None | Some(Value::Null) if known == Some(signature.as_str()) => {
            Some(SnapshotAnswer::Unchanged { signature })
        }
        None | Some(Value::Null) => Some(SnapshotAnswer::Content {
            signature,
            content: None,
        }),
        Some(content) => Some(SnapshotAnswer::Content {
            signature,
            content: Some(serde_json::from_value(content.clone()).ok()?),
        }),
    }
}

/// `roomGraphicsContent`: with the room's Graphics switch on, everything;
/// off, only what its own controls already put on the stream (captions and
/// the comment card).
pub fn room_graphics_content(
    content: Option<&GraphicsContent>,
    graphics_enabled: bool,
) -> Option<GraphicsContent> {
    let content = content?;
    if graphics_enabled {
        return Some(content.clone());
    }
    let own = |layers: &[ContentLayer]| -> Vec<ContentLayer> {
        layers
            .iter()
            .filter(|layer| matches!(layer.kind, GraphicsKind::Caption | GraphicsKind::Highlight))
            .cloned()
            .collect()
    };
    let (h, v) = (own(&content.h), own(&content.v));
    (!h.is_empty() || !v.is_empty()).then_some(GraphicsContent { h, v })
}

/// A layer as the Program preview draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewLayer {
    pub id: String,
    pub kind: GraphicsKind,
    pub rect: FractionRect,
    pub hash: String,
    pub width: u32,
    pub height: u32,
    pub png: String,
    pub opacity: f64,
    pub fade: Option<Fade>,
    pub expires_at: Option<f64>,
}

/// The local preview's layers (`#makePreview`): the horizontal lane, for the
/// stream when any layer goes there, else the recording, each at its
/// output's rect. `Err` when the content breaks a rule the program page
/// holds it to (the preview then says it failed).
pub fn preview_layers(content: Option<&GraphicsContent>) -> Result<Vec<PreviewLayer>, String> {
    let Some(content) = content else {
        return Ok(Vec::new());
    };
    let stream = content.h.iter().any(|layer| layer.stream);
    let mut layers: Vec<PreviewLayer> = Vec::new();
    for layer in content.h.iter().filter(|layer| {
        if stream {
            layer.stream
        } else {
            layer.recording
        }
    }) {
        let rect = layer
            .output_rects
            .map(|rects| {
                if stream {
                    rects.stream
                } else {
                    rects.recording
                }
            })
            .unwrap_or(layer.rect);
        let valid_id = !layer.id.is_empty()
            && layer.id.len() <= 100
            && layer
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'));
        let valid_hash = layer.asset.hash.len() == 64
            && layer
                .asset
                .hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        let png = layer.asset.png.clone().unwrap_or_default();
        if !valid_id
            || layers.iter().any(|seen| seen.id == layer.id)
            || !rect.valid()
            || !(0.0..=1.0).contains(&layer.opacity)
            || !valid_hash
            || png.is_empty()
            || png.len() > GRAPHICS_ASSET_BYTES * 4 / 3 + 4
            || (layer.fade.is_some() && layer.kind != GraphicsKind::Banner)
            || (layer.kind != GraphicsKind::Banner
                && layers.iter().any(|seen| seen.kind == layer.kind))
        {
            return Err(format!(
                "graphics layer {:?} is not one the page takes",
                layer.id
            ));
        }
        layers.push(PreviewLayer {
            id: layer.id.clone(),
            kind: layer.kind,
            rect,
            hash: layer.asset.hash.clone(),
            width: layer.asset.width,
            height: layer.asset.height,
            png,
            opacity: layer.opacity,
            fade: layer.fade,
            expires_at: layer.expires_at,
        });
    }
    if layers.len() > GRAPHICS_MAX_LAYERS
        || layers
            .iter()
            .filter(|layer| layer.kind == GraphicsKind::Banner)
            .count()
            > 4
    {
        return Err("more graphics layers than the page takes".into());
    }
    // Drawn in the native order; banners keep their own order.
    layers.sort_by_key(|layer| layer.kind.slot());
    Ok(layers)
}

/// `graphicsOpacity`: gone once expired; a banner's fade eases out over
/// 200 ms (cubic), from absolute time so a late joiner never replays it.
pub fn graphics_opacity(layer: &PreviewLayer, now_ms: f64) -> f64 {
    if layer.expires_at.is_some_and(|at| at <= now_ms) {
        return 0.;
    }
    let Some(fade) = layer.fade else {
        return layer.opacity;
    };
    let t = ((now_ms - fade.at) / 200.).clamp(0., 1.);
    layer.opacity * (fade.from + (fade.to - fade.from) * (1. - (1. - t).powi(3)))
}

/// Whether any layer is still fading (the preview redraws every frame only
/// then). Bounding both ends guards against a backward wall-clock jump keeping
/// `request_animation_frame()` spinning (plan 261 S1).
pub fn fading(layers: &[PreviewLayer], now_ms: f64) -> bool {
    layers.iter().any(|layer| {
        layer
            .fade
            .is_some_and(|fade| now_ms >= fade.at && now_ms < fade.at + 200.)
    })
}

/// When the next drawn layer expires: the one redraw a layer's end needs.
/// `None` when no layer expires after `now_ms`.
pub fn next_expiry(layers: &[PreviewLayer], now_ms: f64) -> Option<f64> {
    layers
        .iter()
        .filter_map(|layer| layer.expires_at)
        .filter(|at| *at > now_ms)
        .min_by(f64::total_cmp)
}

/// The longest the expiry timer waits: a far-off `expiresAt` (a fixture's
/// 9e12, a gallery seed's 9e15) would overflow the platform timer's
/// nanoseconds; the timer fires at this bound and waits again for the same
/// expiry, once an hour.
pub const EXPIRY_WAIT_MAX: Duration = Duration::from_secs(3600);

/// How long to wait from `now_ms` for an expiry at `at_ms`: never less
/// than nothing, never more than [`EXPIRY_WAIT_MAX`].
pub fn expiry_wait(at_ms: f64, now_ms: f64) -> Duration {
    let ms = (at_ms - now_ms).ceil();
    if ms.is_nan() || ms <= 0. {
        return Duration::ZERO;
    }
    Duration::from_millis(ms.min(EXPIRY_WAIT_MAX.as_millis() as f64) as u64)
}

/// A layer's PNG bytes, checked against its stated size's limit. The caller
/// decodes and compares the decoded size to `width`×`height`.
pub fn layer_png(layer: &PreviewLayer) -> Option<Vec<u8>> {
    let bytes = decode_base64(&layer.png)?;
    (bytes.len() <= GRAPHICS_ASSET_BYTES && bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
        .then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    // A 1×1 PNG.
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    fn layer(id: &str, kind: &str, stream: bool) -> Value {
        json!({
            "id": id, "kind": kind,
            "rect": { "x": 0.1, "y": 0.8, "w": 0.3, "h": 0.1 },
            "asset": { "png": PNG, "hash": HASH, "width": 1, "height": 1 },
            "opacity": 1, "fade": null,
            "expiresAt": if kind == "caption" || kind == "highlight" { json!(9e12) } else { json!(null) },
            "stream": stream, "recording": true
        })
    }

    fn content(layers: Vec<Value>) -> GraphicsContent {
        serde_json::from_value(json!({ "h": layers, "v": [], "unsupported": [] })).unwrap()
    }

    #[test]
    fn an_unchanged_answer_keeps_what_is_drawn() {
        let answer = json!({ "signature": "s1", "content": null });
        assert_eq!(
            read_snapshot_answer(&answer, Some("s1")),
            Some(SnapshotAnswer::Unchanged {
                signature: "s1".into()
            })
        );
        // Null content for a new signature: nothing to draw.
        assert_eq!(
            read_snapshot_answer(&answer, None),
            Some(SnapshotAnswer::Content {
                signature: "s1".into(),
                content: None
            })
        );
        assert_eq!(
            read_snapshot_answer(&json!({ "content": null }), None),
            None
        );
        assert_eq!(
            snapshot_params("sh", Some("s1")),
            json!({ "showId": "sh", "known": "s1" })
        );
        assert_eq!(snapshot_params("sh", None), json!({ "showId": "sh" }));
    }

    #[test]
    fn with_the_switch_off_only_captions_and_the_card_go_on() {
        let all = content(vec![
            layer("banner:1", "banner", true),
            layer("caption", "caption", true),
            layer("chat", "chat", true),
            layer("highlight", "highlight", true),
        ]);
        assert_eq!(room_graphics_content(Some(&all), true), Some(all.clone()));
        let off = room_graphics_content(Some(&all), false).unwrap();
        let kinds: Vec<_> = off.h.iter().map(|layer| layer.kind).collect();
        assert_eq!(kinds, [GraphicsKind::Caption, GraphicsKind::Highlight]);
        let banners_only = content(vec![layer("banner:1", "banner", true)]);
        assert_eq!(room_graphics_content(Some(&banners_only), false), None);
        assert_eq!(room_graphics_content(None, true), None);
    }

    #[test]
    fn the_preview_takes_the_stream_lane_in_the_native_order() {
        let mut highlight = layer("highlight", "highlight", true);
        highlight["outputRects"] = json!({
            "stream": { "x": 0.5, "y": 0.5, "w": 0.2, "h": 0.2 },
            "recording": { "x": 0.0, "y": 0.0, "w": 0.2, "h": 0.2 }
        });
        let all = content(vec![
            highlight,
            layer("chat", "chat", true),
            layer("banner:2", "banner", false),
            layer("banner:1", "banner", true),
        ]);
        let layers = preview_layers(Some(&all)).unwrap();
        let ids: Vec<_> = layers.iter().map(|layer| layer.id.as_str()).collect();
        // banner:2 goes only to the recording: not the stream preview.
        assert_eq!(ids, ["banner:1", "chat", "highlight"]);
        assert_eq!(layers[2].rect.x, 0.5);
        // Nothing on the stream: the recording lane.
        let recording = content(vec![layer("banner:2", "banner", false)]);
        assert_eq!(preview_layers(Some(&recording)).unwrap().len(), 1);
        assert!(preview_layers(None).unwrap().is_empty());
    }

    #[test]
    fn content_the_page_would_refuse_fails_the_preview() {
        let twice = content(vec![
            layer("chat", "chat", true),
            layer("chat2", "chat", true),
        ]);
        assert!(preview_layers(Some(&twice)).is_err());
        let mut outside = layer("banner:1", "banner", true);
        outside["rect"] = json!({ "x": 0.9, "y": 0.0, "w": 0.3, "h": 0.1 });
        assert!(preview_layers(Some(&content(vec![outside]))).is_err());
        let mut faded_chat = layer("chat", "chat", true);
        faded_chat["fade"] = json!({ "at": 1.0, "from": 0.0, "to": 1.0 });
        assert!(preview_layers(Some(&content(vec![faded_chat]))).is_err());
        let five: Vec<Value> = (0..5)
            .map(|i| layer(&format!("banner:{i}"), "banner", true))
            .collect();
        assert!(preview_layers(Some(&content(five))).is_err());
    }

    #[test]
    fn a_banner_fades_in_over_200_ms_and_an_expired_layer_is_gone() {
        let mut banner = preview_layers(Some(&content(vec![layer("banner:1", "banner", true)])))
            .unwrap()
            .remove(0);
        assert_eq!(graphics_opacity(&banner, 0.), 1.);
        banner.fade = Some(Fade {
            at: 1000.,
            from: 0.,
            to: 1.,
        });
        assert_eq!(graphics_opacity(&banner, 1000.), 0.);
        assert!((graphics_opacity(&banner, 1100.) - 0.875).abs() < 1e-9);
        assert_eq!(graphics_opacity(&banner, 1200.), 1.);
        assert!(!fading(std::slice::from_ref(&banner), 999.));
        assert!(fading(std::slice::from_ref(&banner), 1000.));
        assert!(fading(std::slice::from_ref(&banner), 1100.));
        assert!(!fading(std::slice::from_ref(&banner), 1300.));
        banner.expires_at = Some(2000.);
        assert_eq!(graphics_opacity(&banner, 2000.), 0.);
    }

    #[test]
    fn the_next_redraw_is_at_the_first_expiry_still_ahead() {
        let mut layers = preview_layers(Some(&content(vec![
            layer("banner:1", "banner", true),
            layer("caption", "caption", true),
            layer("highlight", "highlight", true),
        ])))
        .unwrap();
        // The banner never expires; the caption and the card at 9e12.
        assert_eq!(next_expiry(&layers, 0.), Some(9e12));
        layers[1].expires_at = Some(5000.);
        layers[2].expires_at = Some(3000.);
        assert_eq!(next_expiry(&layers, 1000.), Some(3000.));
        // An expiry already past needs no redraw.
        assert_eq!(next_expiry(&layers, 3000.), Some(5000.));
        assert_eq!(next_expiry(&layers, 5000.), None);
        assert_eq!(next_expiry(&[], 0.), None);
    }

    #[test]
    fn the_expiry_wait_is_clamped_to_an_hour() {
        assert_eq!(expiry_wait(1500., 1000.), Duration::from_millis(500));
        assert_eq!(expiry_wait(1000.4, 1000.), Duration::from_millis(1));
        // Far-off expiries the fixtures and the gallery seed use.
        assert_eq!(expiry_wait(9e12, 0.), EXPIRY_WAIT_MAX);
        assert_eq!(expiry_wait(9e15, 1.7e12), EXPIRY_WAIT_MAX);
        assert_eq!(expiry_wait(f64::INFINITY, 0.), EXPIRY_WAIT_MAX);
        // Already past, or not a number: at once.
        assert_eq!(expiry_wait(1000., 2000.), Duration::ZERO);
        assert_eq!(expiry_wait(f64::NAN, 0.), Duration::ZERO);
    }

    #[test]
    fn a_layers_png_is_read_only_when_it_is_one() {
        let banner = preview_layers(Some(&content(vec![layer("banner:1", "banner", true)])))
            .unwrap()
            .remove(0);
        assert!(layer_png(&banner).is_some_and(|bytes| bytes.starts_with(b"\x89PNG")));
        let mut not_png = banner.clone();
        not_png.png = "aGVsbG8=".into();
        assert_eq!(layer_png(&not_png), None);
    }
}
