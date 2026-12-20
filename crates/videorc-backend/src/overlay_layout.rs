//! Overlay layout (plan 164, Phase B): where the comment-highlight card, the
//! caption bar and the Buddy sit on each output orientation, and which outputs
//! (stream, recording) carry them.
//!
//! Backend-owned, stored under one `app_settings` row (`overlayLayout`) and
//! served through `overlays.layout.get` / `overlays.layout.set`. Placement is
//! a normalized rect per orientation in canvas units (0..1); the renderer
//! rasterizes each overlay to the rect's width and the compositor blits the
//! bitmap inside the rect (see `overlay_blit_layout`).

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::comment_highlight::CommentHighlightAnchor;
use crate::state::AppState;
use crate::storage::Database;

// Plan 260 S1.1: these wire types live in `videorc-protocol` now.
pub use videorc_protocol::overlay_layout::{
    OVERLAY_RECT_MIN_SIZE, OverlayHorizontalGravity, OverlayItem, OverlayOrientation, OverlayRect,
    RECT_EPSILON,
};

pub const OVERLAY_LAYOUT_KEY: &str = "overlayLayout";
/// Sibling row recording one-time migrations into the layout, so a wire
/// shape with `allowUnknown: false` never carries bookkeeping.
const OVERLAY_LAYOUT_MIGRATION_KEY: &str = "overlayLayoutMigration";

/// Landscape side margin: 4% of the canvas height, expressed against a 16:9
/// width (43 px of 1920 at 1080p, the pre-plan-164 corner margin). The
/// margins are shared with the banner default places (plan 186, `banners.rs`).
pub(crate) const LANDSCAPE_SIDE_MARGIN: f64 = 0.04 * 9.0 / 16.0;
pub(crate) const LANDSCAPE_EDGE_MARGIN: f64 = 0.04;
/// Portrait side margin: 4% of the canvas height against a 9:16 width (77 px
/// of 1080 on a 1080x1920 leg).
pub(crate) const PORTRAIT_SIDE_MARGIN: f64 = 0.04 * 16.0 / 9.0;
/// Portrait platform safe area (plan 077): 8% top, 22% bottom.
pub(crate) const PORTRAIT_TOP_MARGIN: f64 = 0.08;
pub(crate) const PORTRAIT_BOTTOM_MARGIN: f64 = 0.22;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayItemLayout {
    pub horizontal: OverlayRect,
    pub vertical: OverlayRect,
    pub show_on_stream: bool,
    pub show_in_recording: bool,
}

/// The placeable overlay items. `buddy` is carried from Phase B on so the leg
/// plan and the canvas already know it; Phase C adds its slot. `chat` (plan
/// 215 G, D5) is the chat box: it came after the row was first saved, so it
/// takes its default when a stored layout lacks it. A layout saved before
/// this field loads with its highlight, captions and Buddy placement intact;
/// `load_overlay_layout` must never fall back to defaults because of it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OverlayLayout {
    pub highlight: OverlayItemLayout,
    pub captions: OverlayItemLayout,
    pub buddy: OverlayItemLayout,
    #[serde(default = "default_chat_layout")]
    pub chat: OverlayItemLayout,
}

/// The snap presets the Stream Manager menu and the Scene inspector write:
/// the four corners plus the centred bottom bar position captions use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverlaySnap {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    BottomCenter,
    TopCenter,
}

impl From<CommentHighlightAnchor> for OverlaySnap {
    fn from(anchor: CommentHighlightAnchor) -> Self {
        match anchor {
            CommentHighlightAnchor::TopLeft => OverlaySnap::TopLeft,
            CommentHighlightAnchor::TopRight => OverlaySnap::TopRight,
            CommentHighlightAnchor::BottomLeft => OverlaySnap::BottomLeft,
            CommentHighlightAnchor::BottomRight => OverlaySnap::BottomRight,
        }
    }
}

/// Default size `(w, h)` of an item on an orientation, in canvas units. The
/// highlight and caption widths are the rasterizers' width fractions
/// (`lib/comment-highlight.ts`, `lib/caption-overlay.ts`); their heights bound
/// a content-driven bitmap. The Buddy is a square in pixels. The chat box
/// (plan 215 G) is a column five rows tall: 30% of a landscape width, 80% of
/// a portrait one, the renderer wrapping each row to the rect's width
/// (`lib/chat-overlay.ts`).
pub fn overlay_default_size(item: OverlayItem, orientation: OverlayOrientation) -> (f64, f64) {
    match (item, orientation) {
        (OverlayItem::Highlight, OverlayOrientation::Horizontal) => (0.60, 0.26),
        (OverlayItem::Highlight, OverlayOrientation::Vertical) => (0.78, 0.20),
        (OverlayItem::Captions, OverlayOrientation::Horizontal) => (0.92, 0.16),
        (OverlayItem::Captions, OverlayOrientation::Vertical) => (0.76, 0.14),
        (OverlayItem::Buddy, OverlayOrientation::Horizontal) => (0.18, 0.18 * 16.0 / 9.0),
        (OverlayItem::Buddy, OverlayOrientation::Vertical) => (0.32, 0.32 * 9.0 / 16.0),
        (OverlayItem::Chat, OverlayOrientation::Horizontal) => (0.30, 0.44),
        (OverlayItem::Chat, OverlayOrientation::Vertical) => (0.80, 0.30),
    }
}

/// The snap the chat box takes when a push carries no rect and when a stored
/// layout predates it: the top-left corner, off the highlight's bottom-left,
/// the captions' bottom bar, the Buddy's bottom-right and the usual top-right
/// camera bubble.
pub const CHAT_DEFAULT_SNAP: OverlaySnap = OverlaySnap::TopLeft;

/// `OverlayLayout::default().chat`, and what a stored layout from before
/// plan 215 G loads with: the box in its corner, off for both outputs (D5:
/// it shows viewers' names, so the streamer turns it on).
fn default_chat_layout() -> OverlayItemLayout {
    snapped_item(OverlayItem::Chat, CHAT_DEFAULT_SNAP, false, false)
}

/// The rect a snap preset produces for an item on an orientation: the
/// item's default size against the orientation's margins (landscape 4% edges;
/// portrait the platform safe area and a 4%-of-height side margin).
pub fn overlay_snap_rect(
    item: OverlayItem,
    orientation: OverlayOrientation,
    snap: OverlaySnap,
) -> OverlayRect {
    let (w, h) = overlay_default_size(item, orientation);
    let (side, top, bottom) = match orientation {
        OverlayOrientation::Horizontal => (
            LANDSCAPE_SIDE_MARGIN,
            LANDSCAPE_EDGE_MARGIN,
            LANDSCAPE_EDGE_MARGIN,
        ),
        OverlayOrientation::Vertical => (
            PORTRAIT_SIDE_MARGIN,
            PORTRAIT_TOP_MARGIN,
            PORTRAIT_BOTTOM_MARGIN,
        ),
    };
    let x = match snap {
        OverlaySnap::TopLeft | OverlaySnap::BottomLeft => side,
        OverlaySnap::TopRight | OverlaySnap::BottomRight => 1.0 - side - w,
        OverlaySnap::BottomCenter | OverlaySnap::TopCenter => (1.0 - w) / 2.0,
    };
    let y = match snap {
        OverlaySnap::TopLeft | OverlaySnap::TopRight | OverlaySnap::TopCenter => top,
        OverlaySnap::BottomLeft | OverlaySnap::BottomRight | OverlaySnap::BottomCenter => {
            1.0 - bottom - h
        }
    };
    OverlayRect::new(round6(x.max(0.0)), round6(y.max(0.0)), round6(w), round6(h))
}

/// The canvas safe area an overlay stays inside on an orientation, as
/// `(side, top, bottom)` margins in canvas units (the snaps' margins).
pub(crate) fn overlay_safe_margins(orientation: OverlayOrientation) -> (f64, f64, f64) {
    match orientation {
        OverlayOrientation::Horizontal => (
            LANDSCAPE_SIDE_MARGIN,
            LANDSCAPE_EDGE_MARGIN,
            LANDSCAPE_EDGE_MARGIN,
        ),
        OverlayOrientation::Vertical => (
            PORTRAIT_SIDE_MARGIN,
            PORTRAIT_TOP_MARGIN,
            PORTRAIT_BOTTOM_MARGIN,
        ),
    }
}

/// Where a highlight card at a size may draw: its rect and how tall it may
/// grow, in canvas units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HighlightCardBounds {
    /// The placed rect, its width scaled by the size inside the safe area.
    /// The card wraps to this width and the compositor blits into it.
    pub rect: OverlayRect,
    /// The tallest the card may be: from the rect's anchored edge (its
    /// bottom when it hugs the bottom, else its top) to the far safe margin.
    pub max_height: f64,
}

/// The card's room at a size (owner fix list, 2026-12-17): the placed rect's
/// width times `scale`, kept on the edge it hugs (its gravity never changes,
/// so the compositor still anchors it to the same corner) and inside the
/// canvas safe area. A rect the streamer placed outside the margins keeps
/// its own edges; the width never shrinks below the placed one. The height is
/// left as placed; `max_height` bounds the card instead.
pub fn highlight_card_bounds(
    rect: OverlayRect,
    orientation: OverlayOrientation,
    scale: f64,
) -> HighlightCardBounds {
    use videorc_protocol::overlay_layout::CENTER_GRAVITY_BAND;
    // Off the gravity band's edge, so rounding never moves the centre into it.
    const BAND_CLEARANCE: f64 = 0.001;
    let (side, top, bottom) = overlay_safe_margins(orientation);
    let scale = if scale.is_finite() {
        scale.max(1.0)
    } else {
        1.0
    };
    let left_edge = side.min(rect.x);
    let right = rect.x + rect.w;
    let right_edge = (1.0 - side).max(right);
    let wanted = rect.w * scale;
    let (x, w) = match rect.horizontal_gravity() {
        OverlayHorizontalGravity::Left => {
            let gravity_room = 2.0 * (0.5 - CENTER_GRAVITY_BAND - BAND_CLEARANCE - rect.x);
            let w = wanted.min((right_edge - rect.x).min(gravity_room).max(rect.w));
            (rect.x, w)
        }
        OverlayHorizontalGravity::Right => {
            let gravity_room = 2.0 * (right - 0.5 - CENTER_GRAVITY_BAND - BAND_CLEARANCE);
            let w = wanted.min((right - left_edge).min(gravity_room).max(rect.w));
            (right - w, w)
        }
        OverlayHorizontalGravity::Center => {
            let center = rect.x + rect.w / 2.0;
            let room = 2.0 * (center - left_edge).min(right_edge - center);
            let w = wanted.min(room.max(rect.w));
            (center - w / 2.0, w)
        }
    };
    let max_height = if rect.bottom_gravity() {
        rect.y + rect.h - top.min(rect.y)
    } else {
        (1.0 - bottom).max(rect.y + rect.h) - rect.y
    };
    HighlightCardBounds {
        rect: OverlayRect::new(round6(x), rect.y, round6(w), rect.h),
        max_height: max_height.max(rect.h),
    }
}

pub(crate) fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

fn snapped_item(
    item: OverlayItem,
    snap: OverlaySnap,
    show_on_stream: bool,
    show_in_recording: bool,
) -> OverlayItemLayout {
    OverlayItemLayout {
        horizontal: overlay_snap_rect(item, OverlayOrientation::Horizontal, snap),
        vertical: overlay_snap_rect(item, OverlayOrientation::Vertical, snap),
        show_on_stream,
        show_in_recording,
    }
}

impl Default for OverlayLayout {
    /// Highlight: the pre-plan-164 default corner (bottom left), on both
    /// outputs. Captions: the bottom bar; their switches stay off and are
    /// never read (Live captions alone puts captions on the stream, owner
    /// 2026-11-20; the layout only places the bar). Buddy: bottom right, off for both
    /// outputs (opt-in: the streamer turns it on per output). Chat: top left,
    /// off for both outputs (plan 215 D5).
    fn default() -> Self {
        Self {
            highlight: snapped_item(
                OverlayItem::Highlight,
                OverlaySnap::from(CommentHighlightAnchor::default()),
                true,
                true,
            ),
            captions: snapped_item(
                OverlayItem::Captions,
                OverlaySnap::BottomCenter,
                false,
                false,
            ),
            buddy: snapped_item(OverlayItem::Buddy, OverlaySnap::BottomRight, false, false),
            chat: default_chat_layout(),
        }
    }
}

impl OverlayLayout {
    pub fn item(&self, item: OverlayItem) -> &OverlayItemLayout {
        match item {
            OverlayItem::Highlight => &self.highlight,
            OverlayItem::Captions => &self.captions,
            OverlayItem::Buddy => &self.buddy,
            OverlayItem::Chat => &self.chat,
        }
    }

    pub fn validate(&self) -> Result<()> {
        for item in OverlayItem::ALL {
            let layout = self.item(item);
            layout
                .horizontal
                .validate(item, OverlayOrientation::Horizontal)?;
            layout
                .vertical
                .validate(item, OverlayOrientation::Vertical)?;
        }
        Ok(())
    }
}

// --- Blit layout -------------------------------------------------------------

/// Where an overlay bitmap lands on a canvas: the single layout oracle shared
/// by the CPU blit, the Metal source placement and the Windows D3D11 layer
/// transform. Returns `(source_left, dest_left, dest_top, draw_width)`.
///
/// The bitmap keeps its pixel size: wider than the rect (or the canvas) it is
/// centre-cropped to fit, narrower it hugs the rect edge its gravity picks
/// (`horizontal_gravity`, `bottom_gravity`). `safe_inset` pushes a yielding
/// overlay further inside its rect (the caption bar stepping above a card).
pub fn overlay_blit_layout(
    overlay_width: usize,
    overlay_height: usize,
    canvas_width: usize,
    canvas_height: usize,
    rect: OverlayRect,
    safe_inset: usize,
) -> (usize, usize, usize, usize) {
    let canvas_width = canvas_width.max(1);
    let canvas_height = canvas_height.max(1);
    let (left, top, right, bottom) = rect.pixels(canvas_width, canvas_height);
    let rect_width = (right - left).max(1);
    let draw_width = overlay_width.min(rect_width).min(canvas_width).max(1);
    let draw_height = overlay_height.min(canvas_height).max(1);
    let source_left = overlay_width.saturating_sub(draw_width) / 2;
    let max_dest_left = canvas_width - draw_width;
    let dest_left = match rect.horizontal_gravity() {
        OverlayHorizontalGravity::Left => left,
        OverlayHorizontalGravity::Center => left + (rect_width.saturating_sub(draw_width)) / 2,
        OverlayHorizontalGravity::Right => right.saturating_sub(draw_width),
    }
    .min(max_dest_left);
    let max_dest_top = canvas_height - draw_height;
    let dest_top = if rect.bottom_gravity() {
        bottom
            .saturating_sub(draw_height)
            .saturating_sub(safe_inset)
            .min(max_dest_top)
    } else {
        top.saturating_add(safe_inset).min(max_dest_top)
    };
    (source_left, dest_left, dest_top, draw_width)
}

// --- Leg plan (plan 164, D12) ------------------------------------------------

/// What a session's auxiliary compositor leg carries, as far as overlays are
/// concerned. One leg plan serves captions, the highlight card and the Buddy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayAuxLeg {
    /// One leg: the primary carries every output.
    None,
    /// A split horizontal stream leg beside a clean recording.
    Stream,
    /// The dual-orientation vertical leg. Horizontal viewers ride the primary
    /// leg with the recording, so the primary burns for the stream too.
    VerticalSimulcast,
}

/// Per-leg plan for one overlay item. `needs_split` says the two switches
/// disagree on a shared record+stream leg: honouring both needs a separate
/// stream leg (captions force it; highlight and Buddy fall back to both).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OverlayLegPlan {
    pub primary: bool,
    pub aux: bool,
    pub needs_split: bool,
}

impl OverlayLegPlan {
    pub const NONE: Self = Self {
        primary: false,
        aux: false,
        needs_split: false,
    };

    /// The D13 fallback for a session that cannot split: whatever either
    /// switch wanted lands on the one shared leg.
    pub fn shared_leg_fallback(self) -> Self {
        Self {
            primary: self.primary || self.aux,
            aux: false,
            needs_split: false,
        }
    }

    pub fn burns_anywhere(self) -> bool {
        self.primary || self.aux
    }
}

/// The one leg plan for every overlay item (D12). Pure; the exhaustive table
/// is the unit test below.
///
/// | session            | aux leg           | primary                    | aux           | needs_split |
/// |--------------------|-------------------|----------------------------|---------------|-------------|
/// | idle               | any               | false                      | false         | false       |
/// | record only        | any               | in_recording               | false         | false       |
/// | stream only        | None / Stream     | on_stream                  | false         | false       |
/// | stream only        | VerticalSimulcast | on_stream                  | on_stream     | false       |
/// | record + stream    | None, agree       | on_stream (== in_recording)| false         | false       |
/// | record + stream    | None, disagree    | in_recording               | on_stream     | true        |
/// | record + stream    | Stream            | in_recording               | on_stream     | false       |
/// | record + stream    | VerticalSimulcast | in_recording OR on_stream  | on_stream     | false       |
pub fn overlay_leg_plan(
    record_enabled: bool,
    stream_enabled: bool,
    aux_leg: OverlayAuxLeg,
    show_on_stream: bool,
    show_in_recording: bool,
) -> OverlayLegPlan {
    match (record_enabled, stream_enabled) {
        (false, false) => OverlayLegPlan::NONE,
        (true, false) => OverlayLegPlan {
            primary: show_in_recording,
            aux: false,
            needs_split: false,
        },
        (false, true) => OverlayLegPlan {
            primary: show_on_stream,
            aux: aux_leg == OverlayAuxLeg::VerticalSimulcast && show_on_stream,
            needs_split: false,
        },
        (true, true) => match aux_leg {
            OverlayAuxLeg::None if show_on_stream == show_in_recording => OverlayLegPlan {
                primary: show_on_stream,
                aux: false,
                needs_split: false,
            },
            OverlayAuxLeg::None => OverlayLegPlan {
                primary: show_in_recording,
                aux: show_on_stream,
                needs_split: true,
            },
            OverlayAuxLeg::Stream => OverlayLegPlan {
                primary: show_in_recording,
                aux: show_on_stream,
                needs_split: false,
            },
            OverlayAuxLeg::VerticalSimulcast => OverlayLegPlan {
                primary: show_in_recording || show_on_stream,
                aux: show_on_stream,
                needs_split: false,
            },
        },
    }
}

/// The session shape the leg plan and the start notices are computed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlaySessionShape {
    pub record_enabled: bool,
    pub stream_enabled: bool,
    /// The auxiliary leg the session actually runs (decided by the encoder
    /// topology, never by an overlay).
    pub aux_leg: OverlayAuxLeg,
}

/// Per-item plans for the session, with the D13 fallbacks already applied:
/// an item whose switches disagree on a shared leg burns on that leg
/// (`highlight`, `buddy`, `chat`). Captions keep their own path
/// (`captions::caption_overlay_leg_plan_with_vertical_leg`), so the plan here
/// is what the compositor flags are built from for the other three items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlaySessionPlans {
    pub highlight: OverlayLegPlan,
    pub buddy: OverlayLegPlan,
    /// The chat box (plan 215 G): the same leg plan as the highlight card.
    pub chat: OverlayLegPlan,
}

impl OverlaySessionPlans {
    #[cfg(test)]
    pub fn plan(&self, item: OverlayItem) -> Option<OverlayLegPlan> {
        match item {
            OverlayItem::Highlight => Some(self.highlight),
            OverlayItem::Buddy => Some(self.buddy),
            OverlayItem::Chat => Some(self.chat),
            OverlayItem::Captions => None,
        }
    }
}

fn resolved_item_plan(shape: OverlaySessionShape, item: &OverlayItemLayout) -> OverlayLegPlan {
    let plan = overlay_leg_plan(
        shape.record_enabled,
        shape.stream_enabled,
        shape.aux_leg,
        item.show_on_stream,
        item.show_in_recording,
    );
    if plan.needs_split {
        plan.shared_leg_fallback()
    } else {
        plan
    }
}

pub fn overlay_session_plans(
    shape: OverlaySessionShape,
    layout: &OverlayLayout,
) -> OverlaySessionPlans {
    OverlaySessionPlans {
        highlight: resolved_item_plan(shape, &layout.highlight),
        buddy: resolved_item_plan(shape, &layout.buddy),
        chat: resolved_item_plan(shape, &layout.chat),
    }
}

/// The items whose two layout switches decide where they show. Not the
/// captions: Live captions and its outputs (`burnTarget`, the Captions tab)
/// alone put them on the stream (owner, 2026-11-20), and their leg plan is
/// `caption_leg_plan`'s; the layout only places the bar, and the captions
/// item's saved switches are never read.
pub const OVERLAY_SWITCHED_ITEMS: [OverlayItem; 3] = [
    OverlayItem::Highlight,
    OverlayItem::Buddy,
    OverlayItem::Chat,
];

/// True when any item would need a separate stream leg to honour both of its
/// switches (`force_same_profile_split` is raised for every item, not only
/// captions; S-B2.2). Captions raise their own through the caption leg plan.
pub fn overlay_layout_needs_split(shape: OverlaySessionShape, layout: &OverlayLayout) -> bool {
    OVERLAY_SWITCHED_ITEMS.iter().any(|item| {
        let layout = layout.item(*item);
        overlay_leg_plan(
            shape.record_enabled,
            shape.stream_enabled,
            shape.aux_leg,
            layout.show_on_stream,
            layout.show_in_recording,
        )
        .needs_split
    })
}

// --- The program (plan 205) ---------------------------------------------------

/// Whether the program carries an item with these switches. The program is
/// the picture that goes out, and the Preview shows it (plan 205 D1): every
/// layer at least one running output carries; while nothing runs, every
/// layer with either switch on. Pure; `overlay_leg_plan` keeps meaning what
/// each output carries, and this is the union of the running outputs' plans.
///
/// | what runs                                | the program carries the item when |
/// |------------------------------------------|-----------------------------------|
/// | nothing (`None`, or neither output)      | on_stream OR in_recording         |
/// | record only                              | in_recording                      |
/// | stream only                              | on_stream                         |
/// | record + stream (any aux leg)            | on_stream OR in_recording         |
///
/// A buffer-only (Clips) session is planned as `None` by the Preview's
/// callers: the ring keeps the recording plan (D2), the Preview shows the
/// program. The shared fixture `protocol-fixtures/preview-program.json`
/// pins every row for Rust and the TS twin.
pub fn program_shows(
    shape: Option<OverlaySessionShape>,
    show_on_stream: bool,
    show_in_recording: bool,
) -> bool {
    match shape {
        Some(OverlaySessionShape {
            record_enabled,
            stream_enabled,
            ..
        }) if record_enabled || stream_enabled => {
            (record_enabled && show_in_recording) || (stream_enabled && show_on_stream)
        }
        _ => {
            videorc_protocol::overlay_layout::idle_program_shows(show_on_stream, show_in_recording)
        }
    }
}

/// What a start notice names: one of the placeable items, or every shown
/// banner as one item (plan 186 D6, mid-sentence label `banners`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverlayNoticeItem {
    Highlight,
    Captions,
    Buddy,
    Chat,
    Banners,
}

impl From<OverlayItem> for OverlayNoticeItem {
    fn from(item: OverlayItem) -> Self {
        match item {
            OverlayItem::Highlight => OverlayNoticeItem::Highlight,
            OverlayItem::Captions => OverlayNoticeItem::Captions,
            OverlayItem::Buddy => OverlayNoticeItem::Buddy,
            OverlayItem::Chat => OverlayNoticeItem::Chat,
        }
    }
}

impl OverlayNoticeItem {
    /// How the Go Live sheet names the item mid-sentence.
    pub fn label(self) -> &'static str {
        match self {
            OverlayNoticeItem::Highlight => OverlayItem::Highlight.label(),
            OverlayNoticeItem::Captions => OverlayItem::Captions.label(),
            OverlayNoticeItem::Buddy => OverlayItem::Buddy.label(),
            OverlayNoticeItem::Chat => OverlayItem::Chat.label(),
            OverlayNoticeItem::Banners => "banners",
        }
    }
}

/// The two output switches of one item, as the notices see them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlaySwitches {
    pub show_on_stream: bool,
    pub show_in_recording: bool,
}

/// A D13 fallback the Go Live sheet shows verbatim before the session
/// starts: the item and one sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayStartNotice {
    pub item: OverlayNoticeItem,
    pub notice: String,
}

/// The one sentence for an item whose switches cannot both be honoured on
/// this session shape; `None` when they can (or when captions keep the plan
/// 090 block instead of a notice).
fn start_notice_sentence(
    shape: OverlaySessionShape,
    item: OverlayNoticeItem,
    switches: OverlaySwitches,
) -> Option<String> {
    if !(shape.record_enabled && shape.stream_enabled)
        || switches.show_on_stream == switches.show_in_recording
    {
        return None;
    }
    let notice = match shape.aux_leg {
        OverlayAuxLeg::Stream => return None,
        OverlayAuxLeg::VerticalSimulcast if switches.show_on_stream => format!(
            "Recording will include {} while streaming vertical.",
            item.label()
        ),
        OverlayAuxLeg::VerticalSimulcast => format!(
            "The horizontal stream will include {} while streaming vertical.",
            item.label()
        ),
        OverlayAuxLeg::None if item == OverlayNoticeItem::Captions => return None,
        OverlayAuxLeg::None => format!(
            "Both the stream and the recording will include {}: this computer shares one encode for them.",
            item.label()
        ),
    };
    Some(notice)
}

/// Every impossible-to-honour switch pair for this session shape (D13),
/// decided before start and never silent. Captions on a shared encode keep
/// the plan 090 block instead of a notice, so they never appear here. The
/// shown banners (plan 186 D6) act as one item labelled `banners`, after the
/// three items; each sentence any of them yields appears once.
pub fn overlay_start_notices(
    shape: OverlaySessionShape,
    layout: &OverlayLayout,
    banners: &[OverlaySwitches],
) -> Vec<OverlayStartNotice> {
    let mut notices = Vec::new();
    for item in OVERLAY_SWITCHED_ITEMS {
        let layout = layout.item(item);
        let switches = OverlaySwitches {
            show_on_stream: layout.show_on_stream,
            show_in_recording: layout.show_in_recording,
        };
        if let Some(notice) = start_notice_sentence(shape, item.into(), switches) {
            notices.push(OverlayStartNotice {
                item: item.into(),
                notice,
            });
        }
    }
    for switches in banners {
        let Some(notice) = start_notice_sentence(shape, OverlayNoticeItem::Banners, *switches)
        else {
            continue;
        };
        if notices.iter().any(|existing| {
            existing.item == OverlayNoticeItem::Banners && existing.notice == notice
        }) {
            continue;
        }
        notices.push(OverlayStartNotice {
            item: OverlayNoticeItem::Banners,
            notice,
        });
    }
    notices
}

pub fn load_overlay_layout(database: &Database) -> OverlayLayout {
    match database.load_setting::<OverlayLayout>(OVERLAY_LAYOUT_KEY) {
        Ok(Some(layout)) => match layout.validate() {
            Ok(()) => layout,
            Err(error) => {
                tracing::warn!("Stored overlay layout is invalid; using defaults: {error:#}");
                OverlayLayout::default()
            }
        },
        Ok(None) => OverlayLayout::default(),
        Err(error) => {
            tracing::warn!("Could not read the overlay layout; using defaults: {error:#}");
            OverlayLayout::default()
        }
    }
}

pub fn save_overlay_layout(database: &Database, layout: &OverlayLayout) -> Result<OverlayLayout> {
    layout.validate()?;
    database.save_setting(OVERLAY_LAYOUT_KEY, layout)?;
    Ok(*layout)
}

/// Event every renderer receives when the layout changes (`overlays.layout`).
pub const OVERLAY_LAYOUT_EVENT: &str = "overlays.layout";

/// `overlays.layout.set`: persist the whole layout and tell every window.
pub async fn set_overlay_layout(state: &AppState, layout: OverlayLayout) -> Result<OverlayLayout> {
    let saved = save_overlay_layout(&state.database, &layout)?;
    // Plan 168 S-B1: the pet's box and atlas size follow the Buddy's rect.
    state.buddy_sprite.set_layout(saved.buddy);
    crate::recording::apply_overlay_layout_to_active_session(state, &saved).await;
    state.emit_event(OVERLAY_LAYOUT_EVENT, saved);
    Ok(saved)
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct OverlayLayoutMigration {
    #[serde(default)]
    highlight_anchor: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrateHighlightAnchorParams {
    #[serde(default)]
    pub anchor: CommentHighlightAnchor,
}

/// Pure core of the one-time `highlightAnchor` migration: the comments-window
/// corner becomes the highlight rect on both orientations, once, and only
/// when nobody has placed the highlight yet. Returns the layout to keep and
/// whether it changed.
pub fn apply_highlight_anchor_migration(
    saved: Option<OverlayLayout>,
    already_migrated: bool,
    anchor: CommentHighlightAnchor,
) -> (OverlayLayout, bool) {
    match saved {
        Some(layout) => (layout, false),
        None if already_migrated => (OverlayLayout::default(), false),
        None => {
            let mut layout = OverlayLayout::default();
            let snap = OverlaySnap::from(anchor);
            layout.highlight.horizontal =
                overlay_snap_rect(OverlayItem::Highlight, OverlayOrientation::Horizontal, snap);
            layout.highlight.vertical =
                overlay_snap_rect(OverlayItem::Highlight, OverlayOrientation::Vertical, snap);
            (layout, true)
        }
    }
}

/// `overlays.layout.migrate_highlight_anchor`: idempotent; main calls it once
/// after the update and deletes its pref key on success.
pub fn migrate_highlight_anchor(
    database: &Database,
    params: MigrateHighlightAnchorParams,
) -> Result<OverlayLayout> {
    let saved = database
        .load_setting::<OverlayLayout>(OVERLAY_LAYOUT_KEY)?
        .filter(|layout| layout.validate().is_ok());
    let migration = database
        .load_setting::<OverlayLayoutMigration>(OVERLAY_LAYOUT_MIGRATION_KEY)?
        .unwrap_or_default();
    let (layout, changed) =
        apply_highlight_anchor_migration(saved, migration.highlight_anchor, params.anchor);
    if changed {
        database.save_setting(OVERLAY_LAYOUT_KEY, &layout)?;
    }
    if !migration.highlight_anchor {
        database.save_setting(
            OVERLAY_LAYOUT_MIGRATION_KEY,
            &OverlayLayoutMigration {
                highlight_anchor: true,
            },
        )?;
    }
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-6,
            "expected {expected}, got {actual}"
        );
    }

    /// Owner fix list, 2026-12-17: Small is the placed rect as it was; a
    /// bigger card widens it on the edge it hugs, inside the safe area, and
    /// the compositor still anchors it to the same corner.
    #[test]
    fn a_bigger_highlight_card_widens_its_rect_inside_the_safe_area() {
        const SNAPS: [OverlaySnap; 6] = [
            OverlaySnap::TopLeft,
            OverlaySnap::TopRight,
            OverlaySnap::BottomLeft,
            OverlaySnap::BottomRight,
            OverlaySnap::BottomCenter,
            OverlaySnap::TopCenter,
        ];
        for orientation in [OverlayOrientation::Horizontal, OverlayOrientation::Vertical] {
            let (side, top, bottom) = overlay_safe_margins(orientation);
            for snap in SNAPS {
                let placed = overlay_snap_rect(OverlayItem::Highlight, orientation, snap);
                let small = highlight_card_bounds(placed, orientation, 1.0);
                assert_eq!(small.rect, placed, "{orientation:?} {snap:?}");
                let mut last_width = placed.w;
                for scale in [1.25, 1.5] {
                    let bounds = highlight_card_bounds(placed, orientation, scale);
                    let rect = bounds.rect;
                    let at = format!("{orientation:?} {snap:?} x{scale}");
                    assert_eq!(
                        rect.horizontal_gravity(),
                        placed.horizontal_gravity(),
                        "{at}"
                    );
                    assert_eq!(rect.bottom_gravity(), placed.bottom_gravity(), "{at}");
                    assert!(rect.x >= side - 1e-6, "{at}: {rect:?}");
                    assert!(rect.x + rect.w <= 1.0 - side + 1e-6, "{at}: {rect:?}");
                    assert!(rect.w >= last_width - 1e-6, "{at}: never narrower");
                    assert!(rect.w <= placed.w * scale + 1e-6, "{at}");
                    assert_eq!((rect.y, rect.h), (placed.y, placed.h), "{at}");
                    // The card may grow from its anchored edge to the far margin.
                    let room = if placed.bottom_gravity() {
                        placed.y + placed.h - top
                    } else {
                        1.0 - bottom - placed.y
                    };
                    assert_close(bounds.max_height, room);
                    last_width = rect.w;
                }
            }
        }
        // 16:9 from the bottom-left corner: 60% wide, then 75% and 90%.
        let placed = overlay_snap_rect(
            OverlayItem::Highlight,
            OverlayOrientation::Horizontal,
            OverlaySnap::BottomLeft,
        );
        let at = |scale| highlight_card_bounds(placed, OverlayOrientation::Horizontal, scale);
        assert_close(at(1.25).rect.w, 0.75);
        assert_close(at(1.5).rect.w, 0.9);
        // The right corner keeps its right edge.
        let right = overlay_snap_rect(
            OverlayItem::Highlight,
            OverlayOrientation::Horizontal,
            OverlaySnap::BottomRight,
        );
        let wide = highlight_card_bounds(right, OverlayOrientation::Horizontal, 1.5).rect;
        assert_close(wide.x + wide.w, right.x + right.w);
    }

    #[test]
    fn a_placed_rect_outside_the_margins_keeps_its_edges() {
        // Dragged flush to the left edge and nearly full width.
        let placed = OverlayRect::new(0.0, 0.7, 0.4, 0.26);
        let bounds = highlight_card_bounds(placed, OverlayOrientation::Horizontal, 1.5);
        assert_close(bounds.rect.x, 0.0);
        assert_eq!(
            bounds.rect.horizontal_gravity(),
            placed.horizontal_gravity()
        );
        // A wide rect grows only as far as its left anchor allows.
        let wide = OverlayRect::new(0.0, 0.7, 0.9, 0.26);
        let bounds = highlight_card_bounds(wide, OverlayOrientation::Horizontal, 1.5);
        assert!(
            bounds.rect.w > 0.9 && bounds.rect.w < 0.96,
            "{:?}",
            bounds.rect
        );
        assert_eq!(bounds.rect.horizontal_gravity(), wide.horizontal_gravity());
        // One already at that limit never shrinks.
        let full = OverlayRect::new(0.0, 0.7, bounds.rect.w, 0.26);
        let again = highlight_card_bounds(full, OverlayOrientation::Horizontal, 1.5);
        assert_close(again.rect.w, full.w);
        // An unusable scale is Small.
        let small = highlight_card_bounds(placed, OverlayOrientation::Horizontal, f64::NAN);
        assert_eq!(small.rect, placed);
    }

    #[test]
    fn defaults_match_the_shipped_corners_and_margins() {
        let layout = OverlayLayout::default();
        // Highlight: bottom left, 43 px of 1920 from the side, 4% off the bottom.
        assert_close(layout.highlight.horizontal.x, 43.2 / 1920.0);
        assert_close(
            layout.highlight.horizontal.y + layout.highlight.horizontal.h,
            0.96,
        );
        assert_close(layout.highlight.horizontal.w, 0.60);
        assert!(layout.highlight.show_on_stream && layout.highlight.show_in_recording);
        // Vertical highlight keeps the 22% portrait safe area.
        assert_close(
            layout.highlight.vertical.y + layout.highlight.vertical.h,
            0.78,
        );
        assert_close(layout.highlight.vertical.w, 0.78);
        // Captions: centred bottom bar, off until the streamer turns them on.
        assert_close(layout.captions.horizontal.x, 0.04);
        assert_close(layout.captions.horizontal.w, 0.92);
        assert_close(
            layout.captions.horizontal.y + layout.captions.horizontal.h,
            0.96,
        );
        assert!(!layout.captions.show_on_stream && !layout.captions.show_in_recording);
        assert_close(layout.captions.vertical.x, 0.12);
        // Buddy: bottom right, square in pixels.
        assert_close(
            layout.buddy.horizontal.w * 16.0,
            layout.buddy.horizontal.h * 9.0,
        );
        assert_close(
            layout.buddy.horizontal.x + layout.buddy.horizontal.w,
            1.0 - 43.2 / 1920.0,
        );
        assert_close(
            layout.buddy.vertical.w * 9.0,
            layout.buddy.vertical.h * 16.0,
        );
        // Chat (plan 215 D5): top left, off for both outputs, a column five
        // rows tall that clears the portrait safe area.
        assert_close(layout.chat.horizontal.x, 43.2 / 1920.0);
        assert_close(layout.chat.horizontal.y, 0.04);
        assert_close(layout.chat.horizontal.w, 0.30);
        assert_close(layout.chat.horizontal.h, 0.44);
        assert_close(layout.chat.vertical.y, 0.08);
        assert_close(layout.chat.vertical.w, 0.80);
        assert!(!layout.chat.show_on_stream && !layout.chat.show_in_recording);
        layout.validate().expect("defaults validate");
        for item in [
            OverlayItem::Highlight,
            OverlayItem::Captions,
            OverlayItem::Buddy,
        ] {
            assert!(layout.item(item).horizontal.bottom_gravity());
            assert!(layout.item(item).vertical.bottom_gravity());
        }
        assert!(!layout.chat.horizontal.bottom_gravity());
        assert!(!layout.chat.vertical.bottom_gravity());
    }

    /// Plan 215 G1: a row saved before the chat box (`57b0c457`, three items)
    /// loads with its highlight, captions and Buddy placement intact and the
    /// chat box at its default, both through serde and through the database
    /// (`load_overlay_layout` falls back to defaults on any parse error, so a
    /// missing `chat` must parse). A row saved with `chat` round-trips.
    #[test]
    fn a_layout_saved_before_the_chat_box_loads_with_its_placement_intact() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../protocol-fixtures/high-risk-contracts.json"
        ))
        .unwrap();
        let mut saved_before = fixture
            .pointer("/overlayLayout/placed")
            .expect("shared protocol fixture is missing /overlayLayout/placed")
            .clone();
        let with_chat: OverlayLayout = serde_json::from_value(saved_before.clone()).unwrap();
        saved_before
            .as_object_mut()
            .unwrap()
            .remove("chat")
            .expect("the placed fixture carries the chat box");
        assert_eq!(saved_before.as_object().unwrap().len(), 3);

        let loaded: OverlayLayout = serde_json::from_value(saved_before.clone()).unwrap();
        assert_eq!(loaded.highlight, with_chat.highlight);
        assert_eq!(loaded.captions, with_chat.captions);
        assert_eq!(loaded.buddy, with_chat.buddy);
        assert_eq!(loaded.chat, OverlayLayout::default().chat);
        assert!(!loaded.chat.show_on_stream && !loaded.chat.show_in_recording);
        loaded.validate().unwrap();

        let database = Database::open_in_memory_for_tests();
        database
            .save_setting(OVERLAY_LAYOUT_KEY, &saved_before)
            .unwrap();
        let from_database = load_overlay_layout(&database);
        assert_eq!(from_database, loaded, "the stored row must not reset");
        assert_ne!(
            from_database.highlight,
            OverlayLayout::default().highlight,
            "the placed highlight is not the default, so a reset would show"
        );
        // Saving it back writes the chat box, and the row round-trips.
        save_overlay_layout(&database, &from_database).unwrap();
        let stored: serde_json::Value = database
            .load_setting(OVERLAY_LAYOUT_KEY)
            .unwrap()
            .expect("saved");
        assert!(stored["chat"]["showOnStream"].is_boolean());
        assert_eq!(load_overlay_layout(&database), from_database);
    }

    #[test]
    fn snap_presets_cover_every_corner() {
        for item in OverlayItem::ALL {
            for orientation in [OverlayOrientation::Horizontal, OverlayOrientation::Vertical] {
                let (w, h) = overlay_default_size(item, orientation);
                let top_left = overlay_snap_rect(item, orientation, OverlaySnap::TopLeft);
                let top_right = overlay_snap_rect(item, orientation, OverlaySnap::TopRight);
                let bottom_left = overlay_snap_rect(item, orientation, OverlaySnap::BottomLeft);
                let bottom_right = overlay_snap_rect(item, orientation, OverlaySnap::BottomRight);
                let bottom_center = overlay_snap_rect(item, orientation, OverlaySnap::BottomCenter);
                for rect in [
                    top_left,
                    top_right,
                    bottom_left,
                    bottom_right,
                    bottom_center,
                ] {
                    rect.validate(item, orientation).unwrap();
                    assert_close(rect.w, w);
                    assert_close(rect.h, h);
                }
                assert_close(top_left.x, bottom_left.x);
                assert_close(top_right.x + w, 1.0 - top_left.x);
                assert_close(top_left.y, top_right.y);
                assert_close(bottom_left.y, bottom_right.y);
                assert_close(bottom_center.x + w / 2.0, 0.5);
                assert!(!top_left.bottom_gravity());
                assert!(bottom_right.bottom_gravity());
            }
        }
    }

    #[test]
    fn validation_rejects_rects_outside_the_canvas_or_too_small() {
        let mut layout = OverlayLayout::default();
        layout.buddy.horizontal = OverlayRect::new(0.9, 0.9, 0.2, 0.2);
        assert!(
            layout
                .validate()
                .unwrap_err()
                .to_string()
                .contains("inside the canvas")
        );
        layout.buddy.horizontal = OverlayRect::new(0.1, 0.1, 0.01, 0.2);
        assert!(
            layout
                .validate()
                .unwrap_err()
                .to_string()
                .contains("at least")
        );
        layout.buddy.horizontal = OverlayRect::new(-0.1, 0.1, 0.2, 0.2);
        assert!(layout.validate().is_err());
        layout.buddy.horizontal = OverlayRect::new(f64::NAN, 0.1, 0.2, 0.2);
        assert!(
            layout
                .validate()
                .unwrap_err()
                .to_string()
                .contains("finite")
        );
        layout.buddy.horizontal = OverlayRect::new(0.0, 0.0, 1.0, 1.0);
        layout.validate().expect("the full canvas is a valid rect");
    }

    fn shape(record: bool, stream: bool, aux_leg: OverlayAuxLeg) -> OverlaySessionShape {
        OverlaySessionShape {
            record_enabled: record,
            stream_enabled: stream,
            aux_leg,
        }
    }

    #[test]
    fn overlay_leg_plan_table_covers_every_session_shape_and_switch_pair() {
        use OverlayAuxLeg::{None, Stream, VerticalSimulcast};
        let plan = |primary, aux, needs_split| OverlayLegPlan {
            primary,
            aux,
            needs_split,
        };
        let switches = [(false, false), (true, false), (false, true), (true, true)];
        // Idle: nothing burns whatever the switches say.
        for aux_leg in [None, Stream, VerticalSimulcast] {
            for (on_stream, in_rec) in switches {
                assert_eq!(
                    overlay_leg_plan(false, false, aux_leg, on_stream, in_rec),
                    OverlayLegPlan::NONE
                );
            }
        }
        // Record only: the primary is the recording.
        for aux_leg in [None, Stream, VerticalSimulcast] {
            for (on_stream, in_rec) in switches {
                assert_eq!(
                    overlay_leg_plan(true, false, aux_leg, on_stream, in_rec),
                    plan(in_rec, false, false),
                    "record-only {aux_leg:?} on_stream={on_stream} in_rec={in_rec}"
                );
            }
        }
        // Stream only: the primary is the stream; a vertical leg mirrors it.
        for (on_stream, in_rec) in switches {
            assert_eq!(
                overlay_leg_plan(false, true, None, on_stream, in_rec),
                plan(on_stream, false, false)
            );
            assert_eq!(
                overlay_leg_plan(false, true, Stream, on_stream, in_rec),
                plan(on_stream, false, false)
            );
            assert_eq!(
                overlay_leg_plan(false, true, VerticalSimulcast, on_stream, in_rec),
                plan(on_stream, on_stream, false)
            );
        }
        // Record + stream on one shared leg: agree → that value; disagree → split.
        assert_eq!(
            overlay_leg_plan(true, true, None, false, false),
            plan(false, false, false)
        );
        assert_eq!(
            overlay_leg_plan(true, true, None, true, true),
            plan(true, false, false)
        );
        assert_eq!(
            overlay_leg_plan(true, true, None, true, false),
            plan(false, true, true)
        );
        assert_eq!(
            overlay_leg_plan(true, true, None, false, true),
            plan(true, false, true)
        );
        // Record + a split stream leg: each output takes its own switch.
        for (on_stream, in_rec) in switches {
            assert_eq!(
                overlay_leg_plan(true, true, Stream, on_stream, in_rec),
                plan(in_rec, on_stream, false)
            );
        }
        // Record + vertical simulcast: recording and horizontal stream share
        // pixels, so the primary burns when either wants it (D13).
        assert_eq!(
            overlay_leg_plan(true, true, VerticalSimulcast, false, false),
            plan(false, false, false)
        );
        assert_eq!(
            overlay_leg_plan(true, true, VerticalSimulcast, true, false),
            plan(true, true, false)
        );
        assert_eq!(
            overlay_leg_plan(true, true, VerticalSimulcast, false, true),
            plan(true, false, false)
        );
        assert_eq!(
            overlay_leg_plan(true, true, VerticalSimulcast, true, true),
            plan(true, true, false)
        );
        // The shared-leg fallback keeps whatever either switch wanted.
        assert_eq!(
            plan(false, true, true).shared_leg_fallback(),
            plan(true, false, false)
        );
        assert_eq!(
            plan(false, false, false).shared_leg_fallback(),
            OverlayLegPlan::NONE
        );
    }

    /// Plan 205: the program across the exhaustive table. With an output
    /// running it is exactly the resolved leg plan's union (the item burns on
    /// some leg); with none it is either switch, whatever the aux leg says.
    #[test]
    fn program_shows_is_the_union_of_the_running_outputs_plans() {
        use OverlayAuxLeg::{None, Stream, VerticalSimulcast};
        let switches = [(false, false), (true, false), (false, true), (true, true)];
        for (on_stream, in_rec) in switches {
            assert_eq!(
                program_shows(Option::None, on_stream, in_rec),
                on_stream || in_rec,
                "no session on_stream={on_stream} in_rec={in_rec}"
            );
            for record in [false, true] {
                for stream in [false, true] {
                    for aux_leg in [None, Stream, VerticalSimulcast] {
                        let shape = shape(record, stream, aux_leg);
                        let plan = overlay_leg_plan(record, stream, aux_leg, on_stream, in_rec);
                        let resolved = if plan.needs_split {
                            plan.shared_leg_fallback()
                        } else {
                            plan
                        };
                        let expected = if record || stream {
                            resolved.burns_anywhere()
                        } else {
                            on_stream || in_rec
                        };
                        assert_eq!(
                            program_shows(Some(shape), on_stream, in_rec),
                            expected,
                            "{shape:?} on_stream={on_stream} in_rec={in_rec}"
                        );
                    }
                }
            }
        }
        // The rows the owner's reports turn on: a stream-only item is in the
        // program while nothing runs and while recording + streaming, and
        // out of it while only recording.
        assert!(program_shows(Option::None, true, false));
        assert!(program_shows(Some(shape(true, true, Stream)), true, false));
        assert!(!program_shows(Some(shape(true, false, None)), true, false));
        assert!(!program_shows(Some(shape(false, true, None)), false, true));
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ProgramFixtureShape {
        record_enabled: bool,
        stream_enabled: bool,
        aux_leg: String,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ProgramFixtureCase {
        name: String,
        shape: Option<ProgramFixtureShape>,
        show_on_stream: bool,
        show_in_recording: bool,
        expected: bool,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ProgramFixture {
        schema_version: u32,
        cases: Vec<ProgramFixtureCase>,
    }

    /// Plan 205 S1/S2: `program_shows` and the TS `programShows` reproduce
    /// the one shared table, every row of it (4 session-less rows plus
    /// 4 outputs x 3 aux legs x 4 switch pairs).
    #[test]
    fn preview_program_fixture_is_reproduced_by_program_shows() {
        let fixture: ProgramFixture = serde_json::from_str(include_str!(
            "../../../protocol-fixtures/preview-program.json"
        ))
        .expect("protocol-fixtures/preview-program.json is valid JSON");
        assert_eq!(fixture.schema_version, 1);
        assert_eq!(fixture.cases.len(), 4 + 4 * 3 * 4);
        for case in fixture.cases {
            let shape = case.shape.map(|shape| OverlaySessionShape {
                record_enabled: shape.record_enabled,
                stream_enabled: shape.stream_enabled,
                aux_leg: match shape.aux_leg.as_str() {
                    "none" => OverlayAuxLeg::None,
                    "stream" => OverlayAuxLeg::Stream,
                    "vertical-simulcast" => OverlayAuxLeg::VerticalSimulcast,
                    other => panic!(
                        "fixture case {:?} names an unknown aux leg {other:?}",
                        case.name
                    ),
                },
            });
            assert_eq!(
                program_shows(shape, case.show_on_stream, case.show_in_recording),
                case.expected,
                "program_shows drifted from the fixture case {:?}",
                case.name
            );
        }
    }

    #[test]
    fn session_plans_apply_the_shared_leg_fallback_and_flag_split_needs() {
        let mut layout = OverlayLayout::default();
        layout.highlight.show_in_recording = false;
        // The Buddy is opt-in: both switches ship off.
        assert!(!layout.buddy.show_on_stream && !layout.buddy.show_in_recording);
        layout.buddy.show_on_stream = true;
        layout.buddy.show_in_recording = true;
        let shared = shape(true, true, OverlayAuxLeg::None);
        let plans = overlay_session_plans(shared, &layout);
        assert_eq!(
            plans.highlight,
            OverlayLegPlan {
                primary: true,
                aux: false,
                needs_split: false
            },
            "a highlight that wants the stream only burns the shared leg"
        );
        assert!(plans.buddy.primary);
        assert!(overlay_layout_needs_split(shared, &layout));
        assert_eq!(plans.plan(OverlayItem::Captions), None);
        // The chat box ships off: no leg burns it until a switch is on.
        assert_eq!(plans.chat, OverlayLegPlan::NONE);
        assert_eq!(plans.plan(OverlayItem::Chat), Some(OverlayLegPlan::NONE));

        let split = shape(true, true, OverlayAuxLeg::Stream);
        let plans = overlay_session_plans(split, &layout);
        assert_eq!(
            (plans.highlight.primary, plans.highlight.aux),
            (false, true)
        );
        assert!(!overlay_layout_needs_split(split, &layout));

        layout.highlight.show_in_recording = true;
        assert!(!overlay_layout_needs_split(shared, &layout));
        // Never the captions item's saved switches (owner, 2026-11-20): a
        // stale stream-only pair from before the one switch must not force a
        // split; the caption leg plan raises captions' own.
        layout.captions.show_on_stream = true;
        assert!(!overlay_layout_needs_split(shared, &layout));
        layout.captions.show_on_stream = false;
        // Plan 215 G: a stream-only chat box takes the same path as the
        // highlight card: the split when the topology has one, else the
        // shared leg.
        layout.chat.show_on_stream = true;
        assert!(overlay_layout_needs_split(shared, &layout));
        assert_eq!(
            overlay_session_plans(shared, &layout).chat,
            OverlayLegPlan {
                primary: true,
                aux: false,
                needs_split: false
            }
        );
        assert_eq!(
            (
                overlay_session_plans(split, &layout).chat.primary,
                overlay_session_plans(split, &layout).chat.aux
            ),
            (false, true)
        );
        let vertical = shape(false, true, OverlayAuxLeg::VerticalSimulcast);
        assert_eq!(
            (
                overlay_session_plans(vertical, &layout).chat.primary,
                overlay_session_plans(vertical, &layout).chat.aux
            ),
            (true, true),
            "a vertical stream gets its own chat card (D5)"
        );
    }

    #[test]
    fn start_notices_name_every_impossible_switch_pair_and_nothing_else() {
        let mut layout = OverlayLayout::default();
        assert!(
            overlay_start_notices(shape(true, true, OverlayAuxLeg::None), &layout, &[]).is_empty()
        );
        layout.highlight.show_in_recording = false;
        layout.buddy.show_in_recording = true;
        layout.captions.show_on_stream = true;
        // A split leg honours everything.
        assert!(
            overlay_start_notices(shape(true, true, OverlayAuxLeg::Stream), &layout, &[])
                .is_empty()
        );
        // Stream-only or record-only sessions never need a notice.
        assert!(
            overlay_start_notices(shape(false, true, OverlayAuxLeg::None), &layout, &[]).is_empty()
        );
        assert!(
            overlay_start_notices(shape(true, false, OverlayAuxLeg::None), &layout, &[]).is_empty()
        );
        // Shared encode: highlight and Buddy burn on both; captions keep the block.
        let shared = overlay_start_notices(shape(true, true, OverlayAuxLeg::None), &layout, &[]);
        assert_eq!(
            shared,
            vec![
                OverlayStartNotice {
                    item: OverlayNoticeItem::Highlight,
                    notice: "Both the stream and the recording will include highlights: this computer shares one encode for them.".to_string(),
                },
                OverlayStartNotice {
                    item: OverlayNoticeItem::Buddy,
                    notice: "Both the stream and the recording will include the avatar: this computer shares one encode for them.".to_string(),
                },
            ]
        );
        // Vertical simulcast: the recording shares the horizontal pixels.
        let vertical = overlay_start_notices(
            shape(true, true, OverlayAuxLeg::VerticalSimulcast),
            &layout,
            &[],
        );
        assert_eq!(
            vertical
                .iter()
                .map(|notice| notice.notice.as_str())
                .collect::<Vec<_>>(),
            vec![
                "Recording will include highlights while streaming vertical.",
                // Not the captions: their saved switches are never read, and
                // the Captions tab says what a vertical stream does to them.
                "The horizontal stream will include the avatar while streaming vertical.",
            ]
        );
        assert_eq!(
            serde_json::to_value(&vertical[0]).unwrap()["item"],
            "highlight"
        );
        // Plan 215 G: a stream-only chat box on a shared encode gets its own
        // sentence, after the Buddy's, and serializes as `chat`.
        layout.chat.show_on_stream = true;
        let shared = overlay_start_notices(shape(true, true, OverlayAuxLeg::None), &layout, &[]);
        assert_eq!(shared.len(), 3);
        assert_eq!(
            shared[2],
            OverlayStartNotice {
                item: OverlayNoticeItem::Chat,
                notice: "Both the stream and the recording will include chat: this computer shares one encode for them.".to_string(),
            }
        );
        assert_eq!(serde_json::to_value(&shared[2]).unwrap()["item"], "chat");
    }

    /// Plan 186 D6: every shown banner is one item, `banners`; each sentence
    /// any of them yields appears once, after the three items, byte for byte
    /// the strings the renderer's `lib/overlay-layout.ts` builds.
    #[test]
    fn start_notices_name_all_shown_banners_once() {
        let switches = |show_on_stream, show_in_recording| OverlaySwitches {
            show_on_stream,
            show_in_recording,
        };
        let layout = OverlayLayout::default();
        let stream_only = switches(true, false);
        let recording_only = switches(false, true);
        let both = switches(true, true);
        let shared = shape(true, true, OverlayAuxLeg::None);
        // Honoured switches say nothing.
        assert!(overlay_start_notices(shared, &layout, &[both, both]).is_empty());
        // One shared encode: two stream-only banners, one sentence.
        assert_eq!(
            overlay_start_notices(shared, &layout, &[stream_only, both, stream_only]),
            vec![OverlayStartNotice {
                item: OverlayNoticeItem::Banners,
                notice: "Both the stream and the recording will include banners: this computer shares one encode for them.".to_string(),
            }]
        );
        // Recording-only on a shared encode is the same sentence.
        assert_eq!(
            overlay_start_notices(shared, &layout, &[recording_only])[0].notice,
            "Both the stream and the recording will include banners: this computer shares one encode for them."
        );
        // Vertical simulcast: each direction has its own sentence, once each.
        let vertical = shape(true, true, OverlayAuxLeg::VerticalSimulcast);
        assert_eq!(
            overlay_start_notices(
                vertical,
                &layout,
                &[stream_only, recording_only, stream_only]
            )
            .iter()
            .map(|notice| notice.notice.as_str())
            .collect::<Vec<_>>(),
            vec![
                "Recording will include banners while streaming vertical.",
                "The horizontal stream will include banners while streaming vertical.",
            ]
        );
        // A split leg, a stream-only or a record-only session: no sentence.
        for shape in [
            shape(true, true, OverlayAuxLeg::Stream),
            shape(false, true, OverlayAuxLeg::None),
            shape(true, false, OverlayAuxLeg::VerticalSimulcast),
        ] {
            assert!(
                overlay_start_notices(shape, &layout, &[stream_only, recording_only]).is_empty(),
                "{shape:?}"
            );
        }
        // Banners come after the items, and serialize as `banners`.
        let mut layout = OverlayLayout::default();
        layout.highlight.show_in_recording = false;
        let notices = overlay_start_notices(shared, &layout, &[stream_only]);
        assert_eq!(notices.len(), 2);
        assert_eq!(notices[0].item, OverlayNoticeItem::Highlight);
        assert_eq!(
            serde_json::to_value(&notices[1]).unwrap()["item"],
            "banners"
        );
    }

    #[test]
    fn blit_layout_reproduces_the_legacy_corner_and_bar_positions() {
        // 1920x1080, the shipped bottom-left card: 43 px margins on both axes.
        let bottom_left = overlay_snap_rect(
            OverlayItem::Highlight,
            OverlayOrientation::Horizontal,
            OverlaySnap::BottomLeft,
        );
        assert_eq!(
            overlay_blit_layout(600, 200, 1920, 1080, bottom_left, 0),
            (0, 43, 1080 - 200 - 43, 600)
        );
        let bottom_right = overlay_snap_rect(
            OverlayItem::Highlight,
            OverlayOrientation::Horizontal,
            OverlaySnap::BottomRight,
        );
        assert_eq!(
            overlay_blit_layout(600, 200, 1920, 1080, bottom_right, 0),
            (0, 1920 - 600 - 43, 1080 - 200 - 43, 600)
        );
        let top_left = overlay_snap_rect(
            OverlayItem::Highlight,
            OverlayOrientation::Horizontal,
            OverlaySnap::TopLeft,
        );
        assert_eq!(
            overlay_blit_layout(600, 200, 1920, 1080, top_left, 0),
            (0, 43, 43, 600)
        );
        // Portrait 1080x1920: 77 px side margin, the platform safe area vertically.
        let vertical_top_right = overlay_snap_rect(
            OverlayItem::Highlight,
            OverlayOrientation::Vertical,
            OverlaySnap::TopRight,
        );
        assert_eq!(
            overlay_blit_layout(600, 200, 1080, 1920, vertical_top_right, 0),
            (0, 1080 - 600 - 77, 154, 600)
        );
        let vertical_bottom = overlay_snap_rect(
            OverlayItem::Captions,
            OverlayOrientation::Vertical,
            OverlaySnap::BottomCenter,
        );
        assert_eq!(
            overlay_blit_layout(820, 160, 1080, 1920, vertical_bottom, 0),
            (0, (1080 - 820) / 2, 1920 - 422 - 160, 820)
        );
        // A centred caption bar: centred inside its rect, the inset stacks on
        // the margin, and the bar never leaves the canvas.
        let bar = overlay_snap_rect(
            OverlayItem::Captions,
            OverlayOrientation::Horizontal,
            OverlaySnap::BottomCenter,
        );
        assert_eq!(
            overlay_blit_layout(1000, 100, 1920, 1080, bar, 0),
            (0, 460, 1080 - 43 - 100, 1000)
        );
        assert_eq!(
            overlay_blit_layout(1000, 100, 1920, 1080, bar, 222),
            (0, 460, 1080 - 43 - 222 - 100, 1000)
        );
        let top_bar = overlay_snap_rect(
            OverlayItem::Captions,
            OverlayOrientation::Horizontal,
            OverlaySnap::TopCenter,
        );
        assert_eq!(
            overlay_blit_layout(1000, 100, 1920, 1080, top_bar, 222),
            (0, 460, 43 + 222, 1000)
        );
        assert_eq!(
            overlay_blit_layout(1000, 100, 1920, 1080, top_bar, 5000),
            (0, 460, 980, 1000)
        );
        // Wider than the rect: centre-cropped to the rect; wider than the
        // canvas: cropped to the canvas.
        assert_eq!(
            overlay_blit_layout(2400, 100, 1920, 1080, bar, 0),
            (317, 77, 937, 1766)
        );
        let full = OverlayRect::new(0.0, 0.0, 1.0, 1.0);
        assert_eq!(
            overlay_blit_layout(2400, 100, 1920, 1080, full, 0),
            (240, 0, 980, 1920)
        );
        // Degenerate canvases never panic and always draw one pixel.
        assert_eq!(overlay_blit_layout(7, 3, 1, 1, bar, 0), (3, 0, 0, 1));
        assert_eq!(overlay_blit_layout(1, 1, 0, 0, full, 0), (0, 0, 0, 1));
    }

    #[test]
    fn blit_layout_follows_a_free_rect_and_its_gravity() {
        // The parity fixture rect (S-B3.5): (0.1, 0.2, 0.25, 0.2) on 1280x720
        // is a top-left box 128..448 x 144..288; a 200x100 bitmap sits at its
        // top-left corner.
        let rect = OverlayRect::new(0.1, 0.2, 0.25, 0.2);
        assert_eq!(rect.pixels(1280, 720), (128, 144, 448, 288));
        assert_eq!(rect.horizontal_gravity(), OverlayHorizontalGravity::Left);
        assert!(!rect.bottom_gravity());
        assert_eq!(
            overlay_blit_layout(200, 100, 1280, 720, rect, 0),
            (0, 128, 144, 200)
        );
        // The same bitmap in a bottom-right box hugs that corner.
        let corner = OverlayRect::new(0.7, 0.7, 0.25, 0.25);
        assert_eq!(
            overlay_blit_layout(200, 100, 1280, 720, corner, 0),
            (0, 1216 - 200, 684 - 100, 200)
        );
        // A rect straddling the middle centres its content.
        let middle = OverlayRect::new(0.3, 0.4, 0.4, 0.2);
        assert_eq!(
            middle.horizontal_gravity(),
            OverlayHorizontalGravity::Center
        );
        assert_eq!(
            overlay_blit_layout(200, 100, 1280, 720, middle, 0),
            (0, 384 + 156, 432 - 100, 200)
        );
    }

    #[test]
    fn shared_fixture_pins_the_default_layout_across_languages() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../protocol-fixtures/high-risk-contracts.json"
        ))
        .expect("shared high-risk protocol fixture must be valid JSON");
        let expected = fixture
            .pointer("/overlayLayout/defaults")
            .expect("shared protocol fixture is missing /overlayLayout/defaults");
        assert_eq!(
            serde_json::to_value(OverlayLayout::default()).unwrap(),
            *expected,
            "OverlayLayout::default() drifted from protocol-fixtures/high-risk-contracts.json"
        );
        let placed = fixture
            .pointer("/overlayLayout/placed")
            .expect("shared protocol fixture is missing /overlayLayout/placed");
        let layout: OverlayLayout = serde_json::from_value(placed.clone()).unwrap();
        layout.validate().unwrap();
        assert_eq!(serde_json::to_value(layout).unwrap(), *placed);
    }

    #[test]
    fn wire_shape_is_camel_case_with_no_extra_fields() {
        let value = serde_json::to_value(OverlayLayout::default()).unwrap();
        let highlight = &value["highlight"];
        assert!(highlight["showOnStream"].is_boolean());
        assert!(highlight["showInRecording"].is_boolean());
        assert!(highlight["horizontal"]["x"].is_number());
        assert_eq!(highlight.as_object().unwrap().len(), 4);
        assert_eq!(value.as_object().unwrap().len(), 4);
        assert!(value["chat"]["showOnStream"].is_boolean());
        let round_trip: OverlayLayout = serde_json::from_value(value).unwrap();
        assert_eq!(round_trip, OverlayLayout::default());
        assert_eq!(
            serde_json::to_value(OverlayItem::Chat).unwrap(),
            serde_json::json!("chat")
        );
    }

    #[test]
    fn save_and_load_round_trip_and_reject_invalid_saves() {
        let database = Database::open_in_memory_for_tests();
        assert_eq!(load_overlay_layout(&database), OverlayLayout::default());
        let mut layout = OverlayLayout::default();
        layout.buddy.horizontal = OverlayRect::new(0.1, 0.2, 0.25, 0.3);
        layout.buddy.show_in_recording = false;
        save_overlay_layout(&database, &layout).unwrap();
        assert_eq!(load_overlay_layout(&database), layout);
        let mut invalid = layout;
        invalid.captions.vertical.w = 2.0;
        assert!(save_overlay_layout(&database, &invalid).is_err());
        assert_eq!(
            load_overlay_layout(&database),
            layout,
            "a rejected save changes nothing"
        );
    }

    #[test]
    fn highlight_anchor_migration_runs_once_and_never_overwrites_a_placed_layout() {
        let database = Database::open_in_memory_for_tests();
        let migrated = migrate_highlight_anchor(
            &database,
            MigrateHighlightAnchorParams {
                anchor: CommentHighlightAnchor::TopRight,
            },
        )
        .unwrap();
        let expected = overlay_snap_rect(
            OverlayItem::Highlight,
            OverlayOrientation::Horizontal,
            OverlaySnap::TopRight,
        );
        assert_eq!(migrated.highlight.horizontal, expected);
        assert!(!migrated.highlight.horizontal.bottom_gravity());
        assert_eq!(load_overlay_layout(&database), migrated);

        // A second call with another corner is a no-op: the migration ran.
        let again = migrate_highlight_anchor(
            &database,
            MigrateHighlightAnchorParams {
                anchor: CommentHighlightAnchor::BottomLeft,
            },
        )
        .unwrap();
        assert_eq!(again, migrated);

        // A placed layout is never overwritten by a late migration.
        let fresh = Database::open_in_memory_for_tests();
        let mut placed = OverlayLayout::default();
        placed.highlight.horizontal = OverlayRect::new(0.3, 0.3, 0.2, 0.2);
        save_overlay_layout(&fresh, &placed).unwrap();
        let kept = migrate_highlight_anchor(
            &fresh,
            MigrateHighlightAnchorParams {
                anchor: CommentHighlightAnchor::TopLeft,
            },
        )
        .unwrap();
        assert_eq!(kept, placed);
        assert_eq!(
            apply_highlight_anchor_migration(None, true, CommentHighlightAnchor::TopLeft),
            (OverlayLayout::default(), false)
        );
    }
}
