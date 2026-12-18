//! Backend-authoritative livestream comment highlight state.
//!
//! The renderer supplies a pre-rendered PNG, but the backend decides whether
//! that card is eligible for the active livestream, owns its ten-second
//! lifetime, and emits the state that renderers may call "On stream".

use std::sync::Arc;
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::Mutex;

use crate::captions::{OverlayFallbackPlacement, OverlayPlacement};
#[cfg(test)]
use crate::live_chat::LiveChatEventType;
use crate::live_chat::{HighlightMessageEligibility, LiveChatMessage};
use crate::overlay_layout::{OverlayItem, OverlayRect, OverlaySnap};
use crate::protocol::CompositorState;
use crate::state::AppState;

const COMMENT_HIGHLIGHT_TTL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CommentHighlightPhase {
    Idle,
    Live,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommentHighlightState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    pub generation: u64,
    pub phase: CommentHighlightPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Default for CommentHighlightState {
    fn default() -> Self {
        Self {
            session_id: None,
            message_id: None,
            generation: 0,
            phase: CommentHighlightPhase::Idle,
            expires_at: None,
            reason: None,
        }
    }
}

pub type CommentHighlightSlot = Arc<Mutex<CommentHighlightState>>;

pub fn new_comment_highlight_slot() -> CommentHighlightSlot {
    Arc::new(Mutex::new(CommentHighlightState::default()))
}

/// Which canvas corner the highlighted-comment card is anchored to. Wire enum
/// (kebab-case). Deliberately separate from `CaptionOverlayPosition`: captions
/// stay top/bottom centred and never gain corners.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CommentHighlightAnchor {
    TopLeft,
    TopRight,
    /// Default (owner call 2026-09-20): off faces and off the usual top-right
    /// camera bubble; a caption bar on the same edge steps above the card.
    #[default]
    BottomLeft,
    BottomRight,
}

/// How big the card is on the canvas (owner fix list, 2026-12-17): the type,
/// the avatar, the marks, the padding, the corner radius and the width it may
/// take all scale together. Small is the card before the choice existed;
/// Medium is the default, for a streamer who never picked one too.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CommentHighlightSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl CommentHighlightSize {
    /// The card's scale over Small.
    pub fn scale(self) -> f64 {
        match self {
            Self::Small => 1.0,
            Self::Medium => 1.25,
            Self::Large => 1.5,
        }
    }
}

/// The `app_settings` row holding the size. A missing or unreadable row is
/// Medium, so a streamer who never picked gets the default.
pub const COMMENT_HIGHLIGHT_SIZE_KEY: &str = "commentHighlightSize";
/// Event every window receives when the size changes.
pub const COMMENT_HIGHLIGHT_SIZE_EVENT: &str = "comments.highlight.size";

/// `comments.highlight.size.get` / `.set`'s answer and `.set`'s params.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommentHighlightSizeSetting {
    pub size: CommentHighlightSize,
}

pub fn load_comment_highlight_size(database: &crate::storage::Database) -> CommentHighlightSize {
    match database.load_setting::<CommentHighlightSize>(COMMENT_HIGHLIGHT_SIZE_KEY) {
        Ok(Some(size)) => size,
        Ok(None) => CommentHighlightSize::default(),
        Err(error) => {
            tracing::warn!("Could not read the highlight card size; using Medium: {error:#}");
            CommentHighlightSize::default()
        }
    }
}

/// `comments.highlight.size.set`: keep the size and tell every window. The
/// next card is drawn at it.
pub fn set_comment_highlight_size(
    state: &AppState,
    size: CommentHighlightSize,
) -> anyhow::Result<CommentHighlightSizeSetting> {
    state
        .database
        .save_setting(COMMENT_HIGHLIGHT_SIZE_KEY, &size)?;
    let setting = CommentHighlightSizeSetting { size };
    state.emit_event(COMMENT_HIGHLIGHT_SIZE_EVENT, setting);
    Ok(setting)
}

impl From<CommentHighlightAnchor> for OverlayPlacement {
    fn from(anchor: CommentHighlightAnchor) -> Self {
        Self::new(None, anchor)
    }
}

impl From<CommentHighlightAnchor> for OverlayFallbackPlacement {
    fn from(anchor: CommentHighlightAnchor) -> Self {
        Self {
            item: OverlayItem::Highlight,
            snap: OverlaySnap::from(anchor),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetCommentHighlightParams {
    pub session_id: String,
    pub message_id: String,
    /// The renderer's card, the path before plan 260 S1.2: accepted for one
    /// release. Empty or missing: the backend draws the card itself from the
    /// message it holds, at `canvasWidth` x `canvasHeight`.
    #[serde(default)]
    pub png_base64: String,
    /// The stream canvas the card is drawn for (the renderer sized its card
    /// for the same canvas). Required without `pngBase64`.
    #[serde(default)]
    pub canvas_width: Option<u32>,
    #[serde(default)]
    pub canvas_height: Option<u32>,
    /// Plan 225 B6: draw the milestone card for this arrival row instead of
    /// the message's card. Only with the backend's drawing.
    #[serde(default)]
    pub milestone: Option<CommentHighlightMilestone>,
    /// Corner anchor. Missing => `BottomLeft`. The struct intentionally does not
    /// `deny_unknown_fields`: older clients still send the retired
    /// `"position": "top"`, which is accepted and ignored.
    #[serde(default)]
    pub anchor: CommentHighlightAnchor,
    /// The highlight rect for the horizontal canvas (plan 164 overlay
    /// layout). Missing => the `anchor` corner snap.
    #[serde(default)]
    pub rect: Option<OverlayRect>,
    /// The same card rasterized for the vertical simulcast leg's portrait
    /// canvas (see `comments.highlight.canvases`). Missing => the vertical leg
    /// streams without the card; ignored when the session has no vertical leg.
    #[serde(default)]
    pub vertical_png_base64: Option<String>,
    /// The highlight rect for the vertical leg. Missing => the `anchor` snap.
    #[serde(default)]
    pub vertical_rect: Option<OverlayRect>,
    #[cfg(test)]
    #[serde(skip)]
    preparation_blocker: Option<CommentHighlightPreparationBlocker>,
    #[cfg(test)]
    #[serde(skip)]
    commit_blocker: Option<CommentHighlightCommitBlocker>,
}

/// Plan 225 B6's milestone card for an arrival row (`CohostUtteranceMilestone`
/// and the persona's name): the avatar, the name, the milestone and "with
/// <persona>", never the message.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommentHighlightMilestone {
    pub name: String,
    /// "10th stream", "5 in a row", "One year".
    pub label: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
    pub platform: crate::streaming::StreamPlatform,
    #[serde(default)]
    pub persona_name: Option<String>,
}

/// The longest canvas side a card is drawn for (an 8K leg).
const HIGHLIGHT_CANVAS_MAX_SIDE: u32 = 8192;
/// The milestone card's text fields are short labels.
const MILESTONE_TEXT_MAX_CHARS: usize = 200;

#[cfg(test)]
#[derive(Debug, Clone)]
struct CommentHighlightPreparationBlocker {
    entered: Arc<std::sync::atomic::AtomicBool>,
    release: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
}

#[cfg(test)]
impl CommentHighlightPreparationBlocker {
    fn new() -> Self {
        Self {
            entered: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            release: Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new())),
        }
    }

    fn block(&self) {
        use std::sync::atomic::Ordering;

        self.entered.store(true, Ordering::Release);
        let (release, condition) = &*self.release;
        let mut released = release
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while !*released {
            released = condition
                .wait(released)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    fn entered(&self) -> bool {
        self.entered.load(std::sync::atomic::Ordering::Acquire)
    }

    fn release(&self) {
        let (release, condition) = &*self.release;
        *release
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
        condition.notify_all();
    }
}

#[cfg(test)]
#[derive(Debug, Clone)]
struct CommentHighlightCommitBlocker {
    entered: Arc<std::sync::atomic::AtomicBool>,
    released: Arc<std::sync::atomic::AtomicBool>,
    release: Arc<tokio::sync::Notify>,
}

#[cfg(test)]
impl CommentHighlightCommitBlocker {
    fn new() -> Self {
        Self {
            entered: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            released: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            release: Arc::new(tokio::sync::Notify::new()),
        }
    }

    async fn block(&self) {
        use std::sync::atomic::Ordering;

        self.entered.store(true, Ordering::Release);
        while !self.released.load(Ordering::Acquire) {
            self.release.notified().await;
        }
    }

    fn entered(&self) -> bool {
        self.entered.load(std::sync::atomic::Ordering::Acquire)
    }

    fn release(&self) {
        self.released
            .store(true, std::sync::atomic::Ordering::Release);
        self.release.notify_waiters();
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CommentHighlightError {
    #[error("sessionId and messageId, and pngBase64 or the canvas, are required.")]
    InvalidParams,
    #[error("Comment highlighting requires an active livestream.")]
    NotStreaming,
    #[error("The comment belongs to a stale or different livestream session.")]
    WrongSession,
    #[error("The selected comment was not found in the active livestream session.")]
    MessageNotFound,
    #[error("Deleted, system, and moderation events cannot be highlighted.")]
    IneligibleMessage,
    #[error("Comment highlighting is unavailable for this livestream output path.")]
    UnsupportedOutput,
    #[error("The comment highlight image is invalid: {0}")]
    InvalidImage(String),
    /// Plan 224 D9: the runner refused the card (the socket is down, or the
    /// rect is off the canvas).
    #[error("Videorc Cloud did not take the card: {0}")]
    CloudRefused(String),
}

impl CommentHighlightError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidParams => "comments-highlight-invalid",
            Self::NotStreaming => "comments-highlight-not-streaming",
            Self::WrongSession => "comments-highlight-wrong-session",
            Self::MessageNotFound => "comments-highlight-message-not-found",
            Self::IneligibleMessage => "comments-highlight-ineligible-message",
            Self::UnsupportedOutput => "highlight-unavailable",
            Self::InvalidImage(_) => "comments-highlight-invalid",
            Self::CloudRefused(_) => "comments-highlight-cloud-refused",
        }
    }
}

#[derive(Debug, Clone)]
struct HighlightEligibility {
    recording_session_id: Option<String>,
    recording_mode: Option<String>,
    recording_stopping: bool,
    viewer_overlay_available: bool,
    compositor_live: bool,
    message: HighlightMessageEligibility,
}

fn validate_eligibility(
    params: &SetCommentHighlightParams,
    eligibility: &HighlightEligibility,
) -> Result<(), CommentHighlightError> {
    if params.session_id.trim().is_empty() || params.message_id.trim().is_empty() {
        return Err(CommentHighlightError::InvalidParams);
    }

    let Some(recording_session_id) = eligibility.recording_session_id.as_deref() else {
        return Err(CommentHighlightError::NotStreaming);
    };
    if recording_session_id != params.session_id {
        return Err(CommentHighlightError::WrongSession);
    }
    if eligibility.recording_stopping
        || !eligibility
            .recording_mode
            .as_deref()
            .is_some_and(|mode| mode.contains("stream"))
    {
        return Err(CommentHighlightError::NotStreaming);
    }
    if !eligibility.viewer_overlay_available || !eligibility.compositor_live {
        return Err(CommentHighlightError::UnsupportedOutput);
    }
    match eligibility.message {
        HighlightMessageEligibility::Eligible => {}
        HighlightMessageEligibility::WrongSession => {
            return Err(CommentHighlightError::WrongSession);
        }
        HighlightMessageEligibility::Missing => {
            return Err(CommentHighlightError::MessageNotFound);
        }
        HighlightMessageEligibility::Ineligible => {
            return Err(CommentHighlightError::IneligibleMessage);
        }
    }
    Ok(())
}

fn message_eligibility_error(refused: HighlightMessageEligibility) -> CommentHighlightError {
    match refused {
        HighlightMessageEligibility::WrongSession => CommentHighlightError::WrongSession,
        HighlightMessageEligibility::Ineligible => CommentHighlightError::IneligibleMessage,
        HighlightMessageEligibility::Eligible | HighlightMessageEligibility::Missing => {
            CommentHighlightError::MessageNotFound
        }
    }
}

/// Plan 260 S1.2: the backend draws the card the renderer drew (the
/// message's highlight card, or plan 225 B6's milestone card) for the stream
/// canvas and, when the session has one, the vertical leg's, and puts the
/// PNGs where the renderer's went. It refuses first what the install would
/// refuse, in the same order, so nothing is drawn for a card that cannot
/// go on; the install checks again under its locks. Avatars and emotes come
/// from the chat image cache only (the renderer caches them first), never
/// the network: a file not cached draws the monogram or the emote's name.
async fn draw_highlight_cards(
    state: &AppState,
    params: &mut SetCommentHighlightParams,
) -> Result<(), CommentHighlightError> {
    if params.session_id.trim().is_empty() || params.message_id.trim().is_empty() {
        return Err(CommentHighlightError::InvalidParams);
    }
    let side = 1..=HIGHLIGHT_CANVAS_MAX_SIDE;
    let (Some(width), Some(height)) = (params.canvas_width, params.canvas_height) else {
        return Err(CommentHighlightError::InvalidParams);
    };
    if !side.contains(&width) || !side.contains(&height) {
        return Err(CommentHighlightError::InvalidParams);
    }
    if let Some(milestone) = params.milestone.as_ref() {
        let long = |text: &str| text.chars().count() > MILESTONE_TEXT_MAX_CHARS;
        if milestone.label.trim().is_empty()
            || long(&milestone.name)
            || long(&milestone.label)
            || milestone.persona_name.as_deref().is_some_and(long)
        {
            return Err(CommentHighlightError::InvalidParams);
        }
    }
    if let Some(show_id) = crate::cloud_talk_show_room_show_id(state) {
        if params.session_id != show_id {
            return Err(CommentHighlightError::WrongSession);
        }
    } else {
        let eligibility = {
            let recording = state.recording.lock().await;
            let compositor_live =
                state.compositor.lock().await.status.state == CompositorState::Live;
            HighlightEligibility {
                recording_session_id: recording.as_ref().map(|active| active.session_id.clone()),
                recording_mode: recording.as_ref().map(|active| active.mode.clone()),
                recording_stopping: recording
                    .as_ref()
                    .is_some_and(|active| active.stop_requested),
                viewer_overlay_available: recording
                    .as_ref()
                    .is_some_and(|active| active.comment_highlight_available),
                compositor_live,
                message: state
                    .live_chat
                    .lock()
                    .await
                    .highlight_message_eligibility(&params.session_id, &params.message_id),
            }
        };
        validate_eligibility(params, &eligibility)?;
    }
    let message = state
        .live_chat
        .lock()
        .await
        .highlight_message(&params.session_id, &params.message_id)
        .map_err(message_eligibility_error)?;
    let vertical = comment_highlight_canvases(state)
        .await
        .vertical
        .map(|canvas| (canvas.width, canvas.height));
    let cache = state.chat_images.clone();
    let milestone = params.milestone.clone();
    let scale = load_comment_highlight_size(&state.database).scale();
    // A talk show's runner fits a card sent without a rect into its own
    // default place, so that card keeps no rect; everywhere else the card
    // wraps to, and is blitted into, its rect at the size.
    let talk_show = crate::cloud_talk_show_room_show_id(state).is_some();
    let stream = card_canvas(
        (width, height),
        params.rect,
        params.anchor,
        scale,
        talk_show,
    );
    params.rect = stream.rect;
    let vertical = vertical.map(|canvas| {
        let card = card_canvas(
            canvas,
            params.vertical_rect,
            params.anchor,
            scale,
            talk_show,
        );
        params.vertical_rect = card.rect;
        card
    });
    let (horizontal, vertical) = tokio::task::spawn_blocking(move || {
        draw_card_pngs(
            &cache,
            &message,
            milestone.as_ref(),
            scale,
            stream,
            vertical,
        )
    })
    .await
    .map_err(|error| {
        CommentHighlightError::InvalidImage(format!("the card drawing task stopped: {error}"))
    })?
    .map_err(|error| CommentHighlightError::InvalidImage(format!("{error:#}")))?;
    params.png_base64 = horizontal;
    params.vertical_png_base64 = vertical;
    Ok(())
}

/// One canvas a card is drawn for.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CardCanvas {
    canvas: (u32, u32),
    /// The rect at the size: the card wraps to its width.
    rect: Option<OverlayRect>,
    /// The tallest the drawn card may be, in canvas pixels.
    max_height_px: Option<f64>,
}

/// The card's canvas at a size: the placed rect (or the anchor's corner when
/// none was sent) widened by the size inside the safe area, and the height
/// left to it. A talk show's card sent without a rect keeps none.
fn card_canvas(
    canvas: (u32, u32),
    rect: Option<OverlayRect>,
    anchor: CommentHighlightAnchor,
    scale: f64,
    keep_missing_rect: bool,
) -> CardCanvas {
    use crate::overlay_layout::{OverlayOrientation, highlight_card_bounds, overlay_snap_rect};
    if rect.is_none() && keep_missing_rect {
        return CardCanvas {
            canvas,
            rect: None,
            max_height_px: None,
        };
    }
    let orientation = OverlayOrientation::for_canvas(canvas.0, canvas.1);
    let placed = rect.unwrap_or_else(|| {
        overlay_snap_rect(
            OverlayItem::Highlight,
            orientation,
            OverlaySnap::from(anchor),
        )
    });
    let bounds = highlight_card_bounds(placed, orientation, scale);
    CardCanvas {
        canvas,
        rect: Some(bounds.rect),
        max_height_px: Some((bounds.max_height * f64::from(canvas.1)).floor()),
    }
}

/// Blocking: one card per canvas as base64 PNGs (what the renderer sent),
/// the images decoded once for both.
fn draw_card_pngs(
    cache: &crate::chat_images::ChatImages,
    message: &LiveChatMessage,
    milestone: Option<&CommentHighlightMilestone>,
    scale: f64,
    stream: CardCanvas,
    vertical: Option<CardCanvas>,
) -> anyhow::Result<(String, Option<String>)> {
    use crate::overlay_raster::{
        self, DecodedImages, MilestoneCardState, OverlayImages, OverlayState, WantedImages,
    };
    use base64::Engine as _;

    let card = |CardCanvas {
                    canvas,
                    rect,
                    max_height_px,
                }: CardCanvas| match milestone {
        Some(milestone) => OverlayState::Milestone(MilestoneCardState {
            name: milestone.name.clone(),
            label: milestone.label.clone(),
            persona_name: milestone.persona_name.clone(),
            avatar_url: milestone.avatar_url.clone(),
            platform: milestone.platform,
            canvas_width: canvas.0,
            canvas_height: canvas.1,
            rect,
            scale,
        }),
        None => OverlayState::Highlight(overlay_raster::highlight_card(
            message,
            canvas,
            rect,
            scale,
            max_height_px,
        )),
    };
    let stream_card = card(stream);
    let wanted = stream_card.wanted_images();
    let images = OverlayImages {
        avatars: DecodedImages::load(wanted.avatars.iter().map(String::as_str), |url| {
            cache.read_cached_avatar(url)
        }),
        emotes: DecodedImages::load(wanted.emotes.iter().map(String::as_str), |url| {
            cache.read_cached_avatar(&WantedImages::emote_file_url(url))
        }),
    };
    let draw = |state: &OverlayState| -> anyhow::Result<String> {
        let image = overlay_raster::render_with_images(state, &images)
            .ok_or_else(|| anyhow::anyhow!("the card has no room on its canvas"))?;
        Ok(base64::engine::general_purpose::STANDARD.encode(overlay_raster::encode_png(&image)?))
    };
    let horizontal = draw(&stream_card)?;
    let vertical = vertical.map(|canvas| draw(&card(canvas))).transpose()?;
    Ok((horizontal, vertical))
}

fn next_generation(generation: u64) -> u64 {
    generation.wrapping_add(1).max(1)
}

fn emit_state(state: &AppState, highlight: &CommentHighlightState) {
    // Plan 168 S-C3: the Buddy looks at the card while it shows (the card's
    // rect per leg reaches the animator with every frame).
    state.buddy_sprite.notify(match highlight.phase {
        CommentHighlightPhase::Live => crate::buddy_animator::BuddyAnimatorEvent::HighlightLive {
            ttl_seconds: highlight_ttl_seconds(highlight),
        },
        CommentHighlightPhase::Idle | CommentHighlightPhase::Failed => {
            crate::buddy_animator::BuddyAnimatorEvent::HighlightIdle
        }
    });
    state.emit_event("comments.highlight.status", highlight.clone());
}

/// Seconds the live card has left, from its `expires_at` (the full TTL when
/// that is missing or unreadable).
fn highlight_ttl_seconds(highlight: &CommentHighlightState) -> f64 {
    highlight
        .expires_at
        .as_deref()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map(|at| (at.with_timezone(&Utc) - Utc::now()).num_milliseconds() as f64 / 1000.0)
        .filter(|seconds| *seconds > 0.0)
        .unwrap_or(COMMENT_HIGHLIGHT_TTL.as_secs_f64())
}

pub async fn comment_highlight_status(state: &AppState) -> CommentHighlightState {
    state.comment_highlight.lock().await.clone()
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommentHighlightCanvas {
    pub width: u32,
    pub height: u32,
}

/// Which extra canvases the active session burns the card on, so the renderer
/// knows to rasterize a second card. Today only the vertical simulcast leg.
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommentHighlightCanvases {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertical: Option<CommentHighlightCanvas>,
}

pub async fn comment_highlight_canvases(state: &AppState) -> CommentHighlightCanvases {
    if crate::cloud_talk_show_room_show_id(state).is_some() {
        return CommentHighlightCanvases {
            vertical: Some(CommentHighlightCanvas {
                width: 1080,
                height: 1920,
            }),
        };
    }
    let recording = state.recording.lock().await;
    CommentHighlightCanvases {
        vertical: recording
            .as_ref()
            .and_then(|active| active.comment_highlight_vertical_canvas)
            .map(|(width, height)| CommentHighlightCanvas { width, height }),
    }
}

pub async fn set_comment_highlight(
    state: &AppState,
    params: SetCommentHighlightParams,
) -> Result<CommentHighlightState, CommentHighlightError> {
    set_comment_highlight_with_ttl(state, params, COMMENT_HIGHLIGHT_TTL).await
}

async fn set_comment_highlight_with_ttl(
    state: &AppState,
    mut params: SetCommentHighlightParams,
    ttl: Duration,
) -> Result<CommentHighlightState, CommentHighlightError> {
    // Plan 260 S1.2: without the renderer's PNG the backend draws the card
    // (and the vertical leg's) itself; the rest of the path is unchanged.
    if params.png_base64.trim().is_empty() {
        draw_highlight_cards(state, &mut params).await?;
    }
    if params.session_id.trim().is_empty()
        || params.message_id.trim().is_empty()
        || params.png_base64.trim().is_empty()
    {
        return Err(CommentHighlightError::InvalidParams);
    }

    let png_base64 = std::mem::take(&mut params.png_base64);
    let vertical_png_base64 = params
        .vertical_png_base64
        .take()
        .filter(|value| !value.trim().is_empty());
    // Plan 224 D9 (C-G7): in a talk show on air the desktop composes nothing
    // for the stream; the PNG and its rect go to the runner's `card` slot
    // with the same ten-second life, and the state keeps its shape so the
    // renderer's "On stream" reads as today.
    if let Some(show_id) = crate::cloud_talk_show_room_show_id(state) {
        return set_talk_show_highlight(
            state,
            &show_id,
            params,
            png_base64,
            vertical_png_base64,
            ttl,
        )
        .await;
    }
    #[cfg(test)]
    let preparation_blocker = params.preparation_blocker.take();
    #[cfg(test)]
    let commit_blocker = params.commit_blocker.take();
    // Decode and BGRA conversion are the only unbounded-CPU portion of this
    // command. They must finish before recording -> highlight lifecycle locks
    // are acquired, otherwise Stop cannot publish its finalization intent.
    let prepared = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        if let Some(blocker) = preparation_blocker.as_ref() {
            blocker.block();
        }
        let horizontal = crate::captions::prepare_caption_overlay(&png_base64)?;
        let vertical = vertical_png_base64
            .as_deref()
            .map(crate::captions::prepare_caption_overlay)
            .transpose()?;
        anyhow::Ok(PreparedHighlight {
            horizontal,
            vertical,
        })
    })
    .await
    .map_err(|error| {
        CommentHighlightError::InvalidImage(format!("overlay preparation task stopped: {error}"))
    })?
    .map_err(|error| CommentHighlightError::InvalidImage(error.to_string()))?;

    #[cfg(test)]
    if let Some(blocker) = commit_blocker.as_ref() {
        blocker.block().await;
    }

    // Keep the recording guard through the bounded commit fence and Arc swap.
    // Stop takes recording -> highlight-commit too, so it cannot clear the old
    // card and then race a new install onto a stopping session.
    let recording = state.recording.lock().await;
    let _commit = state.comment_highlight_commit.lock().await;
    // Hold compositor authority through the install itself. A Live ->
    // non-Live transition can therefore either happen first (and reject this
    // request) or happen afterward and clear it through the same commit fence.
    let compositor = state.compositor.lock().await;
    let compositor_live = compositor.status.state == CompositorState::Live;
    let message = state
        .live_chat
        .lock()
        .await
        .highlight_message_eligibility(&params.session_id, &params.message_id);
    let eligibility = HighlightEligibility {
        recording_session_id: recording.as_ref().map(|active| active.session_id.clone()),
        recording_mode: recording.as_ref().map(|active| active.mode.clone()),
        recording_stopping: recording
            .as_ref()
            .is_some_and(|active| active.stop_requested),
        viewer_overlay_available: recording
            .as_ref()
            .is_some_and(|active| active.comment_highlight_available),
        compositor_live,
        message,
    };
    validate_eligibility(&params, &eligibility)?;
    let session_has_vertical_leg = recording
        .as_ref()
        .is_some_and(|active| active.comment_highlight_vertical_canvas.is_some());
    let prepared = PreparedHighlight {
        vertical: prepared.vertical.filter(|_| session_has_vertical_leg),
        ..prepared
    };
    let anchor = params.anchor;
    let vertical_card = prepared.vertical.is_some();

    let mut highlight = state.comment_highlight.lock().await;
    let snapshot = install_validated_highlight(state, &mut highlight, params, prepared, ttl);
    let generation = snapshot.generation;
    emit_state(state, &snapshot);
    tracing::info!(
        session = snapshot.session_id.as_deref().unwrap_or_default(),
        generation,
        ?anchor,
        vertical_card,
        session_has_vertical_leg,
        "comment highlight on stream"
    );
    drop(highlight);
    drop(compositor);
    drop(_commit);
    drop(recording);

    schedule_expiry(state.clone(), generation, ttl);
    Ok(snapshot)
}

/// The card's rect when the renderer sent none: the bottom-left corner's
/// default, normalized (the runner fits the PNG inside, centred).
const TALK_SHOW_CARD_DEFAULT_RECT: crate::cloud_talk::CloudOverlayRect =
    crate::cloud_talk::CloudOverlayRect {
        x: 0.04,
        y: 0.60,
        w: 0.44,
        h: 0.36,
    };

fn talk_show_overlay_rect(rect: Option<OverlayRect>) -> crate::cloud_talk::CloudOverlayRect {
    rect.map(|rect| crate::cloud_talk::CloudOverlayRect {
        x: rect.x,
        y: rect.y,
        w: rect.w,
        h: rect.h,
    })
    .filter(crate::cloud_talk::CloudOverlayRect::is_valid)
    .unwrap_or(TALK_SHOW_CARD_DEFAULT_RECT)
}

/// Plan 224 D9: the card on a talk show. Eligibility is the show's (its id
/// is the chat's session; the message must be the show's and eligible), the
/// PNGs go to the runner per orientation, and the state is installed with
/// the same generation and expiry as the compositor path.
async fn set_talk_show_highlight(
    state: &AppState,
    show_id: &str,
    params: SetCommentHighlightParams,
    png_base64: String,
    vertical_png_base64: Option<String>,
    ttl: Duration,
) -> Result<CommentHighlightState, CommentHighlightError> {
    use crate::cloud_talk::{CloudOverlayOrientation, CloudOverlaySlot};
    let expected_generation = state.comment_highlight.lock().await.generation;
    let expected_room_generation = crate::cloud_show::lock(&state.cloud_show).generation;
    if params.session_id != show_id {
        return Err(CommentHighlightError::WrongSession);
    }
    let message = state
        .live_chat
        .lock()
        .await
        .highlight_message_eligibility(&params.session_id, &params.message_id);
    match message {
        HighlightMessageEligibility::Eligible => {}
        HighlightMessageEligibility::WrongSession => {
            return Err(CommentHighlightError::WrongSession);
        }
        HighlightMessageEligibility::Missing => {
            return Err(CommentHighlightError::MessageNotFound);
        }
        HighlightMessageEligibility::Ineligible => {
            return Err(CommentHighlightError::IneligibleMessage);
        }
    }
    let Some(context) = crate::cloud_context(state) else {
        return Err(CommentHighlightError::UnsupportedOutput);
    };
    let png = png_base64.clone();
    let vertical = vertical_png_base64.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        anyhow::Ok(PreparedHighlight {
            horizontal: crate::captions::prepare_caption_overlay(&png)?,
            vertical: vertical
                .as_deref()
                .map(crate::captions::prepare_caption_overlay)
                .transpose()?,
        })
    })
    .await
    .map_err(|error| CommentHighlightError::InvalidImage(error.to_string()))?
    .map_err(|error| CommentHighlightError::InvalidImage(error.to_string()))?;
    let ttl_seconds = Some(ttl.as_secs().max(1));
    // Managed output switches and consent are enforced by S9's targeted
    // snapshots. Never broadcast a record-only/hidden card on the legacy topic.
    if !crate::cloud_graphics::managed_room(state) {
        context
            .set_overlay(
                CloudOverlaySlot::Card,
                CloudOverlayOrientation::H,
                &png_base64,
                talk_show_overlay_rect(params.rect),
                ttl_seconds,
            )
            .await
            .map_err(CommentHighlightError::CloudRefused)?;
        if let Some(vertical) = vertical_png_base64.as_deref()
            && let Err(problem) = context
                .set_overlay(
                    CloudOverlaySlot::Card,
                    CloudOverlayOrientation::V,
                    vertical,
                    talk_show_overlay_rect(params.vertical_rect),
                    ttl_seconds,
                )
                .await
        {
            tracing::warn!("The vertical card did not reach Videorc Cloud: {problem}");
        }
    }
    let _commit = state.comment_highlight_commit.lock().await;
    let message = state
        .live_chat
        .lock()
        .await
        .highlight_message_eligibility(&params.session_id, &params.message_id);
    if !matches!(message, HighlightMessageEligibility::Eligible) {
        return Err(CommentHighlightError::IneligibleMessage);
    }
    let mut highlight = state.comment_highlight.lock().await;
    if highlight.generation != expected_generation {
        return Ok(highlight.clone());
    }
    let runtime = crate::cloud_show::lock(&state.cloud_show);
    if runtime.generation != expected_room_generation
        || runtime.talk_show_room_show_id().as_deref() != Some(show_id)
    {
        return Err(CommentHighlightError::WrongSession);
    }
    let snapshot = install_validated_highlight(state, &mut highlight, params, prepared, ttl);
    let generation = snapshot.generation;
    drop(runtime);
    emit_state(state, &snapshot);
    tracing::info!(
        show = show_id,
        generation,
        vertical_card = vertical_png_base64.is_some(),
        "comment highlight on the talk show's stream"
    );
    drop(highlight);
    drop(_commit);
    schedule_expiry(state.clone(), generation, ttl);
    Ok(snapshot)
}

/// Install and publish the already-decoded overlay as one bounded synchronous
/// critical section. Preparation failure returned before these locks preserves
/// both the old pixels and the matching generation/state.
struct PreparedHighlight {
    horizontal: crate::captions::PreparedCaptionOverlay,
    vertical: Option<crate::captions::PreparedCaptionOverlay>,
}

fn install_validated_highlight(
    state: &AppState,
    highlight: &mut CommentHighlightState,
    params: SetCommentHighlightParams,
    prepared: PreparedHighlight,
    ttl: Duration,
) -> CommentHighlightState {
    crate::captions::install_prepared_caption_overlay(
        &state.highlight_overlay,
        prepared.horizontal,
        OverlayPlacement::new(params.rect, params.anchor),
    );
    // A replacement without a vertical raster must not leave the previous
    // card on the vertical leg.
    match prepared.vertical {
        Some(vertical) => {
            crate::captions::install_prepared_caption_overlay(
                &state.simulcast_highlight_overlay,
                vertical,
                OverlayPlacement::new(params.vertical_rect, params.anchor),
            );
        }
        None => {
            crate::captions::clear_caption_overlay(&state.simulcast_highlight_overlay);
        }
    }

    let generation = next_generation(highlight.generation);
    let expires_at =
        Utc::now() + ChronoDuration::from_std(ttl).unwrap_or_else(|_| ChronoDuration::seconds(10));
    *highlight = CommentHighlightState {
        session_id: Some(params.session_id),
        message_id: Some(params.message_id),
        generation,
        phase: CommentHighlightPhase::Live,
        expires_at: Some(expires_at.to_rfc3339()),
        reason: None,
    };
    highlight.clone()
}

fn schedule_expiry(state: AppState, generation: u64, ttl: Duration) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        tokio::time::sleep(ttl).await;
        let _ = expire_generation(&state, generation).await;
    })
}

async fn expire_generation(state: &AppState, generation: u64) -> bool {
    let _commit = state.comment_highlight_commit.lock().await;
    let mut highlight = state.comment_highlight.lock().await;
    if highlight.phase != CommentHighlightPhase::Live || highlight.generation != generation {
        return false;
    }

    clear_highlight_overlays(state);
    *highlight = CommentHighlightState {
        generation: next_generation(highlight.generation),
        reason: Some("expired".to_string()),
        ..CommentHighlightState::default()
    };
    let snapshot = highlight.clone();
    drop(highlight);
    emit_state(state, &snapshot);
    tracing::info!(generation, "comment highlight expired");
    true
}

async fn clear_internal(
    state: &AppState,
    expected_session_id: Option<&str>,
    expected_message_id: Option<&str>,
    reason: &str,
) -> CommentHighlightState {
    let _commit = state.comment_highlight_commit.lock().await;
    clear_internal_under_commit_fence(state, expected_session_id, expected_message_id, reason).await
}

async fn clear_internal_under_commit_fence(
    state: &AppState,
    expected_session_id: Option<&str>,
    expected_message_id: Option<&str>,
    reason: &str,
) -> CommentHighlightState {
    let mut highlight = state.comment_highlight.lock().await;
    if expected_session_id.is_some() && highlight.session_id.as_deref() != expected_session_id {
        return highlight.clone();
    }
    if expected_message_id.is_some() && highlight.message_id.as_deref() != expected_message_id {
        return highlight.clone();
    }

    let overlay_active = crate::captions::current_caption_overlay(&state.highlight_overlay)
        .is_some()
        || crate::captions::current_caption_overlay(&state.simulcast_highlight_overlay).is_some();
    if highlight.phase == CommentHighlightPhase::Idle
        && highlight.session_id.is_none()
        && highlight.message_id.is_none()
        && !overlay_active
    {
        return highlight.clone();
    }

    clear_highlight_overlays(state);
    *highlight = CommentHighlightState {
        generation: next_generation(highlight.generation),
        reason: Some(reason.to_string()),
        ..CommentHighlightState::default()
    };
    let snapshot = highlight.clone();
    drop(highlight);
    emit_state(state, &snapshot);
    tracing::info!(reason, "comment highlight cleared");
    snapshot
}

fn clear_highlight_overlays(state: &AppState) {
    crate::captions::clear_caption_overlay(&state.highlight_overlay);
    crate::captions::clear_caption_overlay(&state.simulcast_highlight_overlay);
    // Plan 224 D9: the runner's card goes too (its TTL would clear it; a
    // click or an expiry clears it now). Off the locks: best effort.
    if crate::cloud_talk_show_room_show_id(state).is_some()
        && let Some(context) = crate::cloud_context(state)
    {
        tokio::spawn(async move {
            use crate::cloud_talk::{CloudOverlayOrientation, CloudOverlaySlot};
            for orientation in [CloudOverlayOrientation::H, CloudOverlayOrientation::V] {
                if let Err(problem) = context
                    .clear_overlay(CloudOverlaySlot::Card, orientation)
                    .await
                {
                    tracing::debug!("The card clear did not reach Videorc Cloud: {problem}");
                }
            }
        });
    }
}

/// Explicit user action: clear whichever comment is currently on stream.
pub async fn clear_comment_highlight(state: &AppState) -> CommentHighlightState {
    clear_internal(state, None, None, "cleared").await
}

/// New-session boundary: clear any state or legacy overlay left by the prior
/// session and invalidate its expiry generation.
pub async fn clear_comment_highlight_for_session_start(state: &AppState) -> CommentHighlightState {
    clear_internal(state, None, None, "session-start").await
}

/// End one specific session without letting a late monitor task clear a newer
/// session's highlight.
pub async fn clear_comment_highlight_for_session_end(
    state: &AppState,
    session_id: &str,
) -> CommentHighlightState {
    clear_internal(state, Some(session_id), None, "session-ended").await
}

/// Tombstone delivery already owns `comment_highlight_commit` while it checks
/// the authoritative live-chat generation. Re-entering the mutex here would
/// deadlock, so this narrow helper makes the required ownership explicit.
pub(crate) async fn clear_comment_highlight_for_message_under_commit_fence(
    state: &AppState,
    session_id: &str,
    message_id: &str,
) -> CommentHighlightState {
    clear_internal_under_commit_fence(state, Some(session_id), Some(message_id), "message-deleted")
        .await
}

/// Clear a viewer card only when the compositor is authoritatively non-Live.
/// A stale stop completion cannot clear a card installed on a replacement run.
pub(crate) async fn invalidate_comment_highlight_for_compositor_non_live(
    state: &AppState,
    reason: &str,
) -> CommentHighlightState {
    let _commit = state.comment_highlight_commit.lock().await;
    if state.compositor.lock().await.status.state == CompositorState::Live {
        return state.comment_highlight.lock().await.clone();
    }
    clear_internal_under_commit_fence(state, None, None, reason).await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::captions::CaptionOverlayPosition;
    use tokio::sync::broadcast;

    use crate::live_chat::LiveChatMessageFragment;
    use crate::storage::Database;
    use crate::streaming::StreamPlatform;

    const TEST_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

    fn test_state() -> AppState {
        let (events, _) = broadcast::channel(16);
        AppState::new(
            "test-token".to_string(),
            1234,
            events,
            Database::open_in_memory_for_tests(),
        )
    }

    fn persist_session(state: &AppState, session_id: &str) {
        state
            .database
            .create_session(&crate::storage::NewSession {
                id: session_id.to_string(),
                title: "Comment highlight test".to_string(),
                started_at: "2026-07-10T10:00:00Z".to_string(),
                mode: "record+stream".to_string(),
                output_path: None,
                container: Some("mkv".to_string()),
                stream_preset: None,
                sources: serde_json::from_str("{}").unwrap(),
                layout: crate::protocol::default_layout_settings(),
                output: serde_json::from_value(serde_json::json!({
                    "recordEnabled": true,
                    "streamEnabled": true,
                    "video": {
                        "preset": "tutorial-1080p30",
                        "width": 1920,
                        "height": 1080,
                        "fps": 30,
                        "bitrateKbps": 6000
                    },
                    "rtmp": { "preset": "custom", "serverUrl": "", "streamKey": "" }
                }))
                .unwrap(),
            })
            .unwrap();
    }

    fn message(event_type: LiveChatEventType, is_deleted: bool) -> LiveChatMessage {
        LiveChatMessage {
            id: "session-1:x:x-target:message-1".to_string(),
            provider_message_id: "message-1".to_string(),
            platform: StreamPlatform::X,
            target_id: Some("x-target".to_string()),
            session_id: "session-1".to_string(),
            author_id: Some("viewer-1".to_string()),
            author_name: "Viewer".to_string(),
            author_avatar_url: None,
            author_badges: Vec::new(),
            author_roles: Vec::new(),
            published_at: "2026-07-10T10:00:00Z".to_string(),
            received_at: "2026-07-10T10:00:00Z".to_string(),
            message_text: "Highlight me".to_string(),
            fragments: Vec::<LiveChatMessageFragment>::new(),
            event_type,
            amount_text: None,
            is_deleted,
            raw_provider_type: Some("x-chat".to_string()),
            details: None,
            reply: None,
            first_message: false,
            first_in_session: false,
            arrival: None,
            author_handle: None,
            author_affiliation: None,
            author_verified: None,
        }
    }

    fn params() -> SetCommentHighlightParams {
        SetCommentHighlightParams {
            session_id: "session-1".to_string(),
            message_id: "session-1:x:x-target:message-1".to_string(),
            png_base64: TEST_PNG.to_string(),
            canvas_width: None,
            canvas_height: None,
            milestone: None,
            anchor: CommentHighlightAnchor::default(),
            rect: None,
            vertical_png_base64: None,
            vertical_rect: None,
            preparation_blocker: None,
            commit_blocker: None,
        }
    }

    /// Owner fix list, 2026-12-17 (coordinator call): Medium for a streamer
    /// who never picked, existing streamers included; a pick is kept.
    #[test]
    fn the_card_size_defaults_to_medium_and_keeps_a_pick() {
        let state = test_state();
        assert_eq!(
            load_comment_highlight_size(&state.database),
            CommentHighlightSize::Medium
        );
        let mut events = state.events.subscribe();
        let saved = set_comment_highlight_size(&state, CommentHighlightSize::Large).unwrap();
        assert_eq!(saved.size, CommentHighlightSize::Large);
        assert_eq!(
            load_comment_highlight_size(&state.database),
            CommentHighlightSize::Large
        );
        let event = events.try_recv().expect("the size change is announced");
        assert_eq!(event.event, COMMENT_HIGHLIGHT_SIZE_EVENT);
        assert_eq!(event.payload, serde_json::json!({ "size": "large" }));
        // A row nobody can read is Medium, never an error.
        state
            .database
            .save_setting(COMMENT_HIGHLIGHT_SIZE_KEY, &serde_json::json!("huge"))
            .unwrap();
        assert_eq!(
            load_comment_highlight_size(&state.database),
            CommentHighlightSize::Medium
        );
        // The wire: `{size}` in kebab case, nothing else.
        for (wire, size) in [
            ("small", CommentHighlightSize::Small),
            ("medium", CommentHighlightSize::Medium),
            ("large", CommentHighlightSize::Large),
        ] {
            let parsed: CommentHighlightSizeSetting =
                serde_json::from_value(serde_json::json!({ "size": wire })).unwrap();
            assert_eq!(parsed.size, size);
        }
        for refused in [
            serde_json::json!({ "size": "huge" }),
            serde_json::json!({ "size": "small", "extra": true }),
        ] {
            assert!(serde_json::from_value::<CommentHighlightSizeSetting>(refused).is_err());
        }
        assert_eq!(CommentHighlightSize::Small.scale(), 1.0);
        assert!(CommentHighlightSize::Small.scale() < CommentHighlightSize::Medium.scale());
        assert!(CommentHighlightSize::Medium.scale() < CommentHighlightSize::Large.scale());
    }

    /// The drawn card's body on its canvas after the compositor's blit,
    /// `(left, top, right, bottom)` in canvas pixels, and the bitmap's size.
    fn drawn_card(
        message: &LiveChatMessage,
        canvas: (u32, u32),
        rect: Option<OverlayRect>,
        size: CommentHighlightSize,
    ) -> ((f64, f64, f64, f64), (u32, u32)) {
        use crate::overlay_raster::{self, OverlayImages, OverlayState};
        let card = card_canvas(
            canvas,
            rect,
            CommentHighlightAnchor::BottomLeft,
            size.scale(),
            false,
        );
        let state = OverlayState::Highlight(overlay_raster::highlight_card(
            message,
            canvas,
            card.rect,
            size.scale(),
            card.max_height_px,
        ));
        let image = overlay_raster::render_with_images(&state, &OverlayImages::default())
            .expect("the card draws");
        let (width, height) = (image.width, image.height);
        let (source_left, dest_left, dest_top, _) = crate::overlay_layout::overlay_blit_layout(
            width as usize,
            height as usize,
            canvas.0 as usize,
            canvas.1 as usize,
            card.rect.unwrap(),
            0,
        );
        // The shadow margin around the card (`highlight::render`).
        let text_font_px = (f64::from(canvas.0.max(canvas.1)) / 48.0 * size.scale())
            .round()
            .max((20.0 * size.scale()).round());
        let pad = (text_font_px * 0.6).round();
        let left = dest_left as f64 - source_left as f64 + pad;
        let top = dest_top as f64 + pad;
        let body = (
            left,
            top,
            left + f64::from(width) - 2.0 * pad,
            top + f64::from(height) - 2.0 * pad,
        );
        (body, (width, height))
    }

    /// Owner fix list, 2026-12-17: a long message on every size wraps and
    /// stays inside the canvas safe area on 16:9 and 9:16, from every
    /// corner, and each size draws a bigger card than the one before.
    #[test]
    fn a_long_message_on_a_large_card_stays_inside_the_safe_area() {
        use crate::overlay_layout::{OverlayOrientation, overlay_safe_margins, overlay_snap_rect};
        let mut long = message(LiveChatEventType::Message, false);
        long.message_text = "This is a very long chat message that keeps going and going so \
            that it has to wrap over several lines on the card, and then some more words \
            after that so the third line is cut with an ellipsis at the end of the card"
            .to_string();
        for canvas in [(1920, 1080), (1080, 1920), (1280, 720), (720, 1280)] {
            let orientation = OverlayOrientation::for_canvas(canvas.0, canvas.1);
            let (side, top, bottom) = overlay_safe_margins(orientation);
            let (w, h) = (f64::from(canvas.0), f64::from(canvas.1));
            for snap in [
                OverlaySnap::TopLeft,
                OverlaySnap::TopRight,
                OverlaySnap::BottomLeft,
                OverlaySnap::BottomRight,
            ] {
                let rect = overlay_snap_rect(OverlayItem::Highlight, orientation, snap);
                let mut last = (0, 0);
                for size in [
                    CommentHighlightSize::Small,
                    CommentHighlightSize::Medium,
                    CommentHighlightSize::Large,
                ] {
                    let ((left, card_top, right, card_bottom), drawn) =
                        drawn_card(&long, canvas, Some(rect), size);
                    let at = format!("{canvas:?} {snap:?} {size:?}");
                    assert!(left >= (side * w).floor() - 1.0, "{at}: left {left}");
                    assert!(
                        right <= ((1.0 - side) * w).ceil() + 1.0,
                        "{at}: right {right}"
                    );
                    assert!(card_top >= (top * h).floor() - 1.0, "{at}: top {card_top}");
                    assert!(
                        card_bottom <= ((1.0 - bottom) * h).ceil() + 1.0,
                        "{at}: bottom {card_bottom}"
                    );
                    assert!(drawn.1 > last.1, "{at}: taller than the size before");
                    last = drawn;
                }
            }
        }
    }

    /// A big card in a rect with little room gives up lines, never the safe
    /// area.
    #[test]
    fn a_big_card_short_of_room_drops_lines_to_fit() {
        use crate::overlay_layout::{OverlayOrientation, overlay_safe_margins};
        let mut long = message(LiveChatEventType::Message, false);
        long.message_text = "word ".repeat(80);
        // It hugs the bottom, its bottom just past the middle of the canvas.
        let rect = OverlayRect::new(0.0225, 0.49, 0.6, 0.02);
        assert!(rect.bottom_gravity());
        let (_, top, _) = overlay_safe_margins(OverlayOrientation::Horizontal);
        let ((_, card_top, _, _), cramped) =
            drawn_card(&long, (1920, 1080), Some(rect), CommentHighlightSize::Large);
        assert!(card_top >= (top * 1080.0).floor() - 1.0, "top {card_top}");
        let (_, roomy) = drawn_card(&long, (1920, 1080), None, CommentHighlightSize::Large);
        assert!(cramped.1 < roomy.1, "fewer lines: {cramped:?} vs {roomy:?}");
    }

    #[test]
    fn set_params_anchor_defaults_to_bottom_left_and_parses_every_corner() {
        let base = serde_json::json!({
            "sessionId": "session-1",
            "messageId": "message-1",
            "pngBase64": TEST_PNG,
        });
        let missing: SetCommentHighlightParams = serde_json::from_value(base.clone()).unwrap();
        assert_eq!(missing.anchor, CommentHighlightAnchor::BottomLeft);

        for (wire, anchor) in [
            ("top-left", CommentHighlightAnchor::TopLeft),
            ("top-right", CommentHighlightAnchor::TopRight),
            ("bottom-left", CommentHighlightAnchor::BottomLeft),
            ("bottom-right", CommentHighlightAnchor::BottomRight),
        ] {
            let mut value = base.clone();
            value["anchor"] = serde_json::json!(wire);
            let parsed: SetCommentHighlightParams = serde_json::from_value(value).unwrap();
            assert_eq!(parsed.anchor, anchor, "{wire}");
            assert_eq!(
                serde_json::to_value(anchor).unwrap(),
                serde_json::json!(wire)
            );
        }

        let mut unknown = base.clone();
        unknown["anchor"] = serde_json::json!("center");
        assert!(serde_json::from_value::<SetCommentHighlightParams>(unknown).is_err());
    }

    #[test]
    fn set_params_accept_and_ignore_the_retired_position_field() {
        for legacy in ["top", "bottom"] {
            let parsed: SetCommentHighlightParams = serde_json::from_value(serde_json::json!({
                "sessionId": "session-1",
                "messageId": "message-1",
                "pngBase64": TEST_PNG,
                "position": legacy,
            }))
            .unwrap();
            assert_eq!(
                parsed.anchor,
                CommentHighlightAnchor::BottomLeft,
                "{legacy}"
            );
        }
    }

    #[test]
    fn anchors_map_to_corner_snaps() {
        for (anchor, snap) in [
            (CommentHighlightAnchor::TopLeft, OverlaySnap::TopLeft),
            (CommentHighlightAnchor::TopRight, OverlaySnap::TopRight),
            (CommentHighlightAnchor::BottomLeft, OverlaySnap::BottomLeft),
            (
                CommentHighlightAnchor::BottomRight,
                OverlaySnap::BottomRight,
            ),
        ] {
            assert_eq!(
                OverlayFallbackPlacement::from(anchor),
                OverlayFallbackPlacement {
                    item: OverlayItem::Highlight,
                    snap,
                }
            );
        }
    }

    #[test]
    fn validated_install_carries_the_anchor_into_the_overlay_slot() {
        let state = test_state();
        let mut highlight = CommentHighlightState::default();
        let mut params = params();
        params.anchor = CommentHighlightAnchor::BottomRight;
        let prepared = PreparedHighlight {
            horizontal: crate::captions::prepare_caption_overlay(TEST_PNG).unwrap(),
            vertical: None,
        };
        let installed = install_validated_highlight(
            &state,
            &mut highlight,
            params,
            prepared,
            Duration::from_secs(10),
        );
        assert_eq!(installed.phase, CommentHighlightPhase::Live);
        let overlay = crate::captions::current_caption_overlay(&state.highlight_overlay).unwrap();
        assert_eq!(
            overlay.placement,
            OverlayPlacement::new(None, CommentHighlightAnchor::BottomRight)
        );
        assert_eq!(
            overlay.blit_rect(1920, 1080),
            crate::overlay_layout::overlay_snap_rect(
                OverlayItem::Highlight,
                crate::overlay_layout::OverlayOrientation::Horizontal,
                OverlaySnap::BottomRight
            )
        );
    }

    #[test]
    fn vertical_card_installs_beside_the_horizontal_one_and_never_outlives_it() {
        let state = test_state();
        let mut highlight = CommentHighlightState::default();
        let mut params = params();
        params.anchor = CommentHighlightAnchor::TopRight;
        let both = PreparedHighlight {
            horizontal: crate::captions::prepare_caption_overlay(TEST_PNG).unwrap(),
            vertical: Some(crate::captions::prepare_caption_overlay(TEST_PNG).unwrap()),
        };
        install_validated_highlight(
            &state,
            &mut highlight,
            params.clone(),
            both,
            Duration::from_secs(10),
        );
        let vertical = crate::captions::current_caption_overlay(&state.simulcast_highlight_overlay)
            .expect("vertical card installed");
        assert_eq!(
            vertical.placement,
            OverlayPlacement::new(None, CommentHighlightAnchor::TopRight)
        );

        // A replacement without a vertical raster must not leave the old card
        // on the vertical leg.
        let horizontal_only = PreparedHighlight {
            horizontal: crate::captions::prepare_caption_overlay(TEST_PNG).unwrap(),
            vertical: None,
        };
        install_validated_highlight(
            &state,
            &mut highlight,
            params,
            horizontal_only,
            Duration::from_secs(10),
        );
        assert!(crate::captions::current_caption_overlay(&state.highlight_overlay).is_some());
        assert!(
            crate::captions::current_caption_overlay(&state.simulcast_highlight_overlay).is_none()
        );
    }

    #[tokio::test]
    async fn clear_and_expiry_remove_the_vertical_card_too() {
        let state = test_state();
        let mut params = params();
        params.anchor = CommentHighlightAnchor::BottomLeft;
        let generation = {
            let mut highlight = state.comment_highlight.lock().await;
            install_validated_highlight(
                &state,
                &mut highlight,
                params.clone(),
                PreparedHighlight {
                    horizontal: crate::captions::prepare_caption_overlay(TEST_PNG).unwrap(),
                    vertical: Some(crate::captions::prepare_caption_overlay(TEST_PNG).unwrap()),
                },
                Duration::from_secs(10),
            )
            .generation
        };
        assert!(expire_generation(&state, generation).await);
        assert!(crate::captions::current_caption_overlay(&state.highlight_overlay).is_none());
        assert!(
            crate::captions::current_caption_overlay(&state.simulcast_highlight_overlay).is_none()
        );

        {
            let mut highlight = state.comment_highlight.lock().await;
            install_validated_highlight(
                &state,
                &mut highlight,
                params,
                PreparedHighlight {
                    horizontal: crate::captions::prepare_caption_overlay(TEST_PNG).unwrap(),
                    vertical: Some(crate::captions::prepare_caption_overlay(TEST_PNG).unwrap()),
                },
                Duration::from_secs(10),
            );
        }
        let cleared = clear_comment_highlight(&state).await;
        assert_eq!(cleared.phase, CommentHighlightPhase::Idle);
        assert!(
            crate::captions::current_caption_overlay(&state.simulcast_highlight_overlay).is_none()
        );
    }

    struct PreparationReleaseGuard(CommentHighlightPreparationBlocker);

    impl Drop for PreparationReleaseGuard {
        fn drop(&mut self) {
            self.0.release();
        }
    }

    struct CommitReleaseGuard(CommentHighlightCommitBlocker);

    impl Drop for CommitReleaseGuard {
        fn drop(&mut self) {
            self.0.release();
        }
    }

    fn eligibility(message: HighlightMessageEligibility) -> HighlightEligibility {
        HighlightEligibility {
            recording_session_id: Some("session-1".to_string()),
            recording_mode: Some("record+stream".to_string()),
            recording_stopping: false,
            viewer_overlay_available: true,
            compositor_live: true,
            message,
        }
    }

    #[test]
    fn eligibility_requires_live_session_message_and_viewer_compositor_path() {
        assert!(
            validate_eligibility(
                &params(),
                &eligibility(HighlightMessageEligibility::Eligible)
            )
            .is_ok()
        );

        let mut case = eligibility(HighlightMessageEligibility::Eligible);
        case.recording_mode = Some("record".to_string());
        assert_eq!(
            validate_eligibility(&params(), &case),
            Err(CommentHighlightError::NotStreaming)
        );

        let mut case = eligibility(HighlightMessageEligibility::Eligible);
        case.recording_session_id = Some("session-2".to_string());
        assert_eq!(
            validate_eligibility(&params(), &case),
            Err(CommentHighlightError::WrongSession)
        );

        let mut case = eligibility(HighlightMessageEligibility::Eligible);
        case.viewer_overlay_available = false;
        assert_eq!(
            validate_eligibility(&params(), &case),
            Err(CommentHighlightError::UnsupportedOutput)
        );
        assert_eq!(
            CommentHighlightError::UnsupportedOutput.code(),
            "highlight-unavailable"
        );

        let mut case = eligibility(HighlightMessageEligibility::Eligible);
        case.compositor_live = false;
        assert_eq!(
            validate_eligibility(&params(), &case),
            Err(CommentHighlightError::UnsupportedOutput)
        );

        let case = eligibility(HighlightMessageEligibility::Missing);
        assert_eq!(
            validate_eligibility(&params(), &case),
            Err(CommentHighlightError::MessageNotFound)
        );
    }

    #[test]
    fn eligibility_rejects_deleted_system_and_moderation_rows() {
        assert_eq!(
            validate_eligibility(
                &params(),
                &eligibility(HighlightMessageEligibility::Ineligible)
            ),
            Err(CommentHighlightError::IneligibleMessage)
        );
    }

    #[tokio::test]
    async fn off_stream_set_is_rejected_without_installing_or_claiming_live() {
        let state = test_state();
        let error = set_comment_highlight(&state, params()).await.unwrap_err();

        assert_eq!(error, CommentHighlightError::NotStreaming);
        assert_eq!(error.code(), "comments-highlight-not-streaming");
        assert_eq!(
            comment_highlight_status(&state).await,
            CommentHighlightState::default()
        );
        assert!(crate::captions::current_caption_overlay(&state.highlight_overlay).is_none());
    }

    #[tokio::test]
    async fn invalid_replacement_preserves_existing_live_state_and_overlay() {
        let state = test_state();
        crate::captions::install_caption_overlay(
            &state.highlight_overlay,
            TEST_PNG,
            CaptionOverlayPosition::Top,
        )
        .unwrap();
        let previous = CommentHighlightState {
            session_id: Some("session-1".to_string()),
            message_id: Some("message-existing".to_string()),
            generation: 7,
            phase: CommentHighlightPhase::Live,
            expires_at: Some(Utc::now().to_rfc3339()),
            reason: None,
        };
        *state.comment_highlight.lock().await = previous.clone();
        let previous_overlay =
            crate::captions::current_caption_overlay(&state.highlight_overlay).unwrap();

        let mut replacement = params();
        replacement.message_id = "message-new".to_string();
        replacement.png_base64 = "not-an-image".to_string();
        let error = set_comment_highlight(&state, replacement)
            .await
            .unwrap_err();

        assert!(matches!(error, CommentHighlightError::InvalidImage(_)));
        assert_eq!(comment_highlight_status(&state).await, previous);
        let surviving_overlay =
            crate::captions::current_caption_overlay(&state.highlight_overlay).unwrap();
        assert_eq!(surviving_overlay.revision, previous_overlay.revision);
        assert_eq!(surviving_overlay.width, previous_overlay.width);
        assert_eq!(surviving_overlay.height, previous_overlay.height);
        assert_eq!(surviving_overlay.rgba, previous_overlay.rgba);
    }

    #[tokio::test]
    async fn set_installs_the_vertical_card_only_for_a_session_with_a_vertical_leg() {
        for vertical_canvas in [None, Some((1080, 1920))] {
            let state = test_state();
            state.compositor.lock().await.status.state = CompositorState::Live;
            {
                let mut chat = state.live_chat.lock().await;
                chat.start_session("session-1".to_string(), Vec::new());
                chat.ingest(message(LiveChatEventType::Message, false));
            }
            let mut active = crate::recording::test_active_recording_stub("session-1");
            active.mode = "record+stream".to_string();
            active.comment_highlight_available = true;
            active.comment_highlight_vertical_canvas = vertical_canvas;
            *state.recording.lock().await = Some(active);

            assert_eq!(
                comment_highlight_canvases(&state).await,
                CommentHighlightCanvases {
                    vertical: vertical_canvas
                        .map(|(width, height)| CommentHighlightCanvas { width, height }),
                }
            );

            let mut request = params();
            request.vertical_png_base64 = Some(TEST_PNG.to_string());
            let status = set_comment_highlight(&state, request).await.unwrap();
            assert_eq!(status.phase, CommentHighlightPhase::Live);
            assert!(crate::captions::current_caption_overlay(&state.highlight_overlay).is_some());
            assert_eq!(
                crate::captions::current_caption_overlay(&state.simulcast_highlight_overlay)
                    .is_some(),
                vertical_canvas.is_some(),
                "vertical_canvas={vertical_canvas:?}"
            );
            state.recording.lock().await.take();
        }
    }

    /// Plan 224 C-G7 (review L9, the overlay forks): in a talk show on air
    /// the card goes to the runner's `card` slot, horizontal then vertical,
    /// with its rect (the default when none) and the ten-second life; the
    /// native card slots hold it as the room program's static graphics
    /// source (plan 249 S9); only the show's own chat may be shown; a clear
    /// takes it off both of the runner's outputs and out of both slots.
    #[tokio::test]
    async fn a_talk_show_on_air_sends_the_card_to_the_runner_and_holds_it_for_the_program() {
        let state = test_state();
        let mut runner =
            crate::cloud_talk::open_talk_show_for_tests(&state.cloud_show, "session-1", true);
        {
            let mut chat = state.live_chat.lock().await;
            chat.start_session("session-1".to_string(), Vec::new());
            chat.ingest(message(LiveChatEventType::Message, false));
        }
        let mut request = params();
        request.vertical_png_base64 = Some(TEST_PNG.to_string());
        request.rect = Some(OverlayRect {
            x: 0.1,
            y: 0.5,
            w: 0.4,
            h: 0.3,
        });
        let answer = async {
            let mut frames = Vec::new();
            for _ in 0..2 {
                let intent = runner.recv().await.expect("an overlay intent");
                frames.push(intent.answer_for_tests(None));
            }
            frames
        };
        let (status, frames) = tokio::join!(set_comment_highlight(&state, request), answer);
        assert_eq!(status.unwrap().phase, CommentHighlightPhase::Live);
        for (frame, orientation) in frames.iter().zip(["h", "v"]) {
            assert_eq!(frame["kind"], "overlay.set");
            assert_eq!(frame["slot"], "card");
            assert_eq!(frame["orientation"], orientation);
            assert_eq!(frame["ttlSeconds"], 10);
            assert_eq!(frame["pngBase64"], TEST_PNG);
        }
        assert_eq!(
            frames[0]["rect"],
            serde_json::json!({ "x": 0.1, "y": 0.5, "w": 0.4, "h": 0.3 })
        );
        assert_eq!(
            frames[1]["rect"],
            serde_json::json!({ "x": 0.04, "y": 0.6, "w": 0.44, "h": 0.36 }),
            "no vertical rect: the default card place"
        );
        // Plan 249 S9: the native card slots hold the card while a room is
        // open; they are the source of the targeted static graphics snapshot
        // (`cloud_graphics::snapshot`). The desktop still streams nothing.
        assert!(
            crate::captions::current_caption_overlay(&state.highlight_overlay).is_some(),
            "the card is held natively as the room program's graphics source"
        );
        assert!(
            crate::captions::current_caption_overlay(&state.simulcast_highlight_overlay).is_some(),
            "the vertical card is held for the vertical program"
        );

        let mut other = params();
        other.session_id = "session-2".to_string();
        assert!(matches!(
            set_comment_highlight(&state, other).await,
            Err(CommentHighlightError::WrongSession)
        ));

        clear_comment_highlight(&state).await;
        for orientation in ["h", "v"] {
            let frame = runner
                .recv()
                .await
                .expect("an overlay clear")
                .answer_for_tests(None);
            assert_eq!(frame["kind"], "overlay.clear");
            assert_eq!(frame["slot"], "card");
            assert_eq!(frame["orientation"], orientation);
        }
        assert!(crate::captions::current_caption_overlay(&state.highlight_overlay).is_none());
        assert!(
            crate::captions::current_caption_overlay(&state.simulcast_highlight_overlay).is_none()
        );
    }

    /// A card live on a stream session through the real `set` path (the
    /// Buddy's animator tests watch the pet look at it, plan 168 S-C3).
    pub(crate) async fn install_live_highlight_for_test(state: &AppState) -> CommentHighlightState {
        state.compositor.lock().await.status.state = CompositorState::Live;
        {
            let mut chat = state.live_chat.lock().await;
            chat.start_session("session-1".to_string(), Vec::new());
            chat.ingest(message(LiveChatEventType::Message, false));
        }
        let mut active = crate::recording::test_active_recording_stub("session-1");
        active.mode = "record+stream".to_string();
        active.comment_highlight_available = true;
        *state.recording.lock().await = Some(active);
        let status = set_comment_highlight(state, params()).await.unwrap();
        assert_eq!(status.phase, CommentHighlightPhase::Live);
        status
    }

    #[tokio::test]
    async fn highlight_image_preparation_does_not_block_recording_finalization_intent() {
        let state = test_state();
        state.compositor.lock().await.status.state = CompositorState::Live;
        {
            let mut chat = state.live_chat.lock().await;
            chat.start_session("session-1".to_string(), Vec::new());
            chat.ingest(message(LiveChatEventType::Message, false));
        }
        let mut active = crate::recording::test_active_recording_stub("session-1");
        active.mode = "record+stream".to_string();
        active.comment_highlight_available = true;
        *state.recording.lock().await = Some(active);

        let blocker = CommentHighlightPreparationBlocker::new();
        let _release_on_panic = PreparationReleaseGuard(blocker.clone());
        let mut request = params();
        request.preparation_blocker = Some(blocker.clone());
        let set_state = state.clone();
        let setting = tokio::spawn(async move {
            set_comment_highlight_with_ttl(&set_state, request, COMMENT_HIGHLIGHT_TTL).await
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while !blocker.entered() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("highlight preparation must reach the deterministic blocker");

        let stop_state = state.clone();
        let stopping =
            tokio::spawn(async move { crate::recording::stop_recording(stop_state).await });
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let recording = state.recording.lock().await;
                if recording.as_ref().is_some_and(|active| {
                    active.stop_requested
                        && active.pipeline.status().finalization
                            == crate::protocol::RecordingFinalizationState::Finalizing
                }) {
                    break;
                }
                drop(recording);
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("Stop must publish finalization intent before image preparation is released");

        blocker.release();
        let error = tokio::time::timeout(Duration::from_secs(1), setting)
            .await
            .expect("highlight request must settle after preparation is released")
            .expect("highlight task")
            .expect_err("a request prepared across Stop must be rejected");
        assert_eq!(error, CommentHighlightError::NotStreaming);
        assert!(crate::captions::current_caption_overlay(&state.highlight_overlay).is_none());

        stopping.abort();
        let _ = stopping.await;
        state.recording.lock().await.take();
    }

    #[tokio::test]
    async fn tombstone_between_decode_and_commit_prevents_stale_highlight_install() {
        let state = test_state();
        persist_session(&state, "session-1");
        state.compositor.lock().await.status.state = CompositorState::Live;
        {
            let mut chat = state.live_chat.lock().await;
            chat.start_session("session-1".to_string(), Vec::new());
            chat.ingest(message(LiveChatEventType::Message, false));
        }
        let mut active = crate::recording::test_active_recording_stub("session-1");
        active.mode = "record+stream".to_string();
        active.comment_highlight_available = true;
        *state.recording.lock().await = Some(active);

        let blocker = CommentHighlightCommitBlocker::new();
        let _release_on_panic = CommitReleaseGuard(blocker.clone());
        let mut request = params();
        request.commit_blocker = Some(blocker.clone());
        let set_state = state.clone();
        let setting = tokio::spawn(async move {
            set_comment_highlight_with_ttl(&set_state, request, COMMENT_HIGHLIGHT_TTL).await
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while !blocker.entered() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("decoded highlight must reach the pre-commit seam");

        assert!(
            crate::live_chat::deliver_message(&state, message(LiveChatEventType::Deleted, true),)
                .await,
            "the authoritative tombstone must commit while image installation is paused"
        );
        blocker.release();

        let error = tokio::time::timeout(Duration::from_secs(1), setting)
            .await
            .expect("highlight request must settle after commit release")
            .expect("highlight task")
            .expect_err("a tombstoned message cannot become viewer-visible");
        assert_eq!(error, CommentHighlightError::IneligibleMessage);
        assert!(crate::captions::current_caption_overlay(&state.highlight_overlay).is_none());
        assert_eq!(
            comment_highlight_status(&state).await.phase,
            CommentHighlightPhase::Idle
        );
    }

    #[tokio::test]
    async fn compositor_non_live_between_decode_and_commit_prevents_install() {
        let state = test_state();
        state.compositor.lock().await.status.state = CompositorState::Live;
        {
            let mut chat = state.live_chat.lock().await;
            chat.start_session("session-1".to_string(), Vec::new());
            chat.ingest(message(LiveChatEventType::Message, false));
        }
        let mut active = crate::recording::test_active_recording_stub("session-1");
        active.mode = "record+stream".to_string();
        active.comment_highlight_available = true;
        *state.recording.lock().await = Some(active);

        let blocker = CommentHighlightCommitBlocker::new();
        let _release_on_panic = CommitReleaseGuard(blocker.clone());
        let mut request = params();
        request.commit_blocker = Some(blocker.clone());
        let set_state = state.clone();
        let setting = tokio::spawn(async move {
            set_comment_highlight_with_ttl(&set_state, request, COMMENT_HIGHLIGHT_TTL).await
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while !blocker.entered() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("decoded highlight must reach the pre-commit seam");

        state.compositor.lock().await.status.state = CompositorState::Stopped;
        invalidate_comment_highlight_for_compositor_non_live(&state, "compositor-stopped").await;
        blocker.release();

        let error = tokio::time::timeout(Duration::from_secs(1), setting)
            .await
            .expect("highlight request must settle after commit release")
            .expect("highlight task")
            .expect_err("a non-Live compositor cannot receive a highlight");
        assert_eq!(error, CommentHighlightError::UnsupportedOutput);
        assert!(crate::captions::current_caption_overlay(&state.highlight_overlay).is_none());
        assert_eq!(
            comment_highlight_status(&state).await.phase,
            CommentHighlightPhase::Idle
        );
    }

    #[tokio::test]
    async fn stale_expiry_cannot_clear_a_newer_highlight_generation() {
        let state = test_state();
        crate::captions::install_caption_overlay(
            &state.highlight_overlay,
            TEST_PNG,
            CaptionOverlayPosition::Top,
        )
        .unwrap();
        *state.comment_highlight.lock().await = CommentHighlightState {
            session_id: Some("session-1".to_string()),
            message_id: Some("message-new".to_string()),
            generation: 2,
            phase: CommentHighlightPhase::Live,
            expires_at: Some(Utc::now().to_rfc3339()),
            reason: None,
        };

        schedule_expiry(state.clone(), 1, Duration::from_millis(5))
            .await
            .unwrap();
        assert_eq!(comment_highlight_status(&state).await.generation, 2);
        assert!(crate::captions::current_caption_overlay(&state.highlight_overlay).is_some());

        schedule_expiry(state.clone(), 2, Duration::from_millis(5))
            .await
            .unwrap();
        let expired = comment_highlight_status(&state).await;
        assert_eq!(expired.phase, CommentHighlightPhase::Idle);
        assert_eq!(expired.generation, 3);
        assert_eq!(expired.reason.as_deref(), Some("expired"));
        assert!(crate::captions::current_caption_overlay(&state.highlight_overlay).is_none());
    }

    #[tokio::test]
    async fn late_session_end_cannot_clear_a_new_session_highlight() {
        let state = test_state();
        crate::captions::install_caption_overlay(
            &state.highlight_overlay,
            TEST_PNG,
            CaptionOverlayPosition::Top,
        )
        .unwrap();
        *state.comment_highlight.lock().await = CommentHighlightState {
            session_id: Some("session-2".to_string()),
            message_id: Some("message-2".to_string()),
            generation: 4,
            phase: CommentHighlightPhase::Live,
            expires_at: Some(Utc::now().to_rfc3339()),
            reason: None,
        };

        let untouched = clear_comment_highlight_for_session_end(&state, "session-1").await;
        assert_eq!(untouched.phase, CommentHighlightPhase::Live);
        assert_eq!(untouched.generation, 4);
        assert!(crate::captions::current_caption_overlay(&state.highlight_overlay).is_some());

        let cleared = clear_comment_highlight_for_session_end(&state, "session-2").await;
        assert_eq!(cleared.phase, CommentHighlightPhase::Idle);
        assert_eq!(cleared.generation, 5);
        assert!(crate::captions::current_caption_overlay(&state.highlight_overlay).is_none());
    }
}
