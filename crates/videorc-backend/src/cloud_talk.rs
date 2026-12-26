//! Talk shows (plan 224): the room behind a cloud show, with browser guests.
//!
//! A talk show is a cloud show of `kind: "talk"`. The web creates the LiveKit
//! room with the show and mints the host's token; the runner joins the room
//! hidden, composes the stage from the room's tracks and sends it everywhere.
//! This desktop never feeds a talk show: the host's camera, microphone and
//! screen are published by the renderer with `livekit-client` (D6), the
//! backend lends the camera for the room's life and takes it back after
//! (`CloudCameraHook`), and Go Live hands the destinations to the runner with
//! no local leg (D17, C-G6). Record is the cloud recording (D10).
//!
//! Rules that shape this module:
//! - The host token is a secret. It reaches the renderer through one RPC,
//!   `cloud.room.token.refresh` (renderer role only), and never a log, the
//!   `cloud.state` event or a settings row. `Debug` on every type that holds
//!   one redacts it.
//! - Nobody enters the room without Let in while the door is closed, and
//!   nobody reaches the stage without `stage.set` from this desktop (D4). The
//!   web decides let-in; the runner shows what `stage.set` names.
//! - Where the built web (`videorc-web` `be159d28`) or the runner's wire
//!   notes differ from plan 224, they win: the create's `room` block is
//!   `{ url, hostToken, name }`, `GET …/room` is `{ room, invite }`, the
//!   guests list carries a `cursor`, `stage.set` takes `hostShape`,
//!   `overlay.set`'s rect is normalized, and End livestream is the runner's
//!   `legs.end` (D17): every platform leg ends, the room stays, and "on air"
//!   is read from the runner's legs, never from its `phase`.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use videorc_protocol::cloud_recording_run::CloudRecordingRun;

use crate::cloud_show::{
    ACK_TIMEOUT, ActiveShow, CloudApiError, CloudShowContext, CloudShowRuntime, CloudStatus,
    CloudWebApi, ControlConnector, ControlHandle, ControlKind, CreateShowRequest,
    HandoverDestination, HelloFailure, ShowOutputSpec, client_info, install_control_loop, lock,
    new_intent_id,
};

/// `cloud.room.requests`: one event per new "wants to join" (plan 224).
pub const CLOUD_ROOM_REQUESTS_EVENT: &str = "cloud.room.requests";
/// The return the runner publishes back into the room (R-G5): 720p.
pub const RETURN_WIDTH: u32 = 1280;
pub const RETURN_HEIGHT: u32 = 720;
/// The guests long-poll (W-G2) answers within 25 s; a fake that answers at
/// once must not spin, so every round rests this long before the next.
const GUESTS_POLL_REST: Duration = Duration::from_millis(1000);
/// After a failed guests poll: rest longer, then try again.
const GUESTS_POLL_BACKOFF: Duration = Duration::from_secs(5);
/// The most people a `stage.set` may name (the runner's `MAX_ON_STAGE`).
pub const MAX_ON_STAGE: usize = 8;

// --- Wire: desktop -> web ---------------------------------------------------

/// `room` on `POST /api/cloud/shows` with `kind: "talk"` (the web's
/// `parseTalkRoomOptions`): the return's size, the show's title and the
/// platform names for the consent line (D13).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CreateShowRoom {
    pub return_width: u32,
    pub return_height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub platforms: Vec<String>,
}

/// The create answer's `room` block: where the renderer joins and with what.
#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShowRoomAnswer {
    pub url: String,
    pub host_token: String,
    #[serde(default)]
    pub name: String,
}

impl std::fmt::Debug for ShowRoomAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShowRoomAnswer")
            .field("url", &self.url)
            .field("host_token", &"••••")
            .field("name", &self.name)
            .finish()
    }
}

/// An invite link (D5). Not a secret: anyone with it may only ask to join.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShowInvite {
    pub slug: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
}

/// The room's limits as the web opened it (plan 185; D15 picks the numbers).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalkLimits {
    #[serde(default)]
    pub guests_on_stage: u32,
    #[serde(default)]
    pub room_size: u32,
    #[serde(default)]
    pub recording_retention_days: u32,
}

/// `POST /api/cloud/shows/:id/room/token` → a fresh 10-minute host token.
#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoomTokenAnswer {
    pub host_token: String,
    pub url: String,
}

impl std::fmt::Debug for RoomTokenAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoomTokenAnswer")
            .field("host_token", &"••••")
            .field("url", &self.url)
            .finish()
    }
}

/// `GET` and `PATCH /api/cloud/shows/:id/room`: the room's settings and (on
/// `GET`) its current invite, so a relaunched desktop finds the link (C-G8).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoomSettingsAnswer {
    pub room: RoomSettingsRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<ShowInvite>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RoomSettingsRecord {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub open_door: bool,
    #[serde(default)]
    pub limits: TalkLimits,
    /// Plan 267 G2: guests may stream the show to their own channels. The
    /// host's switch, off by default (D3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guest_channels: bool,
    /// What this show can do, as the web says. Absent from an older web:
    /// nothing new is offered.
    #[serde(default, skip_serializing_if = "RoomFeatures::is_empty")]
    pub features: RoomFeatures,
}

/// Plan 267 G2: the room's optional features, as the web reports them.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RoomFeatures {
    /// The web can take guests' own destinations (plan 267 W1 to W3).
    #[serde(default)]
    pub guest_channels: bool,
}

impl RoomFeatures {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Plan 267 G1: a guest's own channel, streaming the show (W2). It travels
/// in the runner's room block, never in `legs`: an older desktop ignores it,
/// and none of the host's leg logic (replace, resend, on air) can touch it.
/// Secret-free by construction: no address, no key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CloudGuestLeg {
    pub guest_id: String,
    #[serde(default)]
    pub platform: String,
    /// `connecting`, `live`, `reconnecting`, `failed` or `ended`.
    #[serde(default)]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `PATCH /api/cloud/shows/:id/room`'s body; every field optional.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RoomPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_door: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platforms: Option<Vec<String>>,
    /// Plan 267 G2: sent in its own PATCH, so an older web that refuses the
    /// field never breaks the door switch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest_channels: Option<bool>,
}

/// `GET /api/cloud/shows/:id/guests?since=` (the web's `HostGuestsView`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct GuestsAnswer {
    #[serde(default)]
    pub cursor: String,
    #[serde(default)]
    pub declined_count: u32,
    #[serde(default)]
    pub guests: Vec<CloudRoomGuest>,
    #[serde(default)]
    pub requests: Vec<CloudRoomRequest>,
}

/// The host's two answers to "wants to join" (D4).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum GuestDecision {
    LetIn,
    Decline,
}

/// What the host may do to a guest in the room (D14).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum GuestAction {
    Mute,
    Unmute,
    Remove,
    Ban,
    Rename,
    AllowScreenShare,
    DisallowScreenShare,
    /// Plan 267 G2: end this guest's own channel (W3). The room and the
    /// guest stay; the runner's state drops their leg.
    StopChannel,
}

/// Whether a failed guest action was an explicit refusal by the web (a 4xx
/// answer): the action certainly did not happen. A transport failure, a
/// timeout, a server error or anything not known to be the web's answer may
/// have happened remotely (plan 260 S1.8, #1895: a removal's deny stays).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn guest_action_refused(error: &anyhow::Error) -> bool {
    use crate::cloud_show::CloudApiError;
    match error.downcast_ref::<CloudApiError>() {
        Some(
            CloudApiError::Transport(_)
            | CloudApiError::NodeUnreachable
            | CloudApiError::RoomsUnavailable
            | CloudApiError::Full
            | CloudApiError::Disabled,
        ) => false,
        Some(CloudApiError::Other { status, .. }) => (400..500).contains(status),
        Some(_) => true,
        None => false,
    }
}

#[cfg(test)]
mod guest_action_refusal_tests {
    use super::guest_action_refused;
    use crate::cloud_show::CloudApiError;

    fn other(status: u16) -> anyhow::Error {
        anyhow::Error::new(CloudApiError::Other {
            status,
            code: "x".to_string(),
            message: "x".to_string(),
        })
    }

    #[test]
    fn only_an_explicit_web_refusal_counts() {
        assert!(guest_action_refused(&other(404)));
        assert!(guest_action_refused(&anyhow::Error::new(
            CloudApiError::Unauthorized
        )));
        assert!(!guest_action_refused(&other(502)));
        assert!(!guest_action_refused(&anyhow::Error::new(
            CloudApiError::Transport("timed out".to_string())
        )));
        assert!(!guest_action_refused(&anyhow::Error::new(
            CloudApiError::RoomsUnavailable
        )));
        assert!(!guest_action_refused(&anyhow::anyhow!(
            "the deadline passed"
        )));
    }
}

/// `POST /api/cloud/shows/:id/guests/:guestId`'s body.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GuestActionBody {
    pub action: GuestAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Its answer: `ok`, and after a ban the invite that replaced the old one.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct GuestActionAnswer {
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<ShowInvite>,
}

// --- Wire: the runner's state (talk-show blocks) ----------------------------

/// `state.room` (plan 224 Wire shape plus the runner's extra fields).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RunnerRoomState {
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub participants: Vec<RunnerParticipant>,
    #[serde(default)]
    pub layout: String,
    #[serde(default)]
    pub host_away: bool,
    #[serde(default)]
    pub return_enabled: bool,
    #[serde(default)]
    pub stage_set: bool,
    /// Complete stage accepted by the runner; absent on older runners.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<CloudStage>,
    /// Review M2: the stage as the program draws it (the runner's re-flow
    /// and stale-screen fallbacks applied); absent from an older runner and
    /// until the current stage is composed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<CloudRoomShown>,
    /// Plan 267 G1: guests' own channels streaming the show (W2). Absent
    /// from an older runner or web.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guest_legs: Vec<CloudGuestLeg>,
    /// Plan 234 (web control, wire sections 6.2 and 6.3): how many times a
    /// program page has joined the room. A page that joins later saw none
    /// of the overlays sent before it, so a rise sends the untimed ones
    /// again. Never from a runner, and never part of `CloudStatus`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_joins: Option<u32>,
}

/// `state.room.shown` and `CloudRoomStatus.shown` (review M2): the people
/// the program's layout drew, in stage order, and whose screen it showed.
///
/// Plan 249 S6, all optional and absent from a runner or an older program
/// page: `layout` drawn, `stage_key` of the stage the page applied, and `at`,
/// when its report arrived. The renderer compares the key with the stage it
/// sent; the backend passes them through and never claims an applied stage.
/// Plain strings, so a layout a newer page adds can never fail the status
/// (the renderer drops what it does not know).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CloudRoomShown {
    #[serde(default)]
    pub on_stage: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>,
    /// Plan 251: both screens the page draws, in order. Empty (and absent on
    /// the wire) when it draws one or none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screens: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Plan 253 S7 (contract section 6): how long the program page took to
    /// draw the stage the web accepted, in ms on the web's one clock. Only
    /// from the web, and only while the page shows that stage. A value this
    /// reader cannot use is dropped, never a reason to refuse the state.
    #[serde(
        default,
        deserialize_with = "whole_ms_or_nothing",
        skip_serializing_if = "Option::is_none"
    )]
    pub apply_ms: Option<u64>,
}

/// The bound of `applyMs`, as of the page's `appliedAgoMs`: a day. The
/// renderer's strict schema holds the same bound.
pub(crate) const APPLY_MS_MAX: u64 = 86_400_000;

fn whole_ms_or_nothing<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<u64>, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_u64()
        .filter(|ms| *ms <= APPLY_MS_MAX))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RunnerParticipant {
    #[serde(default)]
    pub identity: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub on_stage: bool,
    #[serde(default)]
    pub video: bool,
    #[serde(default)]
    pub audio: bool,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub screen: bool,
    #[serde(default)]
    pub quality: String,
    #[serde(default)]
    pub since_ms: u64,
    #[serde(default)]
    pub away: bool,
}

/// `state.recording` (D10 plus the runner's `problem`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RunnerRecordingState {
    #[serde(default)]
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(default)]
    pub seconds: u64,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub orientations: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

// --- Status: the renderer's secret-free view -------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CloudRoomPhase {
    #[default]
    Closed,
    Opening,
    Open,
    Closing,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CloudStageLayout {
    #[default]
    Solo,
    SideBySide,
    ScreenPeople,
    Spotlight,
}

impl CloudStageLayout {
    fn as_str(self) -> &'static str {
        match self {
            Self::Solo => "solo",
            Self::SideBySide => "side-by-side",
            Self::ScreenPeople => "screen-people",
            Self::Spotlight => "spotlight",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "solo" => Some(Self::Solo),
            "side-by-side" => Some(Self::SideBySide),
            "screen-people" => Some(Self::ScreenPeople),
            "spotlight" => Some(Self::Spotlight),
            _ => None,
        }
    }
}

/// The host's camera shape from Sources (D8), applied to the host's tile.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CloudHostShape {
    Rounded,
    Circle,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CloudRoomQuality {
    Excellent,
    #[default]
    Good,
    Poor,
    Lost,
}

impl CloudRoomQuality {
    fn parse(value: &str) -> Self {
        match value {
            "excellent" => Self::Excellent,
            "poor" => Self::Poor,
            "lost" => Self::Lost,
            _ => Self::Good,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CloudRoomRole {
    Host,
    #[default]
    Guest,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CloudGuestDevice {
    Phone,
    #[default]
    Computer,
}

/// Plan 243 C5: sent only after DUPLICATE_IDENTITY and onAir confirmation.
/// Keep in step with the renderer's talk-show-room.ts (never a device name).
pub(crate) const TAKEN_OVER_DETAIL: &str = "Your show continues on another device.";

/// The renderer's own room connection, as it reports it
/// (`cloud.room.client.report`): the Studio's copy and the watchdog read it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CloudRoomClientState {
    #[default]
    Idle,
    Connecting,
    Connected,
    Reconnecting,
    Disconnected,
}

/// Someone who asked to join and waits for Let in or Decline.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudRoomRequest {
    pub request_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub asked_at: String,
    #[serde(default)]
    pub device: CloudGuestDevice,
}

/// A guest the host let in, as the web lists them (names live here; the
/// runner's participants carry the room's live facts).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudRoomGuest {
    pub guest_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub joined_at: String,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub screen_share_allowed: bool,
}

/// One person in the room as the runner sees them (`state.room.participants`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudRoomParticipant {
    pub identity: String,
    #[serde(default)]
    pub name: String,
    pub role: CloudRoomRole,
    pub on_stage: bool,
    pub video: bool,
    pub audio: bool,
    pub muted: bool,
    pub screen: bool,
    pub quality: CloudRoomQuality,
    pub since_ms: u64,
    pub away: bool,
}

impl CloudRoomParticipant {
    fn from_runner(participant: &RunnerParticipant) -> Self {
        Self {
            identity: participant.identity.clone(),
            name: participant.name.clone(),
            role: if participant.role == "host" {
                CloudRoomRole::Host
            } else {
                CloudRoomRole::Guest
            },
            on_stage: participant.on_stage,
            video: participant.video,
            audio: participant.audio,
            muted: participant.muted,
            screen: participant.screen,
            quality: CloudRoomQuality::parse(&participant.quality),
            since_ms: participant.since_ms,
            away: participant.away,
        }
    }
}

/// The stage this desktop last set (`cloud.stage.set`, the runner's
/// `stage.set`): the whole stage in one frame.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CloudStage {
    #[serde(default)]
    pub layout: CloudStageLayout,
    #[serde(default)]
    pub on_stage: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spotlight: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>,
    /// Plan 251: the two screens of the two-screens layout, the first one put
    /// up first (each is drawn on its owner's side, whatever the order here).
    /// Empty (never `null`, and absent on the wire), or exactly two different
    /// on-stage identities with `screen` the first: a reader that knows only
    /// `screen` still shows one screen and the people. Managed shows only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screens: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_shape: Option<CloudHostShape>,
}

/// The most screens a stage shows at once (plan 251).
pub const MAX_STAGE_SCREENS: usize = 2;
/// `cloud.stage.set` with two screens on a show a runner composes.
pub const TWO_SCREENS_UNAVAILABLE_MESSAGE: &str = "This show puts one screen on the program.";

impl CloudStage {
    /// The runner's `validate_stage`, applied before anything is sent.
    pub fn validate(&self) -> Result<()> {
        if self.on_stage.len() > MAX_ON_STAGE {
            bail!("A stage holds at most {MAX_ON_STAGE} people.");
        }
        let bad = |identity: &String| {
            identity.is_empty() || identity.len() > 128 || identity.chars().any(char::is_control)
        };
        if self.on_stage.iter().any(bad)
            || self.spotlight.as_ref().is_some_and(bad)
            || self.screen.as_ref().is_some_and(bad)
            || self.screens.iter().any(bad)
        {
            bail!("The stage names an identity that is empty or too long.");
        }
        if !self.screens.is_empty() {
            if self.screens.len() != MAX_STAGE_SCREENS || self.screens[0] == self.screens[1] {
                bail!("A stage shows two different screens, or names one.");
            }
            if self.screen.as_ref() != self.screens.first() {
                bail!("The stage's first screen must be its screen.");
            }
            if self
                .screens
                .iter()
                .any(|screen| !self.on_stage.contains(screen))
            {
                bail!("Both screens must belong to people on the stage.");
            }
        }
        Ok(())
    }

    /// Takes `identity` off the stage's screens (a guest removed, plan 251):
    /// the other screen, when there is one, becomes the stage's one screen.
    pub(crate) fn drop_screen(&mut self, identity: &str) {
        let mut kept: Vec<String> = if self.screens.is_empty() {
            self.screen.iter().cloned().collect()
        } else {
            self.screens.clone()
        };
        kept.retain(|screen| screen != identity);
        self.screen = kept.first().cloned();
        self.screens = if kept.len() == MAX_STAGE_SCREENS {
            kept
        } else {
            Vec::new()
        };
    }

    /// Takes `identity` off the stage whole (removed, banned, or left): the
    /// people, the spotlight and the screens. The stage stays valid. True
    /// when the stage named them.
    pub(crate) fn take_off(&mut self, identity: &str) -> bool {
        let before = self.clone();
        self.on_stage.retain(|on_stage| on_stage != identity);
        if self.spotlight.as_deref() == Some(identity) {
            self.spotlight = None;
        }
        self.drop_screen(identity);
        *self != before
    }

    pub(crate) fn frame(&self, id: &str) -> Value {
        let mut frame = json!({
            "t": "intent",
            "id": id,
            "kind": "stage.set",
            "layout": self.layout.as_str(),
            "onStage": self.on_stage,
        });
        if let Some(spotlight) = &self.spotlight {
            frame["spotlight"] = json!(spotlight);
        }
        if let Some(screen) = &self.screen {
            frame["screen"] = json!(screen);
        }
        if !self.screens.is_empty() {
            frame["screens"] = json!(self.screens);
        }
        if let Some(shape) = self.host_shape {
            frame["hostShape"] = json!(match shape {
                CloudHostShape::Rounded => "rounded",
                CloudHostShape::Circle => "circle",
            });
        }
        frame
    }
}

/// `CloudStatus.room`: everything the Guests tab, the Show stage and the
/// backstage strip draw. Secret-free by construction: no token, no key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudRoomStatus {
    pub phase: CloudRoomPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite_expires_at: Option<String>,
    pub door_open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub platforms: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<CloudRoomRequest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guests: Vec<CloudRoomGuest>,
    pub declined_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub participants: Vec<CloudRoomParticipant>,
    pub stage: CloudStage,
    pub host_away: bool,
    /// The runner is in the LiveKit room.
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<TalkLimits>,
    pub client: CloudRoomClientState,
    pub return_enabled: bool,
    pub stage_set: bool,
    /// Review M2: what the program draws of the stage, from the runner; the
    /// Show stage drops whoever the runner re-flowed out and shows the
    /// screen it shows. Absent until the runner reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<CloudRoomShown>,
    /// On air: the runner holds platform legs for this room (`state.legs`
    /// non-empty, never its `phase`, which stays `live` after `legs.end`).
    pub live: bool,
    /// When this desktop handed the destinations over (the on-air clock for
    /// this Go Live; the runner's `liveSeconds` is not reset by `legs.end`).
    /// Absent after a resume, when the runner's clock is all there is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_since: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Plan 267 G2: the host's switch, and whether the web offers it.
    /// Written only when true, so the status keeps its shape (the shared
    /// contract fixture) until the web offers guest channels.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guest_channels: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guest_channels_available: bool,
    /// Plan 267 G1: each guest's own channel, from the runner. Never the
    /// host's destinations: on air and every leg row read `legs` only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guest_legs: Vec<CloudGuestLeg>,
}

/// `CloudStatus.recording` (D10): the cloud recording of the program.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CloudRecordingStatus {
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    pub seconds: u64,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orientations: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// Which of the recordings this backend has seen runs now
    /// ([`RecordingRuns`]), while one does. `cloud.recording.stop` takes it
    /// back as `recordingRun` (plan 265).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<CloudRecordingRun>,
}

/// This process's half of a [`CloudRecordingRun`].
static RECORDING_RUNS_BACKEND: LazyLock<u32> = LazyLock::new(|| uuid::Uuid::new_v4().as_fields().0);

/// Numbers the cloud recordings this backend sees. One show can record more
/// than once, and the runner's own facts don't name a recording: `since` is
/// the oldest output still recording, so it moves when one of two ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecordingRuns {
    run: u64,
    running: bool,
}

impl RecordingRuns {
    /// A runner state says whether it records; one without the block (the
    /// control just attached) says nothing, so the recording before it and
    /// the one after it are the same.
    pub fn note(&mut self, recording: Option<&RunnerRecordingState>) {
        let Some(recording) = recording else {
            return;
        };
        if recording.active && !self.running {
            self.run += 1;
        }
        self.running = recording.active;
    }
}

impl CloudRecordingStatus {
    pub fn from_runner(recording: &RunnerRecordingState, runs: RecordingRuns) -> Self {
        Self {
            run: (recording.active && runs.running).then(|| CloudRecordingRun {
                backend: *RECORDING_RUNS_BACKEND,
                number: runs.run,
            }),
            active: recording.active,
            since: recording.since.clone(),
            seconds: recording.seconds,
            bytes: recording.bytes,
            orientations: recording.orientations.clone(),
            problem: recording.problem.clone(),
        }
    }
}

// --- RPC params and the one token-carrying answer ---------------------------

/// `cloud.room.open`: the show's outputs (as a Go Live would create them),
/// a title and the platform names for the consent line.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomOpenParams {
    #[serde(default)]
    pub outputs: Vec<crate::cloud_show::CloudTestOutput>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub platforms: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomDoorParams {
    pub open: bool,
}

/// `cloud.room.guestChannels.set` (plan 267 G2).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomGuestChannelsParams {
    pub enabled: bool,
}

/// `cloud.show.goLive` (C-G6): the destinations as the Go Live dialog
/// settled them; the backend resolves the keys and hands them over.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TalkGoLiveParams {
    pub streaming: crate::streaming::StreamingSettings,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestDecideParams {
    pub request_id: String,
    pub decision: GuestDecision,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestActParams {
    pub guest_id: String,
    pub action: GuestAction,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomClientReportParams {
    pub state: CloudRoomClientState,
    #[serde(default)]
    pub detail: Option<String>,
}

/// An overlay slot (D9). Card, takeover and Be right back builders call
/// `set_overlay` / `clear_overlay` directly. The debug-only `cloud.overlay.*`
/// smoke RPCs use those same methods and require the smoke command server.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CloudOverlaySlot {
    Card,
    Takeover,
    Hold,
}

impl CloudOverlaySlot {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Card => "card",
            Self::Takeover => "takeover",
            Self::Hold => "hold",
        }
    }
}

/// `h` or `v`, as the runner spells an overlay's orientation.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CloudOverlayOrientation {
    #[serde(rename = "h")]
    H,
    #[serde(rename = "v")]
    V,
}

impl CloudOverlayOrientation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::H => "h",
            Self::V => "v",
        }
    }
}

impl CloudOverlayOrientation {
    /// The output's own shape, as the takeover render fills it: 16:9 or 9:16.
    fn takeover_canvas(self) -> (u32, u32) {
        match self {
            Self::H => (1920, 1080),
            Self::V => (1080, 1920),
        }
    }
}

/// The largest a takeover PNG may be on the socket (the runner's hold limit).
const TAKEOVER_PNG_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Review L6: the takeover as each output shows it, for the runner's
/// `takeover` slot, `h` then `v`. The runner fits an overlay inside its rect
/// with transparency around it, so the one 16:9 Screen image on the 9:16
/// output left the stage showing above and below the takeover. An image
/// that already has an output's shape goes as is (re-encoded only when it
/// is not a PNG); for any other output the image gets its own render, the
/// output's shape, the image contained on black like the local compositor
/// draws a Screen image, opaque so nothing of the stage shows.
pub fn takeover_overlays(screen_path: &str) -> Result<Vec<(CloudOverlayOrientation, String)>> {
    use anyhow::Context as _;
    use base64::Engine as _;
    let bytes = std::fs::read(screen_path)
        .with_context(|| format!("Could not read the takeover image at {screen_path}"))?;
    let decoded = image::load_from_memory(&bytes).context("The takeover image did not decode.")?;
    let (width, height) = (decoded.width().max(1), decoded.height().max(1));
    let mut overlays = Vec::with_capacity(2);
    for orientation in [CloudOverlayOrientation::H, CloudOverlayOrientation::V] {
        let (canvas_w, canvas_h) = orientation.takeover_canvas();
        // Within 1% of the output's aspect: the image is that output's render.
        let fits = (u64::from(width) * u64::from(canvas_h))
            .abs_diff(u64::from(height) * u64::from(canvas_w))
            * 100
            <= u64::from(height) * u64::from(canvas_w);
        let png = if fits && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            bytes.clone()
        } else {
            let source = if fits {
                decoded.to_rgba8()
            } else {
                let scale = (f64::from(canvas_w) / f64::from(width))
                    .min(f64::from(canvas_h) / f64::from(height));
                let fit_w = ((f64::from(width) * scale).round() as u32).clamp(1, canvas_w);
                let fit_h = ((f64::from(height) * scale).round() as u32).clamp(1, canvas_h);
                let fitted = image::imageops::resize(
                    &decoded.to_rgba8(),
                    fit_w,
                    fit_h,
                    image::imageops::FilterType::Triangle,
                );
                let mut canvas =
                    image::RgbaImage::from_pixel(canvas_w, canvas_h, image::Rgba([0, 0, 0, 255]));
                image::imageops::overlay(
                    &mut canvas,
                    &fitted,
                    i64::from((canvas_w - fit_w) / 2),
                    i64::from((canvas_h - fit_h) / 2),
                );
                canvas
            };
            let mut out = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(source)
                .write_to(&mut out, image::ImageFormat::Png)
                .context("The takeover image could not be encoded as PNG.")?;
            out.into_inner()
        };
        if png.len() > TAKEOVER_PNG_MAX_BYTES {
            bail!(
                "The takeover image is {} bytes; the runner takes at most {TAKEOVER_PNG_MAX_BYTES}.",
                png.len()
            );
        }
        overlays.push((
            orientation,
            base64::engine::general_purpose::STANDARD.encode(png),
        ));
    }
    Ok(overlays)
}

/// A normalized rect (0 to 1 of the output), the runner's `OverlayRect`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CloudOverlayRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Smoke seams follow the other debug-only RPCs: strict Rust parameters,
/// outside the renderer's shared production RPC catalog.
#[cfg(debug_assertions)]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SmokeOverlaySetParams {
    pub slot: CloudOverlaySlot,
    pub orientation: CloudOverlayOrientation,
    pub rect: CloudOverlayRect,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_seconds: Option<u64>,
    pub png_base64: String,
}

#[cfg(debug_assertions)]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SmokeOverlayClearParams {
    pub slot: CloudOverlaySlot,
    pub orientation: CloudOverlayOrientation,
}

impl CloudOverlayRect {
    pub const FULL: Self = Self {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };

    pub fn is_valid(&self) -> bool {
        [self.x, self.y, self.w, self.h]
            .iter()
            .all(|value| value.is_finite())
            && self.w > 0.0
            && self.h > 0.0
            && self.x >= 0.0
            && self.y >= 0.0
            && self.x + self.w <= 1.0 + 1e-4
            && self.y + self.h <= 1.0 + 1e-4
    }
}

// --- Overlays on web control: the hand-off to the renderer (plan 234 T3) ----
//
// On the socket the backend sends `overlay.set` and `overlay.clear` to the
// runner. A managed talk show has no runner: the program page takes
// overlays as byte streams, only from `host:<showId>`, and only the
// renderer holds the host's room connection (wire section 6.3). So here the
// backend hands each overlay to the renderer, in two parts:
//
// - `cloud.room.overlay`, one small event per change: put this up, or take
//   that down. Never the bytes, and never on a node show or a solo show.
// - The bytes, by the event's `imageId`, from the backend's token-checked
//   HTTP server (`OVERLAY_IMAGE_ROUTE`), the way it serves posters.
//
// The backend keeps what is up, one per slot and orientation. A program
// page that joins later saw nothing sent before it, and neither did a
// renderer that just reconnected, so the untimed ones (a takeover) are
// handed over again when `room.pageJoins` grows and when the renderer's
// room connection comes up. A card with a `ttl` is never sent twice.

/// `cloud.room.overlay`: what the host's renderer sends to the room.
pub const CLOUD_ROOM_OVERLAY_EVENT: &str = "cloud.room.overlay";

/// Plan 260 S1.8b: what the room's program pages draw of the presentation
/// topics, once the backend holds the host seat and sends them (`room_host`):
/// the Studio's chips and reasons read it, as they read the renderer's own
/// publishers before. One event for every topic; each topic is present once
/// it is the backend's (graphics first).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const CLOUD_ROOM_PRESENTATION_EVENT: &str = "cloud.room.presentation";

/// `cloud.room.avatar.set` (plan 260 S1.8b): the avatar content the Studio
/// built (the static layers per orientation, which outputs show it, and the
/// atlas variant for animating pages), for the backend to deliver while it
/// holds the host seat. `content: null` takes the avatar off. The builder
/// moves to `videorc-app-core` in Phase 2/3.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CloudRoomAvatarSetParams {
    pub content: Option<serde_json::Value>,
    /// The host's opt-in to show the stream's public layers to guest pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guests: Option<bool>,
    /// Plan 260 S1.8 (L1): the backend builds the content itself from the
    /// stream's own pet and bubble (`room_avatar_build`), for a client that
    /// cannot (the GPUI app); sent with `content: null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<bool>,
}

/// The host's media for the backend's room (plan 260 S1.8c), one method per
/// kind: `cloud.room.microphone.set` sends `microphone` (the room microphone
/// bridge's own settings shape), `cloud.room.camera.set` sends `camera`,
/// `cloud.room.screen.set` sends `screen`; `null` takes it off.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloudRoomMediaSetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) microphone: Option<crate::room_microphone::Settings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) camera: Option<RoomCameraSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) screen: Option<RoomScreenSettings>,
}

/// The screen or window the room shares (plan 249 S14: the scene's own),
/// by its native source id (`screen:screencapturekit:<id>`,
/// `window:screencapturekit:<id>`). The backend shares it while the
/// preview screen runs that source, behind Hide screen.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RoomScreenSettings {
    pub(crate) source_id: String,
}

impl RoomScreenSettings {
    pub(crate) fn valid(&self) -> bool {
        (self.source_id.starts_with("screen:") || self.source_id.starts_with("window:"))
            && self.source_id.len() <= 512
            && !self.source_id.contains(['\0', '\r', '\n'])
    }
}

/// `cloud.room.routing.set` (plan 260 S1.8c c4c): what the program page
/// plays of the host's speech and auxiliary audio (`ProgramAudioSettings`,
/// plan 249 S8), sent to routing-capable program pages on
/// `videorc.audio-routing.v1`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProgramAudioSettings {
    pub(crate) speech_gain: f64,
    pub(crate) auxiliary_gain: f64,
    pub(crate) speech_muted: bool,
    pub(crate) auxiliary_muted: bool,
}

impl Default for ProgramAudioSettings {
    fn default() -> Self {
        Self {
            speech_gain: 1.0,
            auxiliary_gain: 1.0,
            speech_muted: false,
            auxiliary_muted: false,
        }
    }
}

impl ProgramAudioSettings {
    pub(crate) fn valid(&self) -> bool {
        [self.speech_gain, self.auxiliary_gain]
            .iter()
            .all(|gain| gain.is_finite() && (0.0..=1.0).contains(gain))
    }
}

/// The host's own media in the backend's room (plan 260 S1.8c), on
/// `cloud.room.presentation`'s `media` entry: what is published, and the
/// screen's privacy as the renderer's room reported it (`screenPrivacy`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct RoomMediaStatus {
    pub camera: bool,
    pub microphone: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<RoomScreenStatus>,
    /// The auxiliary track (room sounds and system audio), S1.8c c4d.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aux: Option<RoomAuxStatus>,
    /// The room's other people, as the stage shows them (S1.8d d1): their
    /// pictures at `/room/remote/latest.bmp`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<RoomRemotePerson>,
    /// The runner's return, while the Program monitor takes it (S1.8d d1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<RoomRemoteMonitor>,
}

/// One person in the room as the host receives them (the renderer room's
/// `TalkShowPerson`, without the tracks).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct RoomRemotePerson {
    pub identity: String,
    pub name: String,
    /// A camera picture is coming in.
    pub camera: bool,
    /// A shared screen is coming in.
    pub screen: bool,
    /// Their microphone is coming in.
    pub audio: bool,
    pub mic_muted: bool,
    pub camera_off: bool,
    pub speaking: bool,
    /// `excellent`, `good`, `poor` or `lost`.
    pub quality: String,
}

/// The runner's return as the host receives it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct RoomRemoteMonitor {
    pub video: bool,
    pub audio: bool,
}

/// The auxiliary track as the renderer room's `RoomAuxStatus` and its
/// system capture's state (`roomAudioRouting.status`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct RoomAuxStatus {
    /// Room sounds are on for this room.
    pub enabled: bool,
    pub state: RoomAuxState,
    pub reason: Option<String>,
    pub track_sid: Option<String>,
    /// Consumers that reported hearing the track, with when.
    pub observed: std::collections::BTreeMap<String, i64>,
    pub system_state: RoomSystemAudioState,
    pub system_reason: Option<String>,
    /// A lost connection turned system audio off; the Studio turns its own
    /// switch off too, and only a fresh enable opens it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system_disarmed: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum RoomAuxState {
    Off,
    Blocked,
    Queued,
    Published,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum RoomSystemAudioState {
    Off,
    Opening,
    Capturing,
    Blocked,
}

/// `cloud.room.aux.set` (plan 260 S1.8c c4d): room sounds on or off, and the
/// room's system audio (the renderer's `roomAudioRouting.system`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CloudRoomAuxSetParams {
    pub(crate) sounds: bool,
    pub(crate) system: RoomSystemAudioSettings,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RoomSystemAudioSettings {
    pub(crate) enabled: bool,
    pub(crate) gain_db: f64,
    pub(crate) muted: bool,
}

impl CloudRoomAuxSetParams {
    pub(crate) fn valid(&self) -> bool {
        self.system.gain_db.is_finite() && (-24.0..=12.0).contains(&self.system.gain_db)
    }
}

/// The shared screen and its Hide screen state on the wire (plan 249 S2):
/// the publication (`vrc-privacy:<epoch>:<generation>:<hidden>`), when the
/// source was blocked, and which receivers acknowledged the frost.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct RoomScreenStatus {
    pub source_id: String,
    pub epoch: String,
    pub generation: u64,
    pub hidden: bool,
    pub published: bool,
    /// Milliseconds since the epoch; `null` while visible.
    pub source_blocked_at: Option<i64>,
    pub status: RoomScreenPrivacyState,
    pub observations: std::collections::BTreeMap<String, i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum RoomScreenPrivacyState {
    Visible,
    Hiding,
    Observed,
    Unconfirmed,
    Paused,
}

/// The camera the Studio has on for the room (the Sources camera, which the
/// native preview camera runs). Its key, look and background are the
/// backend's own scene layout, so only the device travels.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RoomCameraSettings {
    pub(crate) device_id: String,
}

impl RoomCameraSettings {
    pub(crate) fn valid(&self) -> bool {
        !self.device_id.is_empty()
            && self.device_id.len() <= 512
            && !self.device_id.contains(['\0', '\r', '\n'])
    }
}

/// One scene background picture, immutable and named by its hash.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudSceneAsset {
    pub hash: String,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub base64: String,
}

/// `cloud.room.scene.commit` (plan 260 S1.8b): what the room's program draws
/// per orientation lane, and the background pictures it names. `content:
/// null` returns the room to its own layouts. The builder moves to
/// `videorc-app-core` in Phase 2/3.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CloudRoomSceneCommitParams {
    pub content: Option<serde_json::Value>,
    #[serde(default)]
    pub assets: Vec<CloudSceneAsset>,
}

/// `cloud.room.presentation`'s payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct CloudRoomPresentationEvent {
    pub show_id: String,
    /// The room's static graphics (captions, cards, banners, timers, the
    /// chat box), as the renderer's `RoomGraphicsStatus` without its preview
    /// (the Studio draws the preview from `cloud.graphics.snapshot` itself).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graphics: Option<RoomPresentationStatus>,
    /// The worn avatar and its bubble (plan 249 S4, S6), with the guest
    /// pages' count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<RoomPresentationStatus>,
    /// The committed scene (plan 249 S12, S14): the Studio's commit waits on
    /// it (5 s), as it waited on the renderer's publisher.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<RoomPresentationStatus>,
    /// The host's own media (S1.8c): camera, microphone, screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<RoomMediaStatus>,
}

/// Plan 249 S14: what the program pages drew for the scene's background.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct RoomBackgroundStatus {
    /// `backgroundKey` of what the scene asks for, per lane.
    pub wanted: RoomBackgroundWanted,
    /// Each capable lane's last drawn background, as its page reported it.
    pub drawn: std::collections::BTreeMap<String, serde_json::Value>,
    /// Program pages that cannot draw scene backgrounds (older pages).
    pub unsupported: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct RoomBackgroundWanted {
    pub h: String,
    pub v: String,
}

/// Plan 249 S6 (D4): the host's opt-in to show the stream's public avatar
/// layers to guest pages, how many can draw them, how many applied them.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct RoomPresentationGuests {
    pub enabled: bool,
    pub capable: u32,
    pub applied: u32,
}

/// One topic's delivery, as the program pages report it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct RoomPresentationStatus {
    pub enabled: bool,
    pub state: RoomPresentationState,
    /// Why it is not applied, in the Studio's words; null when it is.
    pub reason: Option<String>,
    pub revision: u64,
    /// Each program page that applied the view it was sent, by identity.
    pub observed: std::collections::BTreeMap<String, RoomPresentationObservation>,
    /// The avatar's guest pages (avatar only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guests: Option<RoomPresentationGuests>,
    /// The scene's background (scene only, while the scene names one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<RoomBackgroundStatus>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum RoomPresentationState {
    Off,
    Preview,
    Waiting,
    Applied,
    Failed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct RoomPresentationObservation {
    pub revision: u64,
    pub output: PresentationOutput,
    pub orientation: PresentationOrientation,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum PresentationOutput {
    Stream,
    Recording,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum PresentationOrientation {
    #[serde(rename = "h")]
    H,
    #[serde(rename = "v")]
    V,
}
/// `GET /cloud/overlays/{imageId}?token=`: an overlay's bytes.
pub const OVERLAY_IMAGE_ROUTE: &str = "/cloud/overlays/{id}";
/// The program page takes an overlay of at most 2 MiB (wire section 6.3).
pub const OVERLAY_MAX_BYTES: usize = 2 * 1024 * 1024;

/// The event's payload. `set` names the picture by `imageId`; the renderer
/// fetches it and streams it on `videorc.overlay.set` with the attributes
/// of section 6.3. `clear` becomes `videorc.overlay.clear`.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum CloudRoomOverlayEvent {
    #[serde(rename_all = "camelCase")]
    Set {
        show_id: String,
        slot: CloudOverlaySlot,
        orientation: CloudOverlayOrientation,
        rect: CloudOverlayRect,
        /// Whole seconds; absent on an overlay that stays until cleared.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ttl_seconds: Option<u64>,
        mime_type: String,
        image_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Clear {
        show_id: String,
        slot: CloudOverlaySlot,
        orientation: CloudOverlayOrientation,
    },
}

/// Hands an overlay event to the renderer (`AppState::emit_event`).
pub type CloudOverlayHook = Arc<dyn Fn(CloudRoomOverlayEvent) + Send + Sync>;

/// An overlay that is up on a managed talk show, with its bytes.
#[derive(Clone)]
pub(crate) struct StoredOverlay {
    image_id: String,
    slot: CloudOverlaySlot,
    orientation: CloudOverlayOrientation,
    rect: CloudOverlayRect,
    ttl_seconds: Option<u64>,
    mime_type: &'static str,
    bytes: axum::body::Bytes,
}

impl StoredOverlay {
    fn set_event(&self, show_id: &str) -> CloudRoomOverlayEvent {
        CloudRoomOverlayEvent::Set {
            show_id: show_id.to_string(),
            slot: self.slot,
            orientation: self.orientation,
            rect: self.rect,
            ttl_seconds: self.ttl_seconds,
            mime_type: self.mime_type.to_string(),
            image_id: self.image_id.clone(),
        }
    }
}

/// An overlay's image as the page takes it: PNG, JPEG or WebP, at most
/// `max_bytes`. A PNG inside the limit goes as it is. A larger one with no
/// transparency (a full-frame takeover) becomes a JPEG at its own size; one
/// that needs its transparency is scaled down as a PNG.
fn fit_overlay_image(png: Vec<u8>, max_bytes: usize) -> Result<(Vec<u8>, &'static str)> {
    use anyhow::Context as _;
    if png.len() <= max_bytes {
        return Ok((png, "image/png"));
    }
    let decoded = image::load_from_memory(&png).context("The overlay image did not decode.")?;
    let opaque = !decoded.color().has_alpha()
        || decoded.to_rgba8().pixels().all(|pixel| pixel[3] == u8::MAX);
    if opaque {
        let rgb = decoded.to_rgb8();
        for quality in [88, 75, 60] {
            let mut out = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
                .encode_image(&rgb)
                .context("The overlay image could not be re-encoded as JPEG.")?;
            if out.len() <= max_bytes {
                return Ok((out, "image/jpeg"));
            }
        }
    }
    let fitted = crate::cloud_control_web::fit_hold_image(png, u32::MAX, max_bytes)?;
    Ok((fitted, "image/png"))
}

#[derive(Debug, Deserialize)]
pub(crate) struct OverlayImageQuery {
    token: String,
}

/// `GET /cloud/overlays/{imageId}`: the bytes of an overlay that is up, for
/// the renderer and nobody else (the backend's own token). An id that is
/// not up any more is a 404: the renderer then sends nothing.
pub(crate) async fn overlay_image_handler(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    axum::extract::Path(image_id): axum::extract::Path<String>,
    axum::extract::Query(query): axum::extract::Query<OverlayImageQuery>,
) -> axum::response::Response {
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse as _;
    if crate::backend_authority::authenticate_backend_token(
        &query.token,
        &state.token,
        &state.admin_token,
    )
    .is_none()
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let found = lock(&state.cloud_show).overlay_image(&image_id);
    match found {
        Some((mime_type, bytes)) => (
            [
                (header::CONTENT_TYPE, mime_type),
                (header::CACHE_CONTROL, "no-store"),
                // The renderer reads it with `fetch`, as it reads the
                // proof surface's frames.
                (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
            ],
            bytes,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The one answer that carries a token (`cloud.room.token.refresh`).
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoomTokenRefreshAnswer {
    pub host_token: String,
    pub url: String,
    /// `host:<showId>`: what the guest page trusts the stage topic from.
    pub identity: String,
    pub show_id: String,
}

impl std::fmt::Debug for RoomTokenRefreshAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoomTokenRefreshAnswer")
            .field("host_token", &"••••")
            .field("url", &self.url)
            .field("identity", &self.identity)
            .field("show_id", &self.show_id)
            .finish()
    }
}

/// The host's LiveKit identity for a show (the web's `hostIdentity`).
pub fn host_identity(show_id: &str) -> String {
    format!("host:{show_id}")
}

/// The people the runner flags on stage, the host first and always (D8:
/// the runner composes only who the stage names, so a stage without the
/// host would take their camera and mic out of the program). The runner
/// itself is never a person on stage.
pub(crate) fn runner_on_stage(host: &str, participants: &[RunnerParticipant]) -> Vec<String> {
    let mut on_stage = vec![host.to_string()];
    for participant in participants {
        if participant.on_stage
            && participant.identity != host
            && !participant.identity.starts_with("runner:")
            && !participant.identity.is_empty()
            && !on_stage.contains(&participant.identity)
            && on_stage.len() < MAX_ON_STAGE
        {
            on_stage.push(participant.identity.clone());
        }
    }
    on_stage
}

/// What [`CloudShowContext::legs_end_of`] did, as `cloud.show.legs.end`
/// answers it: the status, with `endedShowId` beside its fields.
#[derive(Debug, Clone, Serialize)]
pub struct LegsEnd {
    #[serde(flatten)]
    pub status: CloudStatus,
    /// The show whose platform legs ended; none when the show it was held to
    /// is gone and nothing was sent. The status can name another show by then.
    #[serde(rename = "endedShowId", skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
}

/// What End livestream reads when the runner refused `legs.end` or never
/// answered: the problem itself, and what to do. The legs are still up.
pub fn legs_end_failure(problem: &str) -> String {
    let problem = problem.trim().trim_end_matches('.');
    if problem.is_empty() {
        "Couldn't end the livestream. Try again, or close the room.".to_string()
    } else {
        format!("Couldn't end the livestream: {problem}. Try again, or close the room.")
    }
}

// --- The camera hand-over (D6) -----------------------------------------------

/// What the backend does with its camera at the room's edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraHandover {
    /// The room opens: stop the preview camera with reason `talk-show` and
    /// refuse `preview.camera.start` until it comes back. Refused while a
    /// separate-source take records the camera (the ISO-take trap).
    Lend,
    /// The room closed: the preview camera may run again.
    Return,
}

pub type CloudCameraHook = Arc<
    dyn Fn(CameraHandover) -> Pin<Box<dyn Future<Output = std::result::Result<(), String>> + Send>>
        + Send
        + Sync,
>;

/// `cloud.room.requests`: one per new request, for the Studio's alert.
pub type CloudRequestHook = Arc<dyn Fn(CloudRoomRequest) + Send + Sync>;

// --- The runtime's talk-show state --------------------------------------------

/// What this desktop holds about its open room. Lives beside `show` in the
/// runtime; cleared with it. No token: the renderer asks for a fresh one
/// through `room_token` on every join (review L4), so none is kept here.
#[derive(Clone)]
pub(crate) struct TalkShowState {
    pub phase: CloudRoomPhase,
    pub invite: Option<ShowInvite>,
    pub door_open: bool,
    /// Plan 267 G2: the host's switch and the web's offer.
    pub guest_channels: bool,
    pub guest_channels_available: bool,
    pub title: Option<String>,
    pub platforms: Vec<String>,
    pub limits: Option<TalkLimits>,
    pub requests: Vec<CloudRoomRequest>,
    pub guests: Vec<CloudRoomGuest>,
    pub declined_count: u32,
    pub stage: CloudStage,
    pub client: CloudRoomClientState,
    pub message: Option<String>,
    pub live: bool,
    /// When this desktop last handed destinations over (`CloudRoomStatus::live_since`).
    pub live_since: Option<String>,
    /// A `stage.set` of this desktop's own reached the runner: from then on
    /// the status shows this desktop's stage, not the runner's layout.
    pub stage_sent: bool,
    /// The guests long-poll's cursor and the generation its task checks.
    pub poll_cursor: Option<String>,
    pub poll_generation: u64,
    pub seen_requests: HashSet<String>,
    /// The guests the last guests answer of this room listed. `None` until
    /// the first one: after a restart nobody is known yet, so nobody has
    /// "left" (plan 254 D1, the #1554 known-room rule).
    pub polled_guests: Option<HashSet<String>>,
    /// Guests an earlier answer listed and a later one did not: they left,
    /// or were removed or banned (the web lists a guest while their request
    /// is let in). They stay off the stage until the web lists them again.
    pub departed_guests: HashSet<String>,
    /// A stage a departed guest was taken off has not reached Videorc Cloud
    /// yet: the next guests answer sends it again.
    pub departed_stage_owed: bool,
    /// Plan 234 (web control): the overlays that are up, one per slot and
    /// orientation, with their bytes. Empty on a node show.
    pub(crate) overlays: Vec<StoredOverlay>,
    pub(crate) avatar_applied: Option<(std::time::Instant, bool, bool)>,
}

impl std::fmt::Debug for TalkShowState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TalkShowState")
            .field("phase", &self.phase)
            .field("invite", &self.invite)
            .field("door_open", &self.door_open)
            .field("stage", &self.stage)
            .field("client", &self.client)
            .field("live", &self.live)
            .finish()
    }
}

impl TalkShowState {
    /// Plan 267 G2: the switch and the web's offer, from any room answer
    /// (the create, a PATCH, a resume's GET), so the switch never waits on
    /// itself to appear.
    pub(crate) fn note_guest_channels(&mut self, room: &RoomSettingsRecord) {
        self.guest_channels = room.guest_channels;
        self.guest_channels_available = room.features.guest_channels;
    }

    /// A room that just opened or was resumed. The stage starts as the
    /// runner's own default, the host alone on Solo (plan 224 D8): a Bring
    /// on edits this stage, so the first `stage.set` always names the host
    /// and the host's camera and mic never leave the program.
    fn new(settings: RoomSettingsRecord, invite: Option<ShowInvite>, show_id: &str) -> Self {
        Self {
            phase: CloudRoomPhase::Open,
            invite,
            door_open: settings.open_door,
            guest_channels: settings.guest_channels,
            guest_channels_available: settings.features.guest_channels,
            title: (!settings.title.is_empty()).then_some(settings.title),
            platforms: settings.platforms,
            limits: Some(settings.limits),
            requests: Vec::new(),
            guests: Vec::new(),
            declined_count: 0,
            stage: CloudStage {
                layout: CloudStageLayout::Solo,
                on_stage: vec![host_identity(show_id)],
                spotlight: None,
                screen: None,
                screens: Vec::new(),
                host_shape: None,
            },
            client: CloudRoomClientState::Idle,
            message: None,
            live: false,
            live_since: None,
            stage_sent: false,
            poll_cursor: None,
            poll_generation: 0,
            seen_requests: HashSet::new(),
            polled_guests: None,
            departed_guests: HashSet::new(),
            departed_stage_owed: false,
            overlays: Vec::new(),
            avatar_applied: None,
        }
    }

    /// One answer of the guests long-poll (plan 254 D1). A guest the answer
    /// before listed and this one does not has left the show: an explicit
    /// Leave, a Remove or a Ban, the only ways off the web's list. They come
    /// off the stage, the spotlight and the screens. A guest whose connection
    /// only dropped is still listed, and keeps their place ("Back in a
    /// moment", plan 249 D12). The first answer of a room prunes nobody.
    /// Returns the requests not seen before, and whether the stage changed.
    fn take_guests_answer(&mut self, answer: GuestsAnswer) -> (Vec<CloudRoomRequest>, bool) {
        let new_requests: Vec<CloudRoomRequest> = answer
            .requests
            .iter()
            .filter(|request| self.seen_requests.insert(request.request_id.clone()))
            .cloned()
            .collect();
        let listed: HashSet<String> = answer
            .guests
            .iter()
            .map(|guest| guest.guest_id.clone())
            .collect();
        self.departed_guests.retain(|guest| !listed.contains(guest));
        if let Some(before) = self.polled_guests.take() {
            self.departed_guests
                .extend(before.into_iter().filter(|guest| !listed.contains(guest)));
        }
        self.polled_guests = Some(listed);
        let mut stage_changed = false;
        for guest in &self.departed_guests {
            stage_changed |= self.stage.take_off(guest);
        }
        self.requests = answer.requests;
        self.guests = answer.guests;
        self.declined_count = answer.declined_count;
        (new_requests, stage_changed)
    }

    pub(crate) fn status(&self, runner_room: Option<&RunnerRoomState>) -> CloudRoomStatus {
        CloudRoomStatus {
            phase: self.phase,
            invite_url: self
                .invite
                .as_ref()
                .map(|invite| videorc_protocol::web_hosts::guest_link(&invite.url)),
            invite_expires_at: self
                .invite
                .as_ref()
                .and_then(|invite| invite.expires_at.clone()),
            door_open: self.door_open,
            title: self.title.clone(),
            platforms: self.platforms.clone(),
            requests: self.requests.clone(),
            guests: self.guests.clone(),
            declined_count: self.declined_count,
            participants: runner_room
                .map(|room| {
                    room.participants
                        .iter()
                        .map(CloudRoomParticipant::from_runner)
                        .collect()
                })
                .unwrap_or_default(),
            stage: self.stage.clone(),
            host_away: runner_room.is_some_and(|room| room.host_away),
            connected: runner_room.is_some_and(|room| room.connected),
            limits: self.limits,
            client: self.client,
            return_enabled: runner_room.is_some_and(|room| room.return_enabled),
            stage_set: runner_room.is_some_and(|room| room.stage_set),
            shown: runner_room.and_then(|room| room.shown.clone()),
            live: self.live,
            live_since: self.live_since.clone(),
            message: self.message.clone(),
            guest_channels: self.guest_channels,
            guest_channels_available: self.guest_channels_available,
            guest_legs: runner_room
                .map(|room| room.guest_legs.clone())
                .unwrap_or_default(),
        }
    }
}

impl CloudShowRuntime {
    /// Plan 234: the bytes of an overlay that is up on a managed talk show,
    /// by the id its event named, with their type.
    pub(crate) fn overlay_image(
        &self,
        image_id: &str,
    ) -> Option<(&'static str, axum::body::Bytes)> {
        self.talk.as_ref().and_then(|talk| {
            talk.overlays
                .iter()
                .find(|overlay| overlay.image_id == image_id)
                .map(|overlay| (overlay.mime_type, overlay.bytes.clone()))
        })
    }

    /// A room this desktop holds (opening, open or closing).
    pub fn talk_show_open(&self) -> bool {
        self.talk.as_ref().is_some_and(|talk| {
            matches!(
                talk.phase,
                CloudRoomPhase::Opening | CloudRoomPhase::Open | CloudRoomPhase::Closing
            )
        })
    }

    /// Plan 254 S4: the show whose room this desktop holds. Its chat, viewers
    /// and Sidekick are named by this id and live and die with the room,
    /// never with a local Clips session that runs beside it.
    pub fn held_talk_show_id(&self) -> Option<String> {
        if !self.talk_show_open() {
            return None;
        }
        self.show.as_ref().map(|show| show.record.id.clone())
    }

    /// S4: a local preview is never evidence that a cloud output can show a
    /// generated bubble. Renderer reports expire and are reset on room loss.
    pub fn room_avatar_visible(&self, stream: bool, recording: bool) -> Option<bool> {
        self.talk_show_room_show_id()?;
        let talk = self.talk.as_ref()?;
        let visible = talk
            .avatar_applied
            .is_some_and(|(at, on_stream, in_recording)| {
                avatar_observation_visible(
                    at.elapsed(),
                    (stream, recording),
                    (on_stream, in_recording),
                    (
                        talk.live,
                        self.runner
                            .as_ref()
                            .and_then(|runner| runner.recording.as_ref())
                            .is_some_and(|r| r.active),
                    ),
                )
            });
        Some(visible && talk.client == CloudRoomClientState::Connected)
    }

    pub fn report_room_avatar(&mut self, show_id: &str, stream: bool, recording: bool) -> bool {
        if self.talk_show_room_show_id().as_deref() != Some(show_id) {
            return false;
        }
        if let Some(talk) = self.talk.as_mut() {
            talk.avatar_applied = Some((std::time::Instant::now(), stream, recording));
        }
        true
    }

    /// The show id while the room is open, on air or not. A takeover goes to
    /// the room from here: put up before Go Live, it is already on the
    /// program when the first leg starts (a managed program page that joins
    /// later gets it again through `resend_untimed_overlays`; a node keeps it
    /// for its runner).
    pub fn talk_show_room_show_id(&self) -> Option<String> {
        let talk = self.talk.as_ref()?;
        if talk.phase != CloudRoomPhase::Open {
            return None;
        }
        self.show.as_ref().map(|show| show.record.id.clone())
    }

    /// The runner's stage as the status shows it, once a `stage.set` landed
    /// (the agent's re-handed one after a resume): until this desktop sends
    /// a stage of its own, the runner's layout and the people it flags on
    /// stage are the ones shown, so the first Bring on after a resume edits
    /// the stage the program has (H2), with the host always first.
    pub(crate) fn talk_layout_from_runner(&mut self) {
        let Some(room) = self.runner.as_ref().and_then(|runner| runner.room.as_ref()) else {
            return;
        };
        if !room.stage_set {
            return;
        }
        let Some(show_id) = self.show.as_ref().map(|show| show.record.id.clone()) else {
            return;
        };
        let Some(talk) = self.talk.as_mut() else {
            return;
        };
        if talk.stage_sent {
            return;
        }
        if let Some(stage) = room.stage.as_ref().filter(|stage| stage.validate().is_ok()) {
            talk.stage = stage.clone();
            return;
        }
        if let Some(layout) = CloudStageLayout::parse(&room.layout) {
            talk.stage.layout = layout;
        }
        talk.stage.on_stage = runner_on_stage(&host_identity(&show_id), &room.participants);
    }

    /// On air comes from the runner (D17, the wire notes on `legs.end`): a
    /// talk show is on air while the runner holds platform legs, whatever
    /// its `phase` says. The clock (`live_since`) is this desktop's own
    /// hand-over: Go Live sets it, `legs.end` clears it, and a resume leaves
    /// it absent so the runner's `liveSeconds` is the clock.
    pub(crate) fn talk_live_from_runner(&mut self) {
        let Some(runner) = self.runner.as_ref() else {
            return;
        };
        let on_air = !runner.legs.is_empty();
        if let Some(talk) = self.talk.as_mut() {
            talk.live = on_air;
        }
    }
}

/// Plan 224 D15 (B, the owner's answer through plan 221 U3): the one lock
/// sentence for talk shows. Premium seats one guest and Max five, so the
/// lowest plan with guests is named; the renderer's Guests tab
/// (`GUESTS_PREMIUM_REASON`) and the web's 403 say the same words.
pub const TALK_SHOWS_LOCK_MESSAGE: &str = "Talk shows with guests come with Videorc Premium.";

/// `cloud.room.open` refused before anything reaches the web.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomOpenRefusal {
    SignedOut,
    NotEntitled,
    ShowLive,
    SessionActive,
    CameraBusy(String),
}

impl RoomOpenRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::SignedOut => "cloud-signed-out",
            Self::NotEntitled => "cloud-not-entitled",
            Self::ShowLive => "cloud-show-live",
            Self::SessionActive => "cloud-room-session-active",
            Self::CameraBusy(_) => "cloud-room-camera-busy",
        }
    }
}

impl std::fmt::Display for RoomOpenRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SignedOut => write!(f, "Sign in to Videorc to open a room."),
            Self::NotEntitled => write!(f, "{TALK_SHOWS_LOCK_MESSAGE}"),
            Self::ShowLive => write!(
                f,
                "A show is already live through Videorc Cloud. End it first."
            ),
            Self::SessionActive => {
                write!(
                    f,
                    "Stop the recording or the livestream, then open the room."
                )
            }
            Self::CameraBusy(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for RoomOpenRefusal {}

/// Follow-up calls spend the same managed RPC budget as the first call.
/// `None` preserves the node socket's original timing and behaviour.
async fn within_room_budget<T>(
    deadline: Option<tokio::time::Instant>,
    work: impl std::future::Future<Output = T>,
) -> std::result::Result<T, String> {
    match deadline {
        Some(deadline) => tokio::time::timeout_at(deadline, work)
            .await
            .map_err(|_| "The cloud request timed out. Try again.".to_string()),
        None => Ok(work.await),
    }
}

// The provider is not known until create returns. Reserve its existing 20 s
// timeout, plus 1 s for the first state, within the managed 22 s RPC budget.
// Only local preparation gets this bound; node create/socket timing is unchanged.
const ROOM_PREPARE_BUDGET: Duration = Duration::from_secs(1);

/// Plan 249 S17: refuse what a cloud room can't send before the camera is
/// lent or anything is created (mirrors `shared/cloud-output-profile.ts`
/// `managedOutputProblem`; the web refuses the same). Above 1080p nothing is
/// measured, so it is refused, never sent as 1080p under that claim. A 60 fps
/// or higher-bitrate request is admitted and disclosed in the profile.
fn validate_room_outputs(outputs: &[crate::cloud_show::CloudTestOutput]) -> Result<()> {
    use crate::streaming::StreamOutputOrientation;
    if outputs.is_empty()
        || outputs.len() > 2
        || (outputs.len() == 2 && outputs[0].orientation == outputs[1].orientation)
    {
        bail!("Choose one output per orientation before opening the room.");
    }
    for output in outputs {
        let (width, height) = match output.orientation {
            StreamOutputOrientation::Horizontal => (1920_u32, 1080_u32),
            StreamOutputOrientation::Vertical => (1080_u32, 1920_u32),
        };
        if output.width == 0 || output.height == 0 || output.fps == 0 || output.video_kbps == 0 {
            bail!("Cloud room outputs need a size, a frame rate and a bitrate.");
        }
        if u64::from(output.width) * u64::from(height)
            != u64::from(output.height) * u64::from(width)
        {
            match output.orientation {
                StreamOutputOrientation::Horizontal => {
                    bail!("A horizontal cloud output must be 16:9.")
                }
                StreamOutputOrientation::Vertical => bail!("A vertical cloud output must be 9:16."),
            }
        }
        if output.width > width || output.height > height {
            let label = if output.width.max(output.height) <= 2560 {
                "1440p"
            } else if output.width.max(output.height) <= 3840 {
                "4K"
            } else {
                "This size"
            };
            bail!(
                "Cloud talk shows send 1080p. {label} hasn't been measured on cloud outputs yet, so it can't be used. Choose 1080p or lower for the room, or stream directly."
            );
        }
        if output.fps > 60 {
            bail!("Cloud talk shows send at most 60 fps.");
        }
    }
    Ok(())
}

impl<W: CloudWebApi, C: ControlConnector> CloudShowContext<W, C> {
    fn return_room_camera_in_background(&self) -> tokio::task::JoinHandle<()> {
        let camera = self.hooks.camera.clone();
        let slot = self.slot.clone();
        lock(&slot).room_camera_returning = true;
        tokio::spawn(async move {
            if !matches!(
                tokio::time::timeout(
                    crate::cloud_control_web::CONTROL_INTENT_BUDGET,
                    camera(CameraHandover::Return),
                )
                .await,
                Ok(Ok(()))
            ) {
                tracing::warn!("The failed room open could not return the camera in time.");
            }
            lock(&slot).room_camera_returning = false;
        })
    }

    async fn return_room_camera_until(&self, deadline: tokio::time::Instant) {
        // Dropping a JoinHandle detaches it: a camera return which outlasts
        // this RPC still finishes, with its own bounded lifetime.
        let task = self.return_room_camera_in_background();
        let _ = tokio::time::timeout_at(deadline, task).await;
    }

    async fn clean_up_failed_room_open(&self, bearer: &str, show_id: &str, managed: bool) {
        if !managed {
            let _ = self.web.end_show(bearer, show_id).await;
            let _ = (self.hooks.camera)(CameraHandover::Return).await;
            return;
        }
        // Persist ownership before returning the RPC error. Cleanup has its
        // own budget, and a failed End leaves launch/Go Live recovery armed.
        {
            let mut runtime = lock(&self.slot);
            runtime.keep_remembering(show_id);
            runtime.failed_room_open_end = Some(show_id.to_string());
            runtime.failed_room_cleanup_generation =
                runtime.failed_room_cleanup_generation.wrapping_add(1);
        }
        self.hooks.emit_from(&self.slot);
        self.return_room_camera_in_background();
        self.retry_failed_room_end(bearer, show_id);
    }

    /// One cleanup attempt at a time. A timeout is not proof the server
    /// cancelled End, so keep the recovery barrier until termination is known.
    pub(crate) fn retry_failed_room_end(&self, bearer: &str, show_id: &str) {
        {
            let mut runtime = lock(&self.slot);
            if runtime.failed_room_open_end.as_deref() != Some(show_id)
                || runtime.failed_room_end_in_flight
            {
                return;
            }
            runtime.failed_room_end_in_flight = true;
        }
        let context = self.clone();
        let bearer = bearer.to_string();
        let show_id = show_id.to_string();
        tokio::spawn(async move {
            let confirmed = matches!(
                tokio::time::timeout(
                    crate::cloud_control_web::CONTROL_INTENT_BUDGET,
                    context.web.end_show(&bearer, &show_id),
                )
                .await,
                Ok(Ok(()))
            );
            {
                let mut runtime = lock(&context.slot);
                if runtime.failed_room_open_end.as_deref() == Some(&show_id) {
                    runtime.failed_room_end_in_flight = false;
                    if confirmed {
                        runtime.failed_room_open_end = None;
                        runtime.forget_failed_open_if_remembered(&show_id);
                    }
                }
            }
            context.hooks.emit_from(&context.slot);
        });
    }

    fn room_rpc_deadline(&self) -> Option<tokio::time::Instant> {
        lock(&self.slot)
            .show
            .as_ref()
            .filter(|show| show.control.transport_kind() == ControlKind::Web)
            .map(|_| tokio::time::Instant::now() + crate::cloud_control_web::CONTROL_INTENT_BUDGET)
    }

    /// "Open the room" (D17): create the talk show, join its control socket,
    /// lend the camera, start the guests long-poll. The renderer joins the
    /// LiveKit room when the status says `open` (C-G4).
    pub async fn open_room(
        &self,
        bearer: Option<String>,
        params: RoomOpenParams,
        session_active: bool,
    ) -> Result<CloudStatus> {
        let _opening = lock(&self.slot)
            .room_open_gate
            .clone()
            .try_lock_owned()
            .map_err(|_| {
                RoomOpenRefusal::CameraBusy(
                    "A room is already opening. Try again when it finishes.".into(),
                )
            })?;
        let started = tokio::time::Instant::now();
        let Some(bearer) = bearer else {
            return Err(RoomOpenRefusal::SignedOut.into());
        };
        {
            let runtime = lock(&self.slot);
            if !runtime.entitlement.talk_shows() {
                return Err(RoomOpenRefusal::NotEntitled.into());
            }
            if runtime.room_camera_returning {
                return Err(RoomOpenRefusal::CameraBusy(
                    "The camera is still returning from the previous room. Try again.".to_string(),
                )
                .into());
            }
            if runtime.failed_room_open_end.is_some() {
                bail!("The previous room is still closing. Try again.");
            }
            if runtime.show.is_some() || runtime.talk.is_some() {
                return Err(RoomOpenRefusal::ShowLive.into());
            }
            if session_active {
                return Err(RoomOpenRefusal::SessionActive.into());
            }
        }
        validate_room_outputs(&params.outputs)?;
        // These local steps precede provider selection. If they stall, no
        // create starts; returning the camera cannot extend the RPC deadline.
        match tokio::time::timeout_at(started + ROOM_PREPARE_BUDGET, async {
            self.cancel_test().await;
            (self.hooks.camera)(CameraHandover::Lend).await
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(message)) => return Err(RoomOpenRefusal::CameraBusy(message).into()),
            Err(_) => {
                self.return_room_camera_until(
                    started + crate::cloud_control_web::CONTROL_INTENT_BUDGET,
                )
                .await;
                bail!("Preparing the room timed out. Try again.");
            }
        }
        let outputs: Vec<ShowOutputSpec> =
            crate::recording::cloud_test_output_specs(&params.outputs);
        let hold_max_seconds = lock(&self.slot).settings.hold_max_seconds;
        let platforms = params.platforms.clone().unwrap_or_default();
        let request = CreateShowRequest {
            device: self.request_device().await,
            kind: "talk".to_string(),
            outputs,
            hold_max_seconds,
            client: client_info(),
            preferred_region: None,
            room: Some(CreateShowRoom {
                return_width: RETURN_WIDTH,
                return_height: RETURN_HEIGHT,
                title: params
                    .title
                    .clone()
                    .filter(|title| !title.trim().is_empty()),
                platforms: platforms.clone(),
            }),
        };
        let created = match tokio::time::timeout(
            crate::videorc_api::CLOUD_CREATE_TIMEOUT,
            self.web.create_show(&bearer, &request),
        )
        .await
        .unwrap_or_else(|_| {
            Err(CloudApiError::Transport(
                "Creating the room timed out.".to_string(),
            ))
        }) {
            Ok(created) => created,
            // The web's 403 for talk shows reads as the same lock (L1).
            Err(CloudApiError::NotEntitled) => {
                self.return_room_camera_until(
                    started + crate::cloud_control_web::CONTROL_INTENT_BUDGET,
                )
                .await;
                return Err(RoomOpenRefusal::NotEntitled.into());
            }
            Err(error) => {
                self.return_room_camera_until(
                    started + crate::cloud_control_web::CONTROL_INTENT_BUDGET,
                )
                .await;
                return Err(anyhow::Error::new(error));
            }
        };
        let show_id = created.show.id.clone();
        let managed = created.control.transport_kind() == ControlKind::Web;
        let deadline = managed.then_some(started + crate::cloud_control_web::CONTROL_INTENT_BUDGET);
        // The create's host token is never kept (L4): the renderer joins
        // with a fresh one through `room_token`.
        let (Some(_), Some(invite)) = (created.room.as_ref(), created.invite.clone()) else {
            self.clean_up_failed_room_open(&bearer, &show_id, managed)
                .await;
            bail!("Videorc Cloud created the show without a room.");
        };
        // The socket's address carries the show token and the keys, so it is
        // checked before anything connects. Web control (plan 234) has no
        // address of its own: its routes are the API's, over TLS.
        if created.control.transport_kind() == ControlKind::Node
            && let Some(problem) =
                crate::cloud_show::control_url_problem(&created.control.url, cfg!(debug_assertions))
        {
            self.clean_up_failed_room_open(&bearer, &show_id, managed)
                .await;
            bail!("{problem}");
        }
        let (transport, welcome) = match within_room_budget(
            deadline,
            self.open_control(&bearer, &show_id, &created.control),
        )
        .await
        .unwrap_or_else(|message| Err(HelloFailure::Transport(message)))
        {
            Ok(connected) => connected,
            Err(failure) => {
                self.clean_up_failed_room_open(&bearer, &show_id, managed)
                    .await;
                let message = match failure {
                    HelloFailure::BadToken => "the node refused the show token".to_string(),
                    HelloFailure::NoSuchShow => "the node does not know the show".to_string(),
                    HelloFailure::Transport(message) => message,
                };
                bail!("Videorc Cloud could not be reached for the room: {message}");
            }
        };
        if let Some(allowance) = created.allowance.clone() {
            lock(&self.slot).replace_allowance(Some(allowance));
        }
        let generation = {
            let mut runtime = lock(&self.slot);
            runtime.failed = None;
            runtime.fallback = None;
            runtime.stopped_by = None;
            runtime.show = Some(ActiveShow {
                record: created.show.clone(),
                control: created.control.clone(),
                ingest: Some(created.ingest.clone()),
                session_id: None,
                destinations: Vec::new(),
                handed_over: false,
                hold_image_png_base64: None,
                resuming: false,
            });
            runtime.end_reason = None;
            runtime.message = None;
            runtime.restart = None;
            let mut talk = TalkShowState::new(
                RoomSettingsRecord {
                    title: params.title.unwrap_or_default(),
                    platforms,
                    open_door: false,
                    limits: created.limits.unwrap_or_default(),
                    // Plan 267 G2: the web's offer, from the create answer.
                    features: created.features,
                    ..RoomSettingsRecord::default()
                },
                Some(invite),
                &show_id,
            );
            talk.poll_generation = runtime.generation + 1;
            let generation = talk.poll_generation;
            runtime.talk = Some(talk);
            generation
        };
        install_control_loop(
            self,
            bearer.clone(),
            created.control.clone(),
            show_id.clone(),
            transport,
            welcome,
        );
        self.spawn_guests_poll(bearer, show_id, generation);
        self.hooks.emit_from(&self.slot);
        Ok(lock(&self.slot).status())
    }

    /// "Close the room" (D17): end the show (its legs, its recording, the
    /// room), stop the guests poll, take the camera back.
    pub async fn close_room(&self, bearer: Option<String>) -> Result<CloudStatus> {
        let held = {
            let mut runtime = lock(&self.slot);
            match runtime.talk.as_mut() {
                Some(talk) => {
                    talk.phase = CloudRoomPhase::Closing;
                    true
                }
                None => false,
            }
        };
        if !held {
            return Ok(lock(&self.slot).status());
        }
        self.hooks.emit_from(&self.slot);
        let status = self.end_current_show(bearer).await;
        match &status {
            Ok(confirmed) if !matches!(confirmed.phase, crate::cloud_show::CloudPhase::Ending) => {
                self.forget_talk_show().await
            }
            _ => {
                if let Some(talk) = lock(&self.slot).talk.as_mut() {
                    talk.phase = CloudRoomPhase::Open;
                }
                self.hooks.emit_from(&self.slot);
            }
        }
        status
    }

    /// The talk-show state goes with the show: on Close, on the runner's end
    /// and on the web saying the show is gone. The camera comes back once.
    pub(crate) async fn forget_talk_show(&self) {
        let held = lock(&self.slot).talk.take().is_some();
        if held {
            // Release the renderer's host tracks before the native preview
            // takes the camera back (also used by hand-off, without Close).
            self.hooks.emit_from(&self.slot);
            if let Err(message) = (self.hooks.camera)(CameraHandover::Return).await {
                tracing::warn!("The talk show could not return the camera: {message}");
            }
            self.hooks.emit_from(&self.slot);
        }
    }

    /// A fresh host token for a reconnect or a resume (C-G4, C-G8). The one
    /// answer with a token in it; never logged.
    pub async fn room_token(&self, bearer: Option<String>) -> Result<RoomTokenRefreshAnswer> {
        let Some(bearer) = bearer else {
            bail!("Sign in to Videorc to join the room.");
        };
        let show_id = self.open_room_show_id()?;
        let answer = self
            .web
            .room_token(&bearer, &show_id)
            .await
            .map_err(anyhow::Error::new)?;
        Ok(RoomTokenRefreshAnswer {
            host_token: answer.host_token,
            url: answer.url,
            identity: host_identity(&show_id),
            show_id,
        })
    }

    /// "New link" (D5): the old slug dies on its next request.
    pub async fn rotate_invite(&self, bearer: Option<String>) -> Result<CloudStatus> {
        let bearer = bearer_or_bail(bearer)?;
        let show_id = self.open_room_show_id()?;
        let invite = self
            .web
            .rotate_invite(&bearer, &show_id)
            .await
            .map_err(anyhow::Error::new)?;
        if let Some(talk) = lock(&self.slot).talk.as_mut() {
            talk.invite = Some(invite);
            // The old link's waiting requests expire with it (the web).
            talk.requests.clear();
        }
        self.hooks.emit_from(&self.slot);
        Ok(lock(&self.slot).status())
    }

    /// "Let anyone with the link in backstage" (D4), off by default.
    pub async fn set_door(&self, bearer: Option<String>, open: bool) -> Result<CloudStatus> {
        let bearer = bearer_or_bail(bearer)?;
        let show_id = self.open_room_show_id()?;
        let answer = self
            .web
            .patch_room(
                &bearer,
                &show_id,
                &RoomPatch {
                    open_door: Some(open),
                    ..RoomPatch::default()
                },
            )
            .await
            .map_err(anyhow::Error::new)?;
        if let Some(talk) = lock(&self.slot).talk.as_mut() {
            talk.door_open = answer.room.open_door;
            talk.limits = Some(answer.room.limits);
            talk.note_guest_channels(&answer.room);
        }
        self.hooks.emit_from(&self.slot);
        Ok(lock(&self.slot).status())
    }

    /// Plan 267 G2: "Guests can stream the show to their channels", off by
    /// default (D3). Its own PATCH: an older web that refuses the field
    /// leaves the door and the rest of the room as they were.
    pub async fn set_guest_channels(
        &self,
        bearer: Option<String>,
        enabled: bool,
    ) -> Result<CloudStatus> {
        let bearer = bearer_or_bail(bearer)?;
        let show_id = self.open_room_show_id()?;
        let answer = self
            .web
            .patch_room(
                &bearer,
                &show_id,
                &RoomPatch {
                    guest_channels: Some(enabled),
                    ..RoomPatch::default()
                },
            )
            .await
            .map_err(anyhow::Error::new)?;
        if let Some(talk) = lock(&self.slot).talk.as_mut() {
            talk.note_guest_channels(&answer.room);
        }
        self.hooks.emit_from(&self.slot);
        Ok(lock(&self.slot).status())
    }

    /// The platform names for the consent line (D13), sent when Go Live
    /// knows them; best effort, the room is open either way.
    pub async fn set_room_platforms(&self, bearer: &str, platforms: Vec<String>) {
        let Ok(show_id) = self.open_room_show_id() else {
            return;
        };
        match self
            .web
            .patch_room(
                bearer,
                &show_id,
                &RoomPatch {
                    platforms: Some(platforms.clone()),
                    ..RoomPatch::default()
                },
            )
            .await
        {
            Ok(answer) => {
                if let Some(talk) = lock(&self.slot).talk.as_mut() {
                    talk.platforms = platforms;
                    talk.note_guest_channels(&answer.room);
                }
            }
            Err(error) => {
                tracing::info!("The room's platform names did not reach videorc.com: {error}");
            }
        }
    }

    /// Let in or Decline (D4).
    pub async fn decide_guest(
        &self,
        bearer: Option<String>,
        params: GuestDecideParams,
    ) -> Result<CloudStatus> {
        let bearer = bearer_or_bail(bearer)?;
        let show_id = self.open_room_show_id()?;
        self.web
            .decide_request(&bearer, &show_id, &params.request_id, params.decision)
            .await
            .map_err(anyhow::Error::new)?;
        if let Some(talk) = lock(&self.slot).talk.as_mut() {
            talk.requests
                .retain(|request| request.request_id != params.request_id);
        }
        self.hooks.emit_from(&self.slot);
        Ok(lock(&self.slot).status())
    }

    /// Mute, Remove, Ban, Rename, the screen share (D14). A ban replaces
    /// the invite; a remove takes the guest off the stage too.
    pub async fn act_on_guest(
        &self,
        bearer: Option<String>,
        params: GuestActParams,
    ) -> Result<CloudStatus> {
        let deadline = self.room_rpc_deadline();
        let bearer = bearer_or_bail(bearer)?;
        let show_id = self.open_room_show_id()?;
        if params.action == GuestAction::Rename
            && params
                .name
                .as_deref()
                .is_none_or(|name| name.trim().is_empty())
        {
            bail!("A rename needs a name.");
        }
        let answer = self
            .web
            .guest_action(
                &bearer,
                &show_id,
                &params.guest_id,
                &GuestActionBody {
                    action: params.action,
                    name: params.name.clone(),
                },
            )
            .await
            .map_err(anyhow::Error::new)?;
        let stage_changed = {
            let mut runtime = lock(&self.slot);
            let Some(talk) = runtime.talk.as_mut() else {
                bail!("The room is closed.");
            };
            if let Some(invite) = answer.invite {
                talk.invite = Some(invite);
            }
            let mut stage_changed = false;
            match params.action {
                GuestAction::Remove | GuestAction::Ban => {
                    talk.guests
                        .retain(|guest| guest.guest_id != params.guest_id);
                    stage_changed = talk.stage.take_off(&params.guest_id);
                }
                GuestAction::Mute | GuestAction::Unmute => {
                    if let Some(guest) = talk
                        .guests
                        .iter_mut()
                        .find(|guest| guest.guest_id == params.guest_id)
                    {
                        guest.muted = params.action == GuestAction::Mute;
                    }
                }
                GuestAction::Rename => {
                    if let (Some(guest), Some(name)) = (
                        talk.guests
                            .iter_mut()
                            .find(|guest| guest.guest_id == params.guest_id),
                        params.name.as_ref(),
                    ) {
                        guest.name = name.trim().to_string();
                    }
                }
                // The runner's next state drops the leg; nothing to keep here.
                GuestAction::StopChannel => {}
                GuestAction::AllowScreenShare | GuestAction::DisallowScreenShare => {
                    if let Some(guest) = talk
                        .guests
                        .iter_mut()
                        .find(|guest| guest.guest_id == params.guest_id)
                    {
                        guest.screen_share_allowed = params.action == GuestAction::AllowScreenShare;
                    }
                }
            }
            stage_changed
        };
        if stage_changed {
            // The runner must stop composing a removed guest at once.
            let stage = lock(&self.slot)
                .talk
                .as_ref()
                .map(|talk| talk.stage.clone())
                .unwrap_or_default();
            match within_room_budget(deadline, self.send_stage(&stage))
                .await
                .unwrap_or_else(Err)
            {
                Ok(()) => {
                    if let Some(talk) = lock(&self.slot).talk.as_mut() {
                        talk.stage_sent = true;
                    }
                }
                Err(problem) => {
                    tracing::warn!("The stage after a remove did not reach the runner: {problem}");
                }
            }
        }
        self.hooks.emit_from(&self.slot);
        Ok(lock(&self.slot).status())
    }

    /// `cloud.stage.set`: the whole stage in one frame; the runner diffs.
    pub async fn set_stage(&self, stage: CloudStage) -> Result<CloudStatus> {
        stage.validate()?;
        self.open_room_show_id()?;
        // Plan 251: a node show's runner draws one screen and would drop the
        // second without a word. Refused here, never silently narrowed.
        if !stage.screens.is_empty() && self.show_control_kind() != Some(ControlKind::Web) {
            bail!("{TWO_SCREENS_UNAVAILABLE_MESSAGE}");
        }
        self.send_stage(&stage).await.map_err(|problem| {
            anyhow::anyhow!("Videorc Cloud did not take the stage: {problem}")
        })?;
        if let Some(talk) = lock(&self.slot).talk.as_mut() {
            talk.stage = stage;
            talk.stage_sent = true;
            talk.departed_stage_owed = false;
        }
        self.hooks.emit_from(&self.slot);
        Ok(lock(&self.slot).status())
    }

    async fn send_stage(&self, stage: &CloudStage) -> std::result::Result<(), String> {
        let tx = self.control_tx()?;
        let id = new_intent_id();
        tx.intent(stage.frame(&id), id, ACK_TIMEOUT)
            .await
            .map(|_| ())
    }

    /// Record in a talk show (D10): the cloud recording.
    pub async fn recording_start(&self) -> Result<CloudStatus> {
        self.simple_intent(
            "recording.start",
            "Videorc Cloud did not start the recording",
        )
        .await
    }

    /// `recording.stop` for the show `show_id` names, when the caller saw
    /// one (the menu bar item's queued click, plan 265): the room's show is
    /// another one now, so nothing is sent and the answer is the status as
    /// it stands (the caller reads that its show is gone).
    ///
    /// The show is read and its control taken under one lock, so the stop
    /// goes out on the control of the show it was checked against, never a
    /// show a resume installed in between. A named show with no room open
    /// (it ended first) is gone too: the status, not an error.
    ///
    /// `run` names the recording itself ([`CloudRecordingStatus::run`]): a
    /// later one of the same show is left alone too. It is read from the
    /// runner's last state, so one that began since is not told apart.
    pub async fn recording_stop_of(
        &self,
        show_id: Option<&str>,
        run: Option<CloudRecordingRun>,
    ) -> Result<CloudStatus> {
        let tx = {
            let runtime = lock(&self.slot);
            let current = if runtime.talk_show_open() {
                runtime.show.as_ref().map(|show| show.record.id.clone())
            } else {
                None
            };
            match current {
                None if show_id.is_some() => return Ok(runtime.status()),
                None => bail!("The room is closed."),
                Some(current) if !stop_reaches_show(&current, show_id) => {
                    return Ok(runtime.status());
                }
                Some(_) => {
                    let status = runtime.status();
                    if !stop_reaches_recording(status.recording.as_ref(), run) {
                        return Ok(status);
                    }
                }
            }
            runtime
                .control_tx
                .clone()
                .ok_or_else(|| anyhow::anyhow!("Videorc Cloud is not connected right now"))?
        };
        self.intent_through(
            tx,
            "recording.stop",
            "Videorc Cloud did not stop the recording",
        )
        .await
    }

    /// `return.set`: the Program monitor's feed on or off.
    pub async fn set_return(&self, enabled: bool) -> Result<CloudStatus> {
        // Plan 234 (wire section 6.4): a show on web control has no return
        // picture. Nothing goes on the wire, and the RPC answers
        // `cloud-return-failed` with this line.
        if self.show_control_kind() == Some(ControlKind::Web) {
            bail!("{}", crate::cloud_control_web::RETURN_UNAVAILABLE_MESSAGE);
        }
        self.open_room_show_id()?;
        let tx = self.control_tx().map_err(anyhow::Error::msg)?;
        let id = new_intent_id();
        let frame = json!({ "t": "intent", "id": id, "kind": "return.set", "enabled": enabled });
        tx.intent(frame, id, ACK_TIMEOUT).await.map_err(|problem| {
            anyhow::anyhow!("Videorc Cloud did not set the return: {problem}")
        })?;
        Ok(lock(&self.slot).status())
    }

    /// Go Live in a talk show (C-G6): the prepared destinations go to the
    /// runner over the socket this desktop already holds; no local leg.
    pub async fn talk_go_live(
        &self,
        bearer: Option<String>,
        destinations: Vec<HandoverDestination>,
        platforms: Vec<String>,
    ) -> Result<CloudStatus> {
        if lock(&self.slot).live_elsewhere() {
            return Err(crate::cloud_show::cloud_refusal(
                "cloud-show-live-elsewhere",
            ));
        }
        let deadline = self.room_rpc_deadline();
        let bearer = bearer_or_bail(bearer)?;
        let show_id = self.open_room_show_id()?;
        if destinations.is_empty() {
            bail!("Videorc Cloud needs at least one destination to hand over.");
        }
        let tx = self.control_tx().map_err(anyhow::Error::msg)?;
        let id = new_intent_id();
        let frame = {
            let mut runtime = lock(&self.slot);
            if let Some(show) = runtime
                .show
                .as_mut()
                .filter(|show| show.record.id == show_id)
            {
                show.destinations = destinations.clone();
            }
            let frame = crate::cloud_show::destinations_set_frame(&id, &destinations, true);
            if matches!(tx, ControlHandle::Web(_)) {
                runtime.destinations_generation.stamp(frame)
            } else {
                frame
            }
        };
        tx.intent(frame, id, ACK_TIMEOUT).await.map_err(|problem| {
            anyhow::anyhow!("Videorc Cloud did not take the destinations: {problem}")
        })?;
        {
            let mut runtime = lock(&self.slot);
            if let Some(show) = runtime
                .show
                .as_mut()
                .filter(|show| show.record.id == show_id)
            {
                show.handed_over = true;
            }
            if let Some(talk) = runtime.talk.as_mut() {
                talk.live = true;
                talk.live_since = Some(crate::cloud_show::now_rfc3339());
                talk.message = None;
            }
        }
        self.hooks.emit_from(&self.slot);
        let _ = within_room_budget(deadline, self.set_room_platforms(&bearer, platforms)).await;
        Ok(lock(&self.slot).status())
    }

    /// End livestream in a talk show (D17, the wire notes on `legs.end`):
    /// every platform leg ends cleanly, the room, the people, the stage and a
    /// running cloud recording stay, and the runner's next state lists no
    /// legs. A later Go Live hands fresh destinations over. A refusal or a
    /// silent runner is reported with its reason; nothing else changes.
    ///
    /// `show_id` holds it to that show, when the caller names one (plan 265),
    /// as [`Self::recording_stop_of`] does: the
    /// show is read and its control and destinations are taken under one
    /// lock, so another show's livestream never ends, and a named show that
    /// is gone answers the status with nothing sent. The answer settles only
    /// the show it was sent for.
    pub async fn legs_end_of(&self, show_id: Option<&str>) -> Result<LegsEnd> {
        let (ended, tx, held) = {
            let runtime = lock(&self.slot);
            let ended = match runtime.held_talk_show_id() {
                Some(current) if stop_reaches_show(&current, show_id) => current,
                None if show_id.is_none() => bail!("The room is closed."),
                _ => {
                    return Ok(LegsEnd {
                        status: runtime.status(),
                        ended: None,
                    });
                }
            };
            // Stop recovery before sending End, even if its answer is lost.
            // The retained destination list still travels on a retry;
            // legs.end does not use the generation admission gate.
            // Re-enabling recovery on failure could restart a stream whose
            // stop actually succeeded.
            runtime.destinations_generation.stop();
            let tx = runtime
                .control_tx
                .clone()
                .ok_or_else(|| anyhow::anyhow!("Videorc Cloud is not connected right now"))?;
            // Plan 234 (wire section 2.3): the web keeps no address, so on
            // web control the intent carries the list this computer holds,
            // which is cleared below only after the answer. The socket's
            // frame has no payload, as the runner expects.
            let held = match &tx {
                ControlHandle::Web(_) => runtime.show.as_ref().map(|show| {
                    crate::cloud_control_web::legs_end_destinations(&show.destinations)
                }),
                ControlHandle::Node(_) => None,
            };
            (ended, tx, held)
        };
        let id = new_intent_id();
        let mut frame = json!({ "t": "intent", "id": id, "kind": "legs.end" });
        if let Some(held) = held {
            frame["destinations"] = held;
        }
        let answer = tx.intent(frame, id, ACK_TIMEOUT).await;
        let failure = match &answer {
            Ok(Some(answer))
                if answer.get("ending").and_then(serde_json::Value::as_bool) == Some(true) =>
            {
                bail!(
                    "Videorc Cloud is still stopping the show. Wait for it to finish before completing the broadcast."
                );
            }
            Ok(_) => None,
            Err(problem) => Some(legs_end_failure(problem)),
        };
        {
            let mut runtime = lock(&self.slot);
            // Another show can hold the room by the time the answer lands:
            // its destinations and its "on air" are its own.
            if runtime.held_talk_show_id().as_deref() == Some(ended.as_str()) {
                if failure.is_none()
                    && let Some(show) = runtime.show.as_mut()
                {
                    show.destinations.clear();
                    show.handed_over = false;
                }
                if let Some(talk) = runtime.talk.as_mut() {
                    talk.message = failure.clone();
                    if failure.is_none() {
                        talk.live = false;
                        talk.live_since = None;
                    }
                }
            }
        }
        self.hooks.emit_from(&self.slot);
        if let Some(failure) = failure {
            bail!("{failure}");
        }
        Ok(LegsEnd {
            status: lock(&self.slot).status(),
            ended: Some(ended),
        })
    }

    /// `overlay.set` (D9): a PNG into a slot, per orientation, with a TTL.
    pub async fn set_overlay(
        &self,
        slot: CloudOverlaySlot,
        orientation: CloudOverlayOrientation,
        png_base64: &str,
        rect: CloudOverlayRect,
        ttl_seconds: Option<u64>,
    ) -> std::result::Result<(), String> {
        if !rect.is_valid() {
            return Err("the overlay rect is not inside the canvas".to_string());
        }
        if self.show_control_kind() == Some(ControlKind::Web) {
            return self
                .hand_overlay_to_the_room(slot, orientation, png_base64, rect, ttl_seconds)
                .await;
        }
        let tx = self.control_tx()?;
        let id = new_intent_id();
        let mut frame = json!({
            "t": "intent",
            "id": id,
            "kind": "overlay.set",
            "slot": slot.as_str(),
            "orientation": orientation.as_str(),
            "pngBase64": png_base64,
            "rect": { "x": rect.x, "y": rect.y, "w": rect.w, "h": rect.h },
        });
        if let Some(ttl) = ttl_seconds {
            frame["ttlSeconds"] = json!(ttl);
        }
        tx.intent(frame, id, ACK_TIMEOUT).await.map(|_| ())
    }

    pub async fn clear_overlay(
        &self,
        slot: CloudOverlaySlot,
        orientation: CloudOverlayOrientation,
    ) -> std::result::Result<(), String> {
        if self.show_control_kind() == Some(ControlKind::Web) {
            return self.clear_overlay_in_the_room(slot, orientation);
        }
        let tx = self.control_tx()?;
        let id = new_intent_id();
        let frame = json!({
            "t": "intent",
            "id": id,
            "kind": "overlay.clear",
            "slot": slot.as_str(),
            "orientation": orientation.as_str(),
        });
        tx.intent(frame, id, ACK_TIMEOUT).await.map(|_| ())
    }

    /// The renderer's own room connection, for the status (and the watchdog).
    pub fn report_client(&self, params: RoomClientReportParams) -> CloudStatus {
        let connected = params.state == CloudRoomClientState::Connected;
        let taken_over = {
            let mut runtime = lock(&self.slot);
            // host/go is before the new host joins. Only the renderer's
            // confirmed duplicate-host report may release our own seat.
            let taken_over = (params.state == CloudRoomClientState::Disconnected
                && params.detail.as_deref() == Some(TAKEN_OVER_DETAIL)
                && runtime.talk.is_some()
                && runtime
                    .runner
                    .as_ref()
                    .and_then(|r| r.on_air.as_ref())
                    .is_some_and(|air| {
                        !air.waiting
                            && air
                                .device_id
                                .as_deref()
                                .is_some_and(|id| id != runtime.device.id)
                    }))
            .then(|| runtime.show.as_ref().map(|show| show.record.id.clone()))
            .flatten();
            if taken_over.is_some() {
                runtime.stopped_by = Some(crate::cloud_show::CloudStoppedBy::TakenOver);
                runtime.destinations_generation.stop();
                runtime.failed = None;
            }
            if let Some(talk) = runtime.talk.as_mut() {
                talk.client = params.state;
                if !connected {
                    talk.avatar_applied = None;
                }
                talk.message = params.detail.filter(|detail| {
                    !detail.trim().is_empty() && !detail.contains("DUPLICATE_IDENTITY")
                });
            }
            taken_over
        };
        self.hooks.emit_from(&self.slot);
        if let Some(show_id) = taken_over {
            let context = self.clone();
            tokio::spawn(async move {
                let _ = context
                    .stop_for_continuation(&show_id, crate::cloud_show::CloudStoppedBy::TakenOver)
                    .await;
            });
        }
        // Plan 234 (6.3): a renderer whose room connection just came up
        // sent nothing while it was away; what is up goes again.
        if connected {
            self.resend_untimed_overlays();
        }
        lock(&self.slot).status()
    }

    /// Plan 234 (wire section 6.3): the overlay to the host's renderer,
    /// which sends it to the room. Returns once the hand-off is made: the
    /// page gives no answer, so there is none to wait for.
    async fn hand_overlay_to_the_room(
        &self,
        slot: CloudOverlaySlot,
        orientation: CloudOverlayOrientation,
        png_base64: &str,
        rect: CloudOverlayRect,
        ttl_seconds: Option<u64>,
    ) -> std::result::Result<(), String> {
        use base64::Engine as _;
        let png = base64::engine::general_purpose::STANDARD
            .decode(png_base64)
            .map_err(|_| "the overlay image is not base64".to_string())?;
        let (bytes, mime_type) = if png.len() <= OVERLAY_MAX_BYTES {
            (png, "image/png")
        } else {
            tokio::task::spawn_blocking(move || fit_overlay_image(png, OVERLAY_MAX_BYTES))
                .await
                .map_err(|_| "the overlay image task stopped".to_string())?
                .map_err(|error| format!("{error:#}"))?
        };
        let event = {
            let mut runtime = lock(&self.slot);
            let show_id = runtime.show.as_ref().map(|show| show.record.id.clone());
            let (Some(show_id), Some(talk)) = (show_id, runtime.talk.as_mut()) else {
                return Err("The room is closed.".to_string());
            };
            let stored = StoredOverlay {
                image_id: uuid::Uuid::new_v4().to_string(),
                slot,
                orientation,
                rect,
                // The page takes a whole number of 1 or more.
                ttl_seconds: ttl_seconds.map(|seconds| seconds.max(1)),
                mime_type,
                bytes: axum::body::Bytes::from(bytes),
            };
            talk.overlays
                .retain(|overlay| !(overlay.slot == slot && overlay.orientation == orientation));
            let event = stored.set_event(&show_id);
            talk.overlays.push(stored);
            event
        };
        (self.hooks.overlay)(event);
        Ok(())
    }

    fn clear_overlay_in_the_room(
        &self,
        slot: CloudOverlaySlot,
        orientation: CloudOverlayOrientation,
    ) -> std::result::Result<(), String> {
        let event = {
            let mut runtime = lock(&self.slot);
            let show_id = runtime.show.as_ref().map(|show| show.record.id.clone());
            let (Some(show_id), Some(talk)) = (show_id, runtime.talk.as_mut()) else {
                return Err("The room is closed.".to_string());
            };
            talk.overlays
                .retain(|overlay| !(overlay.slot == slot && overlay.orientation == orientation));
            CloudRoomOverlayEvent::Clear {
                show_id,
                slot,
                orientation,
            }
        };
        (self.hooks.overlay)(event);
        Ok(())
    }

    /// The untimed overlays that are up (a takeover), handed to the
    /// renderer again: for a program page that joined after they were sent
    /// (`room.pageJoins` grew), and for a renderer that just reconnected. A
    /// card with a `ttl` is not sent again; empty managed slots are cleared.
    pub(crate) fn resend_untimed_overlays(&self) {
        let events: Vec<CloudRoomOverlayEvent> = {
            let runtime = lock(&self.slot);
            let (Some(show), Some(talk)) = (runtime.show.as_ref(), runtime.talk.as_ref()) else {
                return;
            };
            if show.control.transport_kind() != ControlKind::Web {
                return;
            }
            let mut events = Vec::new();
            for orientation in [CloudOverlayOrientation::H, CloudOverlayOrientation::V] {
                for slot in [
                    CloudOverlaySlot::Card,
                    CloudOverlaySlot::Takeover,
                    CloudOverlaySlot::Hold,
                ] {
                    match talk
                        .overlays
                        .iter()
                        .find(|overlay| overlay.slot == slot && overlay.orientation == orientation)
                    {
                        Some(overlay) if overlay.ttl_seconds.is_none() => {
                            events.push(overlay.set_event(&show.record.id))
                        }
                        Some(_) => {} // Never restart a timed card's lifetime.
                        None => events.push(CloudRoomOverlayEvent::Clear {
                            show_id: show.record.id.clone(),
                            slot,
                            orientation,
                        }),
                    }
                }
            }
            events
        };
        for event in events {
            (self.hooks.overlay)(event);
        }
    }

    /// Resume after a relaunch (C-G8): the web still lists the talk show, the
    /// launch check held it (`hold_current_show`), and the host clicks
    /// Resume. The room's settings and invite come from `GET …/room`; the
    /// renderer joins with a fresh token through `cloud.room.token.refresh`;
    /// no `destinations.set` goes out (plan 184 C5b). The runner's
    /// `stageSet: false` after a crash is answered by `resend_stage`.
    ///
    /// Review M1: a launch check that could not reach the node leaves the
    /// show held with no control socket, so the resume connects one itself
    /// (`connect_talk_control`); a failure gives the camera back and leaves
    /// the show resumable, or forgets it when the node or the web says it
    /// is over.
    pub async fn resume_room(&self, bearer: Option<String>) -> Result<CloudStatus> {
        let _opening = lock(&self.slot)
            .room_open_gate
            .clone()
            .try_lock_owned()
            .map_err(|_| {
                RoomOpenRefusal::CameraBusy(
                    "A room is already opening. Try again when it finishes.".into(),
                )
            })?;
        let deadline = self.room_rpc_deadline();
        let bearer = bearer_or_bail(bearer)?;
        let (show_id, held_room, uncontrolled) = {
            let runtime = lock(&self.slot);
            if runtime.room_camera_returning {
                return Err(RoomOpenRefusal::CameraBusy(
                    "The camera is still returning from the previous room. Try again.".to_string(),
                )
                .into());
            }
            if runtime.failed_room_open_end.is_some() {
                bail!("The previous room is still closing. Try again.");
            }
            let Some(show) = runtime.show.as_ref() else {
                bail!("There's no Videorc Cloud show to resume.");
            };
            if show.record.kind != "talk" {
                bail!("The show on Videorc Cloud is not a talk show.");
            }
            (
                show.record.id.clone(),
                runtime.talk.is_some(),
                runtime.control_tx.is_none(),
            )
        };
        if held_room {
            if uncontrolled {
                within_room_budget(deadline, self.connect_talk_control(&bearer, &show_id))
                    .await
                    .map_err(anyhow::Error::msg)??;
            }
            if lock(&self.slot).air_names_another_device() {
                self.claim_talk_host(&bearer, &show_id, deadline).await?;
            }
            return Ok(lock(&self.slot).status());
        }
        if let Err(message) = (self.hooks.camera)(CameraHandover::Lend).await {
            return Err(RoomOpenRefusal::CameraBusy(message).into());
        }
        let settings = match self.web.get_room(&bearer, &show_id).await {
            Ok(settings) => settings,
            Err(error) => {
                let _ = (self.hooks.camera)(CameraHandover::Return).await;
                return Err(anyhow::Error::new(error));
            }
        };
        let unconnected = lock(&self.slot).control_tx.is_none();
        if unconnected
            && let Err(error) =
                within_room_budget(deadline, self.connect_talk_control(&bearer, &show_id))
                    .await
                    .map_err(anyhow::Error::msg)
                    .and_then(|answer| answer)
        {
            let _ = (self.hooks.camera)(CameraHandover::Return).await;
            return Err(error);
        }
        // Claim only when all local prerequisites succeeded: a phone may
        // leave as soon as host/go names this computer.
        if let Err(error) = self.claim_talk_host(&bearer, &show_id, deadline).await {
            let _ = (self.hooks.camera)(CameraHandover::Return).await;
            return Err(error);
        }
        let generation = 'open: {
            let mut runtime = lock(&self.slot);
            if runtime
                .show
                .as_ref()
                .is_none_or(|show| show.record.id != show_id)
            {
                // The show ended while the resume asked the web (the control
                // loop forgot it); nothing is left to resume.
                break 'open None;
            }
            let mut talk = TalkShowState::new(settings.room, settings.invite, &show_id);
            // The runner keeps the legs it holds (C5b): the show is on air
            // while it lists them; its clock is the only one left.
            talk.live = runtime
                .runner
                .as_ref()
                .is_some_and(|runner| !runner.legs.is_empty());
            talk.poll_generation = runtime.generation + 1;
            let generation = talk.poll_generation;
            runtime.talk = Some(talk);
            runtime.stopped_by = None;
            // The stage the program has (H2): the host and whoever the
            // runner still flags on stage, never the host alone over guests.
            runtime.talk_layout_from_runner();
            runtime.failed = None;
            if let Some(show) = runtime.show.as_mut() {
                show.resuming = false;
            }
            Some(generation)
        };
        let Some(generation) = generation else {
            let _ = (self.hooks.camera)(CameraHandover::Return).await;
            bail!("The show already ended on Videorc Cloud. Open the room to start a new one.");
        };
        self.spawn_guests_poll(bearer, show_id, generation);
        self.hooks.emit_from(&self.slot);
        Ok(lock(&self.slot).status())
    }

    pub(crate) async fn claim_talk_host(
        &self,
        bearer: &str,
        show_id: &str,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<()> {
        let (managed, generation) = {
            let runtime = lock(&self.slot);
            let show = runtime
                .show
                .as_ref()
                .filter(|show| show.record.id == show_id)
                .ok_or_else(|| crate::cloud_show::cloud_refusal("cloud-nothing-to-resume"))?;
            (
                show.control.transport_kind() == ControlKind::Web,
                runtime.generation,
            )
        };
        if !managed {
            return Ok(());
        }
        let device = self.device().await;
        let answer = within_room_budget(
            deadline,
            self.web.on_air(bearer, show_id, &device, "host", "go"),
        )
        .await
        .map_err(anyhow::Error::msg)?
        .map_err(anyhow::Error::new)?;
        let mut runtime = lock(&self.slot);
        if runtime.generation != generation
            || runtime
                .show
                .as_ref()
                .is_none_or(|show| show.record.id != show_id)
        {
            return Err(crate::cloud_show::cloud_refusal("cloud-nothing-to-resume"));
        }
        if let Some(ControlHandle::Web(tx)) = runtime.control_tx.as_ref() {
            tx.observe_revision(answer.rev);
        }
        if let Some(state) = runtime.runner.as_mut() {
            state.on_air = answer.on_air;
        }
        Ok(())
    }

    /// Review M1: the resume's own control socket, the way the solo resume
    /// connects (`resume_into_session`): a fresh show token from `GET
    /// current`, hello, and the control loop installed. A show the web or
    /// the node no longer has is forgotten; an unreachable node goes to the
    /// lost route first, which may end the show; otherwise the resume fails
    /// and the show stays resumable.
    async fn connect_talk_control(&self, bearer: &str, show_id: &str) -> Result<()> {
        let current = self.web.current_show(bearer).await;
        let control = {
            let mut runtime = lock(&self.slot);
            let Some(show) = runtime
                .show
                .as_mut()
                .filter(|show| show.record.id == show_id)
            else {
                bail!("There's no Videorc Cloud show to resume.");
            };
            if let Ok(current) = &current {
                match &current.show {
                    Some(fresh) if fresh.id == show_id && !fresh.is_ended() => {
                        show.record = fresh.clone();
                        if let Some(control) = &current.control {
                            show.control = control.clone();
                        }
                    }
                    _ => {
                        runtime.clear_show(Some("show-gone".to_string()));
                        drop(runtime);
                        self.hooks.emit_from(&self.slot);
                        bail!(
                            "The show already ended on Videorc Cloud. Open the room to start a new one."
                        );
                    }
                }
            }
            show.control.clone()
        };
        let (transport, welcome) = match self.open_control(bearer, show_id, &control).await {
            Ok(connected) => connected,
            Err(HelloFailure::NoSuchShow) => {
                lock(&self.slot).clear_show(Some("show-gone".to_string()));
                self.hooks.emit_from(&self.slot);
                bail!("The show already ended on Videorc Cloud. Open the room to start a new one.");
            }
            Err(HelloFailure::BadToken) => {
                bail!("Videorc Cloud refused the show token; try again.")
            }
            Err(HelloFailure::Transport(message)) => {
                if let Some(end_reason) = self.report_lost_on_resume(bearer, show_id).await {
                    lock(&self.slot).clear_show(Some(end_reason));
                    self.hooks.emit_from(&self.slot);
                    bail!(
                        "The show already ended on Videorc Cloud. Open the room to start a new one."
                    );
                }
                bail!("Videorc Cloud could not be reached to resume the room: {message}")
            }
        };
        install_control_loop(
            self,
            bearer.to_string(),
            control,
            show_id.to_string(),
            transport,
            welcome,
        );
        Ok(())
    }

    async fn simple_intent(&self, kind: &str, failure: &str) -> Result<CloudStatus> {
        self.open_room_show_id()?;
        let tx = self.control_tx().map_err(anyhow::Error::msg)?;
        self.intent_through(tx, kind, failure).await
    }

    /// Sends one intent on `tx` and answers the status once it is acked.
    async fn intent_through(
        &self,
        tx: ControlHandle,
        kind: &str,
        failure: &str,
    ) -> Result<CloudStatus> {
        let id = new_intent_id();
        let frame = json!({ "t": "intent", "id": id, "kind": kind });
        tx.intent(frame, id, ACK_TIMEOUT)
            .await
            .map_err(|problem| anyhow::anyhow!("{failure}: {problem}"))?;
        Ok(lock(&self.slot).status())
    }

    /// The control transport of the show this desktop holds, if any.
    fn show_control_kind(&self) -> Option<ControlKind> {
        lock(&self.slot)
            .show
            .as_ref()
            .map(|show| show.control.transport_kind())
    }

    fn control_tx(&self) -> std::result::Result<ControlHandle, String> {
        lock(&self.slot)
            .control_tx
            .clone()
            .ok_or_else(|| "Videorc Cloud is not connected right now".to_string())
    }

    fn open_room_show_id(&self) -> Result<String> {
        let runtime = lock(&self.slot);
        if !runtime.talk_show_open() {
            bail!("The room is closed.");
        }
        runtime
            .show
            .as_ref()
            .map(|show| show.record.id.clone())
            .ok_or_else(|| anyhow::anyhow!("The room is closed."))
    }

    /// Applies one guests answer to the room of `generation`: the lists, a
    /// request event for each new request, and, when a guest who left was
    /// on the stage, the stage without them, sent once the way a Remove
    /// sends it (plan 254 D1). A stage Videorc Cloud did not take is owed,
    /// and goes again with the next answer. False when the room is no
    /// longer this generation's.
    pub(crate) async fn take_guests_answer(&self, generation: u64, answer: GuestsAnswer) -> bool {
        let (new_requests, stage) = {
            let mut runtime = lock(&self.slot);
            let Some(talk) = runtime
                .talk
                .as_mut()
                .filter(|talk| talk.poll_generation == generation)
            else {
                return false;
            };
            let cursor = (!answer.cursor.is_empty()).then(|| answer.cursor.clone());
            let (new_requests, stage_changed) = talk.take_guests_answer(answer);
            talk.poll_cursor = cursor;
            talk.departed_stage_owed |= stage_changed;
            (
                new_requests,
                talk.departed_stage_owed.then(|| talk.stage.clone()),
            )
        };
        for request in new_requests {
            (self.hooks.request)(request);
        }
        // The Studio drops the guest's tile now; the program follows the send.
        self.hooks.emit_from(&self.slot);
        let Some(stage) = stage else {
            return true;
        };
        match self.send_stage(&stage).await {
            Ok(()) => {
                if let Some(talk) = lock(&self.slot)
                    .talk
                    .as_mut()
                    .filter(|talk| talk.poll_generation == generation)
                {
                    talk.stage_sent = true;
                    if talk.stage == stage {
                        talk.departed_stage_owed = false;
                    }
                }
                self.hooks.emit_from(&self.slot);
            }
            Err(problem) => {
                tracing::warn!(
                    "The stage after a guest left did not reach Videorc Cloud: {problem}"
                );
            }
        }
        true
    }

    /// The guests long-poll (W-G2's `GET …/guests?since=`): requests, guests
    /// and the hidden count, while the room is this generation's.
    fn spawn_guests_poll(&self, bearer: String, show_id: String, generation: u64) {
        let context = self.clone();
        tokio::spawn(async move {
            let mut since: Option<String> = None;
            loop {
                let current = {
                    let runtime = lock(&context.slot);
                    runtime
                        .talk
                        .as_ref()
                        .is_some_and(|talk| talk.poll_generation == generation)
                };
                if !current {
                    return;
                }
                match context
                    .web
                    .list_guests(&bearer, &show_id, since.as_deref())
                    .await
                {
                    Ok(answer) => {
                        since = (!answer.cursor.is_empty()).then(|| answer.cursor.clone());
                        if !context.take_guests_answer(generation, answer).await {
                            return;
                        }
                        tokio::time::sleep(GUESTS_POLL_REST).await;
                    }
                    Err(error) => {
                        match error {
                            // The show is over on the web: the control loop
                            // or Close the room settles the rest.
                            CloudApiError::Unauthorized => {
                                tracing::info!("The guests poll stopped: signed out.");
                                return;
                            }
                            other => {
                                tracing::debug!("The guests poll failed: {other}");
                            }
                        }
                        tokio::time::sleep(GUESTS_POLL_BACKOFF).await;
                    }
                }
            }
        });
    }
}

fn bearer_or_bail(bearer: Option<String>) -> Result<String> {
    bearer.ok_or_else(|| anyhow::anyhow!("Sign in to Videorc to use the room."))
}

/// A talk show's end on the web, as a Go Live fallback reason sees it: the
/// two reasons plan 224 adds to the closed list.
pub fn talk_show_create_refusal(error: &CloudApiError) -> Option<&'static str> {
    match error {
        CloudApiError::GuestHoursUsedUp { .. } => Some("cloud-guest-hours-used-up"),
        CloudApiError::RoomsUnavailable => Some("cloud-rooms-unavailable"),
        _ => None,
    }
}

/// Test support for the RPC forks (C-G6, C-G7): a talk show open on
/// `show_id`, on air when `live`, with the control socket replaced by a
/// channel the test reads and acks (`ControlRequest::answer_for_tests`).
#[cfg(test)]
pub(crate) fn open_talk_show_for_tests(
    slot: &crate::cloud_show::CloudShowSlot,
    show_id: &str,
    live: bool,
) -> tokio::sync::mpsc::UnboundedReceiver<crate::cloud_show::ControlRequest> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut runtime = lock(slot);
    runtime.show = Some(ActiveShow {
        record: serde_json::from_value(json!({ "id": show_id, "kind": "talk", "status": "live" }))
            .expect("a show record"),
        control: serde_json::from_value(
            json!({ "url": "wss://node.test/control", "token": "vcs1.test" }),
        )
        .expect("a show control"),
        ingest: None,
        session_id: None,
        destinations: Vec::new(),
        handed_over: false,
        hold_image_png_base64: None,
        resuming: false,
    });
    let mut talk = TalkShowState::new(
        RoomSettingsRecord {
            title: String::new(),
            platforms: Vec::new(),
            open_door: false,
            limits: TalkLimits::default(),
            ..RoomSettingsRecord::default()
        },
        None,
        show_id,
    );
    talk.live = live;
    runtime.talk = Some(talk);
    runtime.control_tx = Some(ControlHandle::Node(tx));
    rx
}

fn avatar_observation_visible(
    age: std::time::Duration,
    enabled: (bool, bool),
    applied: (bool, bool),
    running: (bool, bool),
) -> bool {
    age < std::time::Duration::from_secs(15)
        && ((enabled.0 && applied.0 && running.0) || (enabled.1 && applied.1 && running.1))
}

/// Whether a stop (the recording's, or the livestream's) the caller meant for
/// `expected` (none named: whatever show is open) reaches the open show
/// `current`. Pure.
fn stop_reaches_show(current: &str, expected: Option<&str>) -> bool {
    expected.is_none_or(|expected| expected == current)
}

/// Whether a recording stop meant for the run `expected` (none named:
/// whichever runs) reaches the recording `current` names. One that isn't
/// known to be another is taken as meant. Pure.
fn stop_reaches_recording(
    current: Option<&CloudRecordingStatus>,
    expected: Option<CloudRecordingRun>,
) -> bool {
    let runs = current.and_then(|recording| recording.run);
    !expected
        .zip(runs)
        .is_some_and(|(meant, runs)| runs.is_another_than(meant))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plan 267 G1: guests' channels travel in the room block, never in the
    /// runner's `legs`, so on air and every host leg row ignore them; the
    /// room's status carries them, with no address or key.
    #[test]
    fn guest_legs_reach_the_room_status_and_never_the_host_s_legs() {
        let state: crate::cloud_show::RunnerState = serde_json::from_value(json!({
            "phase": "live",
            "legs": [],
            "room": {
                "connected": true,
                "guestLegs": [
                    { "guestId": "g_bo", "platform": "twitch", "state": "live" },
                    { "guestId": "g_cy", "platform": "kick", "state": "failed",
                      "error": "Kick refused the stream key." }
                ]
            }
        }))
        .unwrap();
        assert!(
            state.legs.is_empty(),
            "a guest's channel is never a host leg"
        );
        let room = state.room.as_ref().unwrap();
        assert_eq!(room.guest_legs.len(), 2);
        let talk = TalkShowState::new(
            RoomSettingsRecord {
                guest_channels: true,
                features: RoomFeatures {
                    guest_channels: true,
                },
                ..RoomSettingsRecord::default()
            },
            None,
            "sh_1",
        );
        let status = talk.status(Some(room));
        assert!(status.guest_channels && status.guest_channels_available);
        assert_eq!(status.guest_legs[0].platform, "twitch");
        assert_eq!(
            status.guest_legs[1].error.as_deref(),
            Some("Kick refused the stream key.")
        );
        let wire = serde_json::to_value(&status).unwrap();
        assert_eq!(wire["guestLegs"][0]["guestId"], json!("g_bo"));
        assert!(!wire.to_string().contains("rtmp"));
    }

    /// Plan 267 G2: an older web's room record parses with nothing offered,
    /// and a patch that only sets the switch names only it.
    #[test]
    fn guest_channels_are_off_and_unoffered_from_an_older_web() {
        let old: RoomSettingsRecord = serde_json::from_value(json!({
            "title": "Tuesday", "platforms": [], "openDoor": true,
            "limits": { "guestsOnStage": 5, "roomSize": 10 }
        }))
        .unwrap();
        assert!(!old.guest_channels && !old.features.guest_channels);
        // Serialized back, an old record keeps its old shape.
        let wire = serde_json::to_value(&old).unwrap();
        assert!(wire.get("guestChannels").is_none() && wire.get("features").is_none());
        let patch = RoomPatch {
            guest_channels: Some(false),
            ..RoomPatch::default()
        };
        assert_eq!(
            serde_json::to_value(&patch).unwrap(),
            json!({ "guestChannels": false })
        );
        assert_eq!(
            serde_json::to_value(GuestAction::StopChannel).unwrap(),
            json!("stop-channel")
        );
    }

    #[test]
    fn a_recording_stop_for_another_show_reaches_nothing() {
        assert!(stop_reaches_show("show-7", None), "unnamed: the open show");
        assert!(stop_reaches_show("show-7", Some("show-7")));
        assert!(!stop_reaches_show("show-7", Some("show-1")));
    }

    #[test]
    fn a_recording_keeps_its_run_until_it_ends() {
        let state = |active: bool, since: &str| RunnerRecordingState {
            active,
            since: Some(since.to_string()),
            ..RunnerRecordingState::default()
        };
        let mut runs = RecordingRuns::default();
        let mut seen = |recording: Option<RunnerRecordingState>| {
            runs.note(recording.as_ref());
            recording
                .map(|recording| CloudRecordingStatus::from_runner(&recording, runs))
                .and_then(|status| status.run)
                .map(|run| run.number)
        };
        assert_eq!(seen(Some(state(false, "t0"))), None);
        assert_eq!(seen(Some(state(true, "t1"))), Some(1));
        // One of its two outputs ended: the oldest left began later.
        assert_eq!(seen(Some(state(true, "t2"))), Some(1));
        // The control attached again, with nothing said yet.
        assert_eq!(seen(None), None);
        assert_eq!(seen(Some(state(true, "t2"))), Some(1));
        assert_eq!(seen(Some(state(false, "t2"))), None);
        assert_eq!(seen(Some(state(true, "t3"))), Some(2));
    }

    #[test]
    fn a_recording_stop_for_an_earlier_recording_reaches_nothing() {
        let run = |backend, number| Some(CloudRecordingRun { backend, number });
        let recording = |run: Option<CloudRecordingRun>| CloudRecordingStatus {
            active: true,
            run,
            ..CloudRecordingStatus::default()
        };
        let runs = recording(run(7, 2));
        assert!(stop_reaches_recording(Some(&runs), None), "unnamed");
        assert!(stop_reaches_recording(Some(&runs), run(7, 2)));
        assert!(!stop_reaches_recording(Some(&runs), run(7, 1)));
        // Not known to be another one: the runner decides.
        assert!(stop_reaches_recording(None, run(7, 1)));
        assert!(stop_reaches_recording(Some(&recording(None)), run(7, 1)));
        // Numbered by the process before this one: it may be the same.
        assert!(stop_reaches_recording(Some(&runs), run(6, 1)));
    }

    fn room_output(
        orientation: crate::streaming::StreamOutputOrientation,
        width: u32,
        height: u32,
        fps: u32,
        video_kbps: u32,
    ) -> crate::cloud_show::CloudTestOutput {
        crate::cloud_show::CloudTestOutput {
            orientation,
            width,
            height,
            fps,
            video_kbps,
        }
    }

    #[test]
    fn room_outputs_refuse_unmeasured_sizes_and_admit_disclosed_ones() {
        use crate::streaming::StreamOutputOrientation::{Horizontal, Vertical};
        // 1080p30 and 720p, 60 fps and 8 Mbps are admitted: the profile
        // discloses the 30 fps picture and the 6 Mbps it really sends.
        assert!(validate_room_outputs(&[room_output(Horizontal, 1920, 1080, 30, 6000)]).is_ok());
        assert!(validate_room_outputs(&[room_output(Horizontal, 1280, 720, 60, 8000)]).is_ok());
        assert!(
            validate_room_outputs(&[
                room_output(Horizontal, 1920, 1080, 30, 6000),
                room_output(Vertical, 1080, 1920, 30, 6000),
            ])
            .is_ok()
        );
        // Above 1080p is refused with its name, never sent as 1080p.
        let four_k = validate_room_outputs(&[room_output(Horizontal, 3840, 2160, 30, 20000)])
            .unwrap_err()
            .to_string();
        assert!(four_k.contains("4K"), "{four_k}");
        let qhd = validate_room_outputs(&[room_output(Horizontal, 2560, 1440, 60, 9000)])
            .unwrap_err()
            .to_string();
        assert!(qhd.contains("1440p"), "{qhd}");
        assert!(validate_room_outputs(&[room_output(Horizontal, 1920, 1080, 120, 6000)]).is_err());
        assert!(validate_room_outputs(&[room_output(Vertical, 1920, 1080, 30, 6000)]).is_err());
        assert!(validate_room_outputs(&[]).is_err());
        assert!(
            validate_room_outputs(&[
                room_output(Horizontal, 1920, 1080, 30, 6000),
                room_output(Horizontal, 1280, 720, 30, 3000),
            ])
            .is_err()
        );
    }

    fn stage(value: serde_json::Value) -> CloudStage {
        serde_json::from_value(value).expect("stage")
    }

    /// Plan 251: `screens` is absent or a pair. A stage without it serializes
    /// exactly as before (no `null`, no empty array), so an older renderer
    /// contract and an older web read what they always read.
    #[test]
    fn a_stage_without_two_screens_keeps_its_old_wire_shape() {
        let wire = serde_json::json!({
            "layout": "screen-people",
            "onStage": ["host:sh_abc", "g_ada"],
            "screen": "g_ada"
        });
        let one = stage(wire.clone());
        assert!(one.screens.is_empty());
        one.validate().expect("valid");
        assert_eq!(serde_json::to_value(&one).expect("json"), wire);
        assert!(one.frame("i1").get("screens").is_none());
        let shown: CloudRoomShown =
            serde_json::from_value(serde_json::json!({ "onStage": ["host:sh_abc"] })).unwrap();
        assert_eq!(
            serde_json::to_value(&shown).unwrap(),
            serde_json::json!({ "onStage": ["host:sh_abc"] })
        );
    }

    #[test]
    fn two_screens_are_a_pair_on_stage_led_by_the_stages_screen() {
        let base = serde_json::json!({
            "layout": "screen-people",
            "onStage": ["host:sh_abc", "g_ada", "g_bo"],
            "screen": "g_ada",
            "screens": ["g_ada", "host:sh_abc"]
        });
        let two = stage(base.clone());
        two.validate().expect("valid");
        let frame = two.frame("i1");
        assert_eq!(frame["screen"], "g_ada");
        assert_eq!(
            frame["screens"],
            serde_json::json!(["g_ada", "host:sh_abc"])
        );
        assert_eq!(serde_json::to_value(&two).expect("json"), base);

        let with = |screen: serde_json::Value, screens: serde_json::Value| {
            let mut value = base.clone();
            value["screen"] = screen;
            value["screens"] = screens;
            stage(value).validate().is_ok()
        };
        // One, three, the same twice, a first that is not `screen`, someone
        // backstage: each is refused before it is sent.
        assert!(!with("g_ada".into(), serde_json::json!(["g_ada"])));
        assert!(!with(
            "g_ada".into(),
            serde_json::json!(["g_ada", "g_bo", "host:sh_abc"])
        ));
        assert!(!with("g_ada".into(), serde_json::json!(["g_ada", "g_ada"])));
        assert!(!with("g_bo".into(), serde_json::json!(["g_ada", "g_bo"])));
        assert!(!with("g_ada".into(), serde_json::json!(["g_ada", "g_cy"])));
    }

    #[test]
    fn a_removed_guests_screen_leaves_the_other_one_up() {
        let mut two = stage(serde_json::json!({
            "layout": "screen-people",
            "onStage": ["host:sh_abc", "g_ada"],
            "screen": "g_ada",
            "screens": ["g_ada", "host:sh_abc"]
        }));
        two.drop_screen("g_ada");
        assert_eq!(two.screen.as_deref(), Some("host:sh_abc"));
        assert!(two.screens.is_empty());
        two.drop_screen("g_bo");
        assert_eq!(two.screen.as_deref(), Some("host:sh_abc"));
        two.drop_screen("host:sh_abc");
        assert_eq!(two.screen, None);
    }

    /// Plan 254 D1: a guest who left comes off the people, the spotlight
    /// and the screens, and what is left is a stage the cloud accepts.
    #[test]
    fn a_guest_taken_off_the_stage_leaves_a_valid_stage() {
        let mut two = stage(json!({
            "layout": "screen-people",
            "onStage": ["host:sh_abc", "g_ada", "g_bo"],
            "spotlight": "g_ada",
            "screen": "g_ada",
            "screens": ["g_ada", "host:sh_abc"]
        }));
        // Someone the stage never named changes nothing.
        assert!(!two.take_off("g_cy"));
        // Bo is on neither screen: the pair stays.
        assert!(two.clone().take_off("g_bo"));
        let mut without_bo = two.clone();
        without_bo.take_off("g_bo");
        assert_eq!(without_bo.screens, vec!["g_ada", "host:sh_abc"]);
        assert_eq!(without_bo.spotlight.as_deref(), Some("g_ada"));
        without_bo.validate().unwrap();
        // Ada had the spotlight and one of the screens: both go, and the
        // host's screen becomes the stage's one screen.
        assert!(two.take_off("g_ada"));
        assert_eq!(two.on_stage, vec!["host:sh_abc", "g_bo"]);
        assert_eq!(two.spotlight, None);
        assert_eq!(two.screen.as_deref(), Some("host:sh_abc"));
        assert!(two.screens.is_empty());
        two.validate().unwrap();
        // One screen, the leaver's: no screen is left.
        let mut one = stage(json!({
            "layout": "screen-people",
            "onStage": ["host:sh_abc", "g_ada"],
            "screen": "g_ada"
        }));
        assert!(one.take_off("g_ada"));
        assert_eq!(one.screen, None);
        one.validate().unwrap();
    }

    #[test]
    fn a_managed_output_profile_passes_through_whole() {
        let wire = serde_json::json!({
            "version": 1,
            "requested": [{ "orientation": "horizontal", "width": 1920, "height": 1080, "fps": 60, "videoKbps": 8000, "audioKbps": 160 }],
            "effective": [{ "orientation": "horizontal", "width": 1920, "height": 1080, "fps": 60, "pictureFps": 30, "videoKbps": 6000, "audioKbps": 160, "differences": ["fps", "bitrate"] }],
            "qualification": "phase0-1080p30-picture",
            "higherProfilesQualified": false,
            "pricePerHour": null,
            "maxProgramEgresses": 2
        });
        let profile: crate::cloud_show::ManagedOutputProfile =
            serde_json::from_value(wire.clone()).expect("profile");
        assert_eq!(serde_json::to_value(&profile).expect("json"), wire);
    }

    #[test]
    fn avatar_spend_needs_fresh_enabled_applied_running_output() {
        let fresh = std::time::Duration::from_secs(1);
        assert!(avatar_observation_visible(
            fresh,
            (true, false),
            (true, false),
            (true, false)
        ));
        assert!(avatar_observation_visible(
            fresh,
            (false, true),
            (false, true),
            (false, true)
        ));
        assert!(!avatar_observation_visible(
            fresh,
            (true, true),
            (true, true),
            (false, false)
        ));
        assert!(!avatar_observation_visible(
            fresh,
            (false, false),
            (true, true),
            (true, true)
        ));
        assert!(!avatar_observation_visible(
            fresh,
            (true, true),
            (false, false),
            (true, true)
        ));
        assert!(!avatar_observation_visible(
            fresh,
            (true, false),
            (false, true),
            (true, true)
        ));
        assert!(!avatar_observation_visible(
            std::time::Duration::from_secs(15),
            (true, true),
            (true, true),
            (true, true)
        ));
    }

    fn decode(base64_png: &str) -> image::RgbaImage {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(base64_png)
            .expect("base64");
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "a PNG");
        image::load_from_memory(&bytes).expect("decodes").to_rgba8()
    }

    /// Review L6: each output gets the takeover in its own shape. A 16:9
    /// Screen image goes to `h` byte for byte; `v` gets a 9:16 render with
    /// the image contained on opaque black, so no stage shows around it.
    /// A 9:16 image is the other way round.
    #[test]
    fn each_output_gets_the_takeover_in_its_own_shape() {
        let dir = std::env::temp_dir().join(format!("videorc-takeover-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let red = image::Rgba([255, 0, 0, 255]);
        let wide = dir.join("wide.png");
        image::RgbaImage::from_pixel(320, 180, red)
            .save(&wide)
            .unwrap();
        let wide_bytes = std::fs::read(&wide).unwrap();

        let overlays = takeover_overlays(wide.to_str().unwrap()).unwrap();
        assert_eq!(
            overlays.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
            vec![CloudOverlayOrientation::H, CloudOverlayOrientation::V]
        );
        {
            use base64::Engine as _;
            assert_eq!(
                base64::engine::general_purpose::STANDARD
                    .decode(&overlays[0].1)
                    .unwrap(),
                wide_bytes,
                "the 16:9 image is the horizontal output's, as is"
            );
        }
        let vertical = decode(&overlays[1].1);
        assert_eq!(vertical.dimensions(), (1080, 1920));
        assert_eq!(
            *vertical.get_pixel(540, 960),
            red,
            "the image in the middle"
        );
        for (x, y) in [(540, 10), (540, 1910), (5, 5)] {
            assert_eq!(
                *vertical.get_pixel(x, y),
                image::Rgba([0, 0, 0, 255]),
                "opaque black around it at ({x}, {y})"
            );
        }
        // The contained band is the image's 16:9 at the output's width.
        assert_eq!(*vertical.get_pixel(540, 960 - 300), red);
        assert_eq!(
            *vertical.get_pixel(540, 960 - 310),
            image::Rgba([0, 0, 0, 255])
        );

        let tall = dir.join("tall.jpg");
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(180, 320, red))
            .to_rgb8()
            .save(&tall)
            .unwrap();
        let overlays = takeover_overlays(tall.to_str().unwrap()).unwrap();
        let horizontal = decode(&overlays[0].1);
        assert_eq!(horizontal.dimensions(), (1920, 1080));
        assert_eq!(horizontal.get_pixel(5, 540).0[3], 255, "opaque");
        assert_eq!(horizontal.get_pixel(5, 540).0[..3], [0, 0, 0]);
        let vertical = decode(&overlays[1].1);
        assert_eq!(
            vertical.dimensions(),
            (180, 320),
            "a 9:16 image is the vertical output's, re-encoded as PNG"
        );
        assert!(takeover_overlays(dir.join("missing.png").to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
