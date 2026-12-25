//! Videorc Cloud (plan 184, Phase 1): a solo show that lives on our servers.
//!
//! The Studio composes as today; only the output changes. In cloud mode the
//! session's platform legs are swapped for one RTMPS feed per orientation to
//! the show's runner (the C3 seam in `recording.rs`), and the real
//! destinations are handed to the runner over the control socket. The runner
//! holds the platforms, so a dead computer shows viewers the hold image
//! instead of a dropped broadcast.
//!
//! Rules that shape this module:
//! - Keys never reach the renderer, a log or a settings file (D15). The only
//!   frame that carries them is `destinations.set`, built here and sent on the
//!   socket; `Debug` on every secret-bearing type redacts.
//! - Direct legs reopen only after the web confirms the show is gone (C2). A
//!   desktop that merely lost its own socket must never push the keys the
//!   runner still pushes: two pushes to one key make the platform drop both.
//!   That holds whatever the cloud switch, the rollout or the hours say: a
//!   show the runner holds is found at launch and fed by Go Live (cloud test
//!   2026-10-21, lane 3 F2).
//! - Every YouTube API call stays on this computer (D13): the desktop still
//!   prepares broadcasts and moves them to `complete`; the runner only pushes
//!   video into YouTube's ingest.
//! - Resume never redoes platform setup (C5b). The Resume notice starts a
//!   session bound to the show through `cloud.show.resume`: the feeds come
//!   from the show's ingest, no `destinations.set` is sent, and the runner
//!   keeps the legs it holds, the live YouTube broadcast and its key among
//!   them. Only Go Live hands destinations over.
//! - Go Live never grows a switch (D11): the setting lives on the Livestream
//!   page, on by default when entitled, and a Go Live that cannot use the
//!   cloud streams directly and says why once (`fallback`).
//!
//! The show reaches whoever holds it through one control transport with two
//! kinds (plan 234 D2): the node's control socket, and web control, HTTPS
//! routes on videorc.com with a long-polled state, for a show whose media
//! runs on LiveKit Cloud (`cloud_control_web.rs`). The create answer names
//! the kind, and everything after `open_control` is the same show.
//!
//! The wire shape is plan 184's "Wire shape (Phase 1)". The RPC surface
//! follows `remote_control.rs`: `cloud.status` (every role; remote roles get
//! nothing else), `cloud.settings.set`, `cloud.allowance.refresh`,
//! `cloud.show.resume` and `cloud.show.end` (renderer and admin), and the
//! `cloud.state` event, a whole `CloudStatus` on every change.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::cloud_control_web::{
    CloudRecordingItem, ControlRevAnswer, ControlStateAnswer, DestinationsAnswer, DestinationsBody,
    DestinationsFailure, WebControl, WebIntents,
};
use crate::cloud_talk::{
    CloudCameraHook, CloudOverlayHook, CloudRecordingStatus, CloudRequestHook, CloudRoomStatus,
    CreateShowRoom, GuestActionAnswer, GuestActionBody, GuestDecision, GuestsAnswer, RoomPatch,
    RoomSettingsAnswer, RoomTokenAnswer, RunnerRecordingState, RunnerRoomState, ShowInvite,
    ShowRoomAnswer, TalkLimits, TalkShowState,
};
use crate::protocol::{AiCapabilitiesCloud, EntitlementPlan};
use crate::streaming::{
    StreamOutputOrientation, StreamPlatform, StreamTargetRuntime, StreamTargetState,
};

/// Backend-private identity. Never forwarded to a renderer or diagnostics.
#[derive(Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudDevice {
    pub id: String,
    pub name: String,
    pub kind: &'static str,
}

impl std::fmt::Debug for CloudDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CloudDevice(••••)")
    }
}

impl Default for CloudDevice {
    fn default() -> Self {
        let mut number = uuid::Uuid::new_v4().as_u128();
        let alphabet = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        let mut id = [b'0'; 22];
        for byte in id.iter_mut().rev() {
            *byte = alphabet[(number % 62) as usize];
            number /= 62;
        }
        Self {
            id: String::from_utf8(id.to_vec()).expect("base62"),
            name: "This computer".into(),
            kind: "computer",
        }
    }
}

pub fn sanitize_device_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name = name.replace("://", " ");
    let name: String = name.trim().chars().take(40).collect();
    if name.is_empty() {
        "This computer".into()
    } else {
        name
    }
}

fn valid_device_id(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub fn load_device(database: &crate::storage::Database) -> CloudDevice {
    let mut device = CloudDevice::default();
    if let Ok(Some(id)) = database.load_setting::<String>("cloud.deviceId")
        && valid_device_id(&id)
    {
        device.id = id;
    } else if database.save_setting("cloud.deviceId", &device.id).is_err() {
        // Fail closed: never create a show with an identity that changes on restart.
        device.id.clear();
    }
    #[cfg(debug_assertions)]
    if let Ok(id) = std::env::var("VIDEORC_CLOUD_DEVICE_ID")
        && valid_device_id(&id)
    {
        device.id = id;
    }
    device
}

// Called off the startup path, in spawn_blocking on the first cloud request.
fn resolve_device_name() -> String {
    let mut name = "This computer".to_string();
    #[cfg(unix)]
    {
        let mut bytes = [0u8; 256];
        // SAFETY: the writable buffer is valid for the supplied length.
        if unsafe { libc::gethostname(bytes.as_mut_ptr().cast(), bytes.len()) } == 0 {
            let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
            name = String::from_utf8_lossy(&bytes[..end]).into_owned();
        }
    }
    #[cfg(target_os = "windows")]
    {
        name = std::env::var("COMPUTERNAME").unwrap_or(name);
    }
    #[cfg(target_os = "macos")]
    {
        use std::process::{Command, Stdio};
        if let Ok(mut child) = Command::new("/usr/sbin/scutil")
            .args(["--get", "ComputerName"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        if status.success()
                            && let Ok(output) = child.wait_with_output()
                        {
                            name = String::from_utf8_lossy(&output.stdout).into_owned();
                        }
                        break;
                    }
                    Ok(None) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
    }
    #[cfg(debug_assertions)]
    if let Ok(value) = std::env::var("VIDEORC_CLOUD_DEVICE_NAME") {
        name = value;
    }
    sanitize_device_name(&name)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CloudDeviceKind {
    Computer,
    Phone,
    Browser,
    #[serde(other)]
    Unknown,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CloudAirSource {
    Feed,
    Camera,
    Host,
    #[serde(other)]
    Unknown,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudOnAirWire {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    pub kind: Option<CloudDeviceKind>,
    pub source: Option<CloudAirSource>,
    #[serde(default)]
    pub waiting: bool,
    #[serde(default)]
    pub since: String,
}
impl std::fmt::Debug for CloudOnAirWire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CloudOnAirWire(••••)")
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudOnAirStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub kind: CloudDeviceKind,
    pub source: CloudAirSource,
    pub waiting: bool,
    pub this_device: bool,
    pub since: String,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CloudStoppedBy {
    HandOff,
    TakenOver,
}

#[derive(Debug, Serialize)]
pub struct HandOffAnswer {
    pub ok: bool,
    pub confirmed: bool,
}

pub const CLOUD_SETTINGS_KEY: &str = "cloud.settings";
/// The backend-private `app_settings` row holding the id of the show this
/// desktop holds or last held without seeing it end (`null` when none). Not a
/// secret: the id names the show, and its token and ingest key are never kept.
pub const CLOUD_OPEN_SHOW_KEY: &str = "cloud.openShow";
/// Plan 222 U1: the backend-private `app_settings` row listing the accounts
/// that saw "Videorc Cloud is on" (a SHA-256 prefix of the account's name,
/// never the name), so the notice shows once per account on this computer.
pub const CLOUD_ANNOUNCED_KEY: &str = "cloud.announced";
/// The most accounts the list keeps; the oldest drops first.
const CLOUD_ANNOUNCED_MAX: usize = 32;
pub const CLOUD_STATE_EVENT: &str = "cloud.state";
/// The label of the swapped target and of the physical cloud leg (C3).
pub const CLOUD_TARGET_LABEL: &str = "Videorc Cloud";
/// D12: a hold lasts 30 minutes by default; the Destinations page offers four.
pub const DEFAULT_HOLD_MAX_SECONDS: u32 = 1800;
pub const HOLD_MAX_CHOICES: [u32; 4] = [300, 900, 1800, 3600];
/// D18: a show starts only with at least 5 minutes of the month left.
pub const MIN_SECONDS_LEFT_TO_START: u64 = 300;
/// The desktop pings every 5 s; three missed pings mark it gone (wire shape).
pub const PING_INTERVAL: Duration = Duration::from_secs(5);
const CONTROL_CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// A runner the create just spawned opens its socket only after its engine
/// starts, and the node agent waits up to 15 s for it behind the hello, so
/// the first `welcome` can take that long (the runner's wire notes).
const WELCOME_TIMEOUT: Duration = Duration::from_secs(20);
pub(crate) const ACK_TIMEOUT: Duration = Duration::from_secs(5);
const END_ACK_TIMEOUT: Duration = Duration::from_secs(3);
/// Reconnect backoff after the socket drops: the runner keeps the show, so
/// patience costs nothing; the cap keeps a flapping network from hammering.
pub(crate) const RECONNECT_BACKOFF_SECONDS: [u64; 5] = [1, 2, 4, 8, 15];
/// Plan 222 D7 (L3): with the control socket gone, a feed leg down this long
/// while the web still lists the show live is a lost show, reported to the
/// web, which asks the node's health and ends the show `node-unreachable`
/// only when the node does not answer. Direct legs open only on that answer.
pub const LOST_SHOW_FEED_DOWN: Duration = Duration::from_secs(20);
/// A report the web kept (the node answered, or the web could not ask) is
/// not repeated before this: the hold covers a feed that is the broken side.
const LOST_SHOW_REPORT_COOLDOWN: Duration = Duration::from_secs(60);
/// Plan 222 D5 (L4): the first nodes carry up to 1080p60; above it a session
/// streams directly with `cloud-quality`, and no show is created.
pub const CLOUD_MAX_OUTPUT_PIXELS: u32 = 1920 * 1080;
pub const CLOUD_MAX_OUTPUT_FPS: u32 = 60;
/// The hold image sent to the runner, PNG, at most this many bytes.
const HOLD_IMAGE_MAX_BYTES: usize = 8 * 1024 * 1024;
const CLOSE_CODE_BAD_TOKEN: u16 = 4401;
/// What a waiting intent hears when the socket drops under it.
const SOCKET_DROPPED: &str = "the control socket dropped";
const CLOSE_CODE_NO_SUCH_SHOW: u16 = 4404;

// --- Settings (C6's model; the UI is a later pass) -------------------------

fn default_hold_max_seconds() -> u32 {
    DEFAULT_HOLD_MAX_SECONDS
}

/// The Destinations page's "Videorc Cloud" section, persisted in the backend
/// settings table. Carries no key material by construction.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudSettings {
    /// The switch. `None` is the default: on when entitled (D11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default = "default_hold_max_seconds")]
    pub hold_max_seconds: u32,
    /// The takeover screen shown while the feed is gone (D12). `None`: the
    /// runner draws its default card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_image_screen_id: Option<String>,
}

impl Default for CloudSettings {
    fn default() -> Self {
        Self {
            enabled: None,
            hold_max_seconds: DEFAULT_HOLD_MAX_SECONDS,
            hold_image_screen_id: None,
        }
    }
}

impl CloudSettings {
    /// A stored value outside the offered choices (an old build, a hand edit)
    /// reads as the default rather than as a surprise hold length.
    pub fn normalized(mut self) -> Self {
        if !HOLD_MAX_CHOICES.contains(&self.hold_max_seconds) {
            self.hold_max_seconds = DEFAULT_HOLD_MAX_SECONDS;
        }
        self
    }

    /// The switch as the user left it; the default is on.
    pub fn switch_on(&self) -> bool {
        self.enabled.unwrap_or(true)
    }

    pub fn apply(&mut self, patch: &CloudSettingsPatch) -> Result<()> {
        if let Some(hold) = patch.hold_max_seconds
            && !HOLD_MAX_CHOICES.contains(&hold)
        {
            bail!(
                "The hold limit must be one of {} seconds.",
                HOLD_MAX_CHOICES
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if let Some(enabled) = patch.enabled {
            self.enabled = Some(enabled);
        }
        if let Some(hold) = patch.hold_max_seconds {
            self.hold_max_seconds = hold;
        }
        if let Some(screen) = &patch.hold_image_screen_id {
            self.hold_image_screen_id = screen
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string);
        }
        Ok(())
    }
}

/// `cloud.settings.set` params. `holdImageScreenId: null` clears the image.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudSettingsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_max_seconds: Option<u32>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub hold_image_screen_id: Option<Option<String>>,
}

fn deserialize_double_option<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

/// The settings as the renderer reads them: the switch resolved, the choices
/// beside the value.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudSettingsView {
    pub enabled: bool,
    pub hold_max_seconds: u32,
    pub hold_max_choices: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_image_screen_id: Option<String>,
}

// --- Entitlement (plan 185: the `cloud` block beside the plan) -------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloudEntitlement {
    pub plan: Option<EntitlementPlan>,
    pub cloud: Option<AiCapabilitiesCloud>,
}

impl CloudEntitlement {
    pub fn entitled(&self) -> bool {
        self.cloud.as_ref().is_some_and(|cloud| cloud.enabled)
    }

    /// Plan 224: the plan allows talk shows and the cloud is on (D15).
    pub fn talk_shows(&self) -> bool {
        self.cloud
            .as_ref()
            .is_some_and(|cloud| cloud.enabled && cloud.talk_shows)
    }

    /// The account's plan has cloud hours, whether or not the cloud is on
    /// for it right now: the web's `enabled` is also off during a rollback
    /// (`VIDEORC_CLOUD_DISABLED`) and outside the beta cohort, while a show
    /// started before may still be live on a node.
    pub fn has_cloud_plan(&self) -> bool {
        self.cloud
            .as_ref()
            .is_some_and(|cloud| cloud.enabled || cloud.seconds_per_month > 0)
    }

    fn seconds_remaining(&self) -> u64 {
        self.cloud
            .as_ref()
            .map(AiCapabilitiesCloud::seconds_remaining)
            .unwrap_or(0)
    }
}

// --- Status (the `cloud.state` event and `cloud.status`) -------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CloudPhase {
    Off,
    Connecting,
    Live,
    Hold,
    Resuming,
    Ending,
    Failed,
}

/// Why a Go Live streamed directly (D11): the ONE reason the renderer toasts.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CloudFallbackReason {
    CloudDisabled,
    CloudFull,
    CloudHoursUsedUp,
    CloudNodeUnreachable,
    /// The web's create rate limit: an account's shows in the last hour.
    CloudShowLimit,
    NotEntitled,
    /// Plan 222 D5: the stream quality is above what the first nodes carry
    /// (4K30); the show is never created. Sent once L4 builds the rule.
    CloudQuality,
    /// Plan 222 D6: this desktop remembers a show it does not hold, and
    /// videorc.com could not say whether it is still live. Sent once L3
    /// builds the rule; today the log line says it.
    CloudUnchecked,
    /// Plan 224 (W-G4): the month's guest-hours are used up; a room cannot
    /// open and the next Let in is refused.
    CloudGuestHoursUsedUp,
    /// Plan 224: LiveKit is off or unreachable; no room can open.
    CloudRoomsUnavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudFallback {
    pub reason: CloudFallbackReason,
    pub at: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudShowSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_profile: Option<ManagedOutputProfile>,
    pub id: String,
    pub node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// Live on the runner with no local feed: Resume or End (C5). Never
    /// while this desktop holds the show's room (plan 224).
    pub resumable: bool,
    /// `solo`, `talk` or `test` (plan 224: a resumable talk show rejoins the
    /// room, it never starts a local session). A kind the web adds later is
    /// absent (L6, `known_show_kind`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudHoldStatus {
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudFeedStatus {
    pub orientation: String,
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kbps: Option<u64>,
}

/// The runner restarted mid-show and lost its destinations (plan 184 "When
/// things break": "Videorc Cloud restarted your show"). The restarted runner
/// resumes the show in hold and waits for `destinations.set` again.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudRestart {
    pub at: String,
    /// This computer sent the destinations again. False when it holds no
    /// keys to send (the show was resumed after a relaunch) or the runner
    /// refused them: the platforms stay dark until a new Go Live.
    pub destinations_resent: bool,
}

/// What an end nobody confirmed leaves behind (plan 249 S16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnconfirmedEnd {
    /// An explicit End: the show stays reserved in Ending until a retried
    /// End is confirmed; never a false completed state.
    KeepEnding,
    /// A Stop: the show leaves this runtime but stays remembered, so the
    /// launch check and the next Go Live ask the web before anything else.
    Remember,
}

/// Server-owned streaming interval; absent on legacy runners.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudLiveInterval {
    pub id: String,
    pub requested_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_since: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_requested_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
}

/// Allowlisted reconciliation facts; no authority or credential fields.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudProviderSettlement {
    pub destination_id: String,
    pub provider: String,
    pub state: String,
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_stopped: Option<bool>,
}

/// The whole cloud state, sent on every change as `cloud.state` and answered
/// by `cloud.status`. Secret-free by construction: no url, token or key type
/// is reachable from it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudStatus {
    /// Plan 249 S24: this computer as the show's controller (absent unless
    /// it holds an epoch for the show): what a takeover asks it to switch on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller: Option<crate::cloud_controller::ControllerFacts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_interval: Option<CloudLiveInterval>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provider_lifecycle: Vec<CloudProviderSettlement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_air: Option<CloudOnAirStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<CloudStoppedBy>,
    pub phase: CloudPhase,
    /// The account's `cloud` block says on.
    pub entitled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<EntitlementPlan>,
    pub settings: CloudSettingsView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowance: Option<AiCapabilitiesCloud>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show: Option<CloudShowSummary>,
    /// The local session feeding the show, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The control socket is up.
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<CloudHoldStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feeds: Vec<CloudFeedStatus>,
    /// The runner's platform legs in the desktop's own leg model (C2): one
    /// per handed-over destination, keyed by the desktop's target id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub legs: Vec<StreamTargetRuntime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_seconds: Option<u64>,
    /// The last Go Live that streamed directly, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<CloudFallback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The web confirmed the show is gone while this computer was feeding it
    /// (C2): direct legs may reopen. Until then they never may.
    pub direct_fallback_available: bool,
    /// C6b: the Test cloud that runs, or the last one that ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<CloudTestStatus>,
    /// The runner restarted during this show (the last time it did).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart: Option<CloudRestart>,
    /// Plan 222 Wire shape: while a show runs past the month's cloud hours,
    /// how far past (plan 184 D18: the show keeps going). Absent until U5
    /// sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowance_past: Option<CloudAllowancePast>,
    /// Plan 223 C3: the runner's program measurements while a show is live
    /// or holding; absent otherwise and from an older runner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<CloudProgram>,
    /// Plan 249 S26: each program output's health (managed shows). Absent
    /// when empty, and from an older web.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_health: Vec<CloudOutputHealth>,
    /// Plan 222 U1: `true` once, while this account is entitled and has not
    /// seen "Videorc Cloud is on" on this computer; absent otherwise. The
    /// renderer shows the notice outside a session and answers with
    /// `cloud.announce.seen`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub announce: Option<bool>,
    /// Plan 224: the room this desktop holds, while it holds one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<CloudRoomStatus>,
    /// Plan 224 D10: the cloud recording, on a talk show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<CloudRecordingStatus>,
    /// Plan 253 S7: how long the web took to answer this show's commands.
    /// Absent until a command of a managed talk show was timed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_times: Option<crate::cloud_latency::CloudCommandTimes>,
}

impl CloudStatus {
    /// Plan 249 S26: what this computer's cloud room has on air or recording
    /// now, as the app's lifecycle guards read it (Electron main's
    /// `live-activity.ts` reads the same fields the same way). None unless
    /// the room is open, no hand-off or takeover was reported, and `onAir`,
    /// when present, names this computer with no wait.
    pub fn room_activity(&self) -> Option<&'static str> {
        let room = self.room.as_ref()?;
        if room.phase != crate::cloud_talk::CloudRoomPhase::Open || self.stopped_by.is_some() {
            return None;
        }
        if self
            .on_air
            .as_ref()
            .is_some_and(|on_air| !on_air.this_device || on_air.waiting)
        {
            return None;
        }
        if room.live {
            Some("Your cloud room is live.")
        } else if self
            .recording
            .as_ref()
            .is_some_and(|recording| recording.active)
        {
            Some("Your cloud room is recording.")
        } else {
            None
        }
    }
}

/// `cloud.show.reconnectDestination { targetId }` (plan 223 C3).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconnectDestinationParams {
    pub target_id: String,
}

/// `CloudStatus.allowancePast`: seconds on air past this month's cloud hours.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudAllowancePast {
    pub seconds: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CloudTestPhase {
    Creating,
    Connecting,
    Pushing,
    Ending,
    Done,
}

/// Why a test failed, in the renderer's vocabulary (`cloud-view.ts` words
/// each one). The web's and the runner's strings never reach the renderer
/// unmapped; `message` carries the detail for the console.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CloudTestReason {
    /// The web or the node could not be reached, or the node refused the hello.
    CantReach,
    /// The rollout switch is off.
    Off,
    Full,
    NotEntitled,
    NoHours,
    /// The hour's tests are used up; `reset_at` says when one frees.
    Limit,
    /// A show is already live through the cloud.
    ShowLive,
    /// FFmpeg refused the node's certificate (C1c).
    Certificate,
    /// The push ran but the runner never saw the feed.
    NoFeed,
    /// The feed arrived below its target bitrate.
    TooSlow,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudTestUpload {
    pub orientation: String,
    /// The stream quality's video bitrate, the number the streamer chose.
    pub target_kbps: u32,
    /// What the node received, video and audio together: the median of the
    /// runner's feed readings during the push. Absent when nothing arrived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured_kbps: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudTestResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<CloudTestReason>,
    /// The detail for the console and the support bundle, never copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// From the Test click to the runner reporting live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_to_live_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uploads: Vec<CloudTestUpload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at: Option<String>,
    /// Plan 222 Wire shape (O5): the node the test reached and its region,
    /// and the time to the first RTMPS byte accepted. Absent until O5 fills
    /// them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handshake_ms: Option<u64>,
}

/// `CloudStatus.test`: the test that runs or the last one that ran.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudTestStatus {
    pub phase: CloudTestPhase,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<CloudTestResult>,
}

// --- Wire: desktop -> web ------------------------------------------------------

/// Plan 249 S17: what each managed output really sends, as the web reports
/// it (`lib/cloud/media/output-profile.ts`). Passed to the renderer as
/// given; never a measurement of an encoded file, never a price.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagedOutputProfile {
    pub version: u32,
    pub requested: Vec<ManagedRequestedOutput>,
    pub effective: Vec<ManagedEffectiveOutput>,
    pub qualification: String,
    pub higher_profiles_qualified: bool,
    /// Always null: no price is published for a show.
    pub price_per_hour: Option<u32>,
    pub max_program_egresses: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagedRequestedOutput {
    pub orientation: StreamOutputOrientation,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_kbps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_kbps: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagedEffectiveOutput {
    pub orientation: StreamOutputOrientation,
    pub width: u32,
    pub height: u32,
    /// The encoded stream's rate.
    pub fps: u32,
    /// The picture's qualified cadence inside it.
    pub picture_fps: u32,
    pub video_kbps: u32,
    pub audio_kbps: u32,
    /// What differs from the request: `resolution`, `fps`, `bitrate`.
    #[serde(default)]
    pub differences: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShowOutputSpec {
    pub orientation: StreamOutputOrientation,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_kbps: u32,
    pub audio_kbps: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CreateShowRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<CloudDevice>,
    pub kind: String,
    pub outputs: Vec<ShowOutputSpec>,
    pub hold_max_seconds: u32,
    pub client: ClientInfo,
    /// Plan 222 Wire shape (O5): the region the last Test measured as
    /// fastest, else nothing. Nothing measures it yet, so it is never sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_region: Option<String>,
    /// Plan 224: a talk show's room (`kind: "talk"` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<CreateShowRoom>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClientInfo {
    pub app: String,
    pub version: String,
}

/// `client` in `POST /api/cloud/shows` and in `hello`. The version is the
/// app's release (Electron's `VIDEORC_APP_VERSION`), never the backend crate's
/// 0.9.0: the web and the node read it.
pub fn client_info() -> ClientInfo {
    client_info_with_version(crate::performance_check::desktop_app_version())
}

fn client_info_with_version(version: String) -> ClientInfo {
    ClientInfo {
        app: "desktop".to_string(),
        version,
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShowRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_profile: Option<ManagedOutputProfile>,
    pub id: String,
    #[serde(default)]
    pub status: String,
    /// `solo`, `talk` or `test` (C6b).
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub node_id: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
    /// Plan 222 Wire shape (O5): the node's region, `eu` or `us`.
    #[serde(default)]
    pub region: Option<String>,
    /// Why an ended show ended (`node-unreachable` from the lost route,
    /// `host-ended`, …); absent while it is open.
    #[serde(default)]
    pub end_reason: Option<String>,
}

impl ShowRecord {
    /// The web lists the show as over.
    pub fn is_ended(&self) -> bool {
        self.status == "ended"
    }

    /// A Test cloud's show (C6b): never resumable, and never worth keeping
    /// open for a show or another test.
    pub fn is_test(&self) -> bool {
        self.kind == "test"
    }
}

/// One ingest pair: `{serverUrl}/{streamKey}` is the desktop's cloud target
/// (C3). The key is our node's, scoped to one show, and still a secret.
#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShowIngest {
    pub orientation: StreamOutputOrientation,
    pub server_url: String,
    pub stream_key: String,
}

impl std::fmt::Debug for ShowIngest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShowIngest")
            .field("orientation", &self.orientation)
            .field("server_url", &self.server_url)
            .field("stream_key", &"••••")
            .finish()
    }
}

/// The control socket address and the show token (`vcs1.…`), or, with
/// `kind: "web"`, two empty strings: a show on web control has neither
/// (plan 234, `docs/cloud/managed-media-wire.md` section 1).
#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShowControl {
    pub url: String,
    pub token: String,
    /// The control transport. Absent means the node socket.
    #[serde(default)]
    pub kind: Option<String>,
}

impl std::fmt::Debug for ShowControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShowControl")
            .field("url", &self.url)
            .field("token", &"••••")
            .field("kind", &self.kind)
            .finish()
    }
}

/// How a show is controlled, from its `control.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlKind {
    /// No kind: the node's control socket.
    Node,
    /// `"web"`: HTTPS routes on videorc.com.
    Web,
    /// A transport this build does not know. A new show on one is ended and
    /// streams directly (`cloud-node-unreachable`).
    Unknown,
}

impl ShowControl {
    pub(crate) fn transport_kind(&self) -> ControlKind {
        match self.kind.as_deref() {
            None => ControlKind::Node,
            Some(crate::cloud_control_web::CONTROL_KIND_WEB) => ControlKind::Web,
            Some(_) => ControlKind::Unknown,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateShowResponse {
    pub show: ShowRecord,
    pub ingest: Vec<ShowIngest>,
    pub control: ShowControl,
    #[serde(default)]
    pub allowance: Option<AiCapabilitiesCloud>,
    /// Plan 224: on a talk show, where the renderer joins (`Debug` masks
    /// the token), the invite link and the room's limits.
    #[serde(default)]
    pub room: Option<ShowRoomAnswer>,
    #[serde(default)]
    pub invite: Option<ShowInvite>,
    #[serde(default)]
    pub limits: Option<TalkLimits>,
    /// Plan 267 G2: what the room can do (`features.guestChannels`), so a
    /// room opens with the host's switch already offered. Absent from an
    /// older web: nothing new is offered.
    #[serde(default)]
    pub features: crate::cloud_talk::RoomFeatures,
}

/// `GET /api/cloud/shows/current`. The web never stores ingest keys, so
/// `ingest` is normally absent and resume asks the node instead
/// (`ingest.get`, Wire shape); it is still read when present.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentShowResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_air: Option<CloudOnAirWire>,
    #[serde(default)]
    pub show: Option<ShowRecord>,
    #[serde(default)]
    pub control: Option<ShowControl>,
    #[serde(default)]
    pub ingest: Option<Vec<ShowIngest>>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnAirAnswer {
    #[serde(default)]
    pub rev: Option<u64>,
    #[serde(default)]
    pub on_air: Option<CloudOnAirWire>,
    #[serde(default)]
    pub ingest: Option<Vec<ShowIngest>>,
}

/// `POST /api/cloud/shows/:id/lost` (plan 222 Wire shape, D7): what this
/// computer saw. Every field optional on the wire; the web only logs them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LostShowReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feed_failed_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_lost: Option<bool>,
}

/// The lost route's answer: the show after the web asked the node, open
/// (`live`, `hold`, …) or ended with its `endReason`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LostShowResponse {
    pub show: ShowRecord,
}

/// The web's `{ error: { code, message } }` envelope, classified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudApiError {
    Unauthorized,
    NotEntitled,
    /// 409: a show is already live; the body carries it. Boxed, so every
    /// `Result` that carries this error stays small.
    ShowLive(Option<Box<ShowRecord>>),
    HoursUsedUp {
        reset_at: Option<String>,
    },
    /// 429 on a test show (C6b): the hour's tests are used up.
    TestLimit {
        reset_at: Option<String>,
    },
    /// 429 on a show: the account started too many this hour (cloud test
    /// lane 5 S8, the web's create rate limit).
    ShowLimit {
        reset_at: Option<String>,
    },
    Disabled,
    Full,
    NodeUnreachable,
    /// Plan 224 W-G4 (429): the month's guest-hours are used up.
    GuestHoursUsedUp {
        reset_at: Option<String>,
    },
    /// Plan 224 (503): talk shows are off, or LiveKit is unreachable.
    RoomsUnavailable,
    /// Plan 234 (422): an output is above what a managed show carries. The
    /// desktop cannot know the provider before it creates, so the web says.
    Quality,
    Transport(String),
    Other {
        status: u16,
        code: String,
        message: String,
    },
}

impl std::fmt::Display for CloudApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unauthorized => write!(f, "Sign in to use Videorc Cloud."),
            Self::NotEntitled => write!(f, "Videorc Cloud comes with Videorc Premium."),
            Self::ShowLive(_) => write!(f, "A show is already live through Videorc Cloud."),
            Self::HoursUsedUp { .. } => write!(f, "This month's cloud hours are used up."),
            Self::TestLimit { .. } => write!(f, "This hour's Videorc Cloud tests are used up."),
            Self::ShowLimit { .. } => write!(f, "This hour's Videorc Cloud shows are used up."),
            Self::Disabled => write!(f, "Videorc Cloud is switched off right now."),
            Self::Full => write!(f, "Videorc Cloud is full right now."),
            Self::NodeUnreachable => write!(f, "Videorc Cloud could not be reached."),
            Self::GuestHoursUsedUp { .. } => {
                write!(
                    f,
                    "This month's guest limit is reached. Guests already on stay."
                )
            }
            Self::RoomsUnavailable => write!(f, "Rooms aren't available right now."),
            Self::Quality => write!(
                f,
                "This stream quality is above what Videorc Cloud carries for now."
            ),
            Self::Transport(message) => write!(f, "Videorc Cloud could not be reached: {message}"),
            Self::Other {
                status,
                code,
                message,
            } => write!(
                f,
                "Videorc Cloud request failed ({status} {code}): {message}"
            ),
        }
    }
}

impl std::error::Error for CloudApiError {}

impl CloudApiError {
    /// D11: the reasons a Go Live streams directly instead. Anything else is
    /// an error the user must see as such (sign in; a show already live).
    pub fn fallback_reason(&self) -> Option<CloudFallbackReason> {
        match self {
            Self::NotEntitled => Some(CloudFallbackReason::NotEntitled),
            Self::HoursUsedUp { .. } => Some(CloudFallbackReason::CloudHoursUsedUp),
            Self::ShowLimit { .. } => Some(CloudFallbackReason::CloudShowLimit),
            Self::Disabled => Some(CloudFallbackReason::CloudDisabled),
            Self::Full => Some(CloudFallbackReason::CloudFull),
            Self::NodeUnreachable | Self::Transport(_) => {
                Some(CloudFallbackReason::CloudNodeUnreachable)
            }
            Self::Other { status, .. } if *status >= 500 => {
                Some(CloudFallbackReason::CloudNodeUnreachable)
            }
            Self::GuestHoursUsedUp { .. } => Some(CloudFallbackReason::CloudGuestHoursUsedUp),
            Self::RoomsUnavailable => Some(CloudFallbackReason::CloudRoomsUnavailable),
            Self::Quality => Some(CloudFallbackReason::CloudQuality),
            Self::Unauthorized
            | Self::ShowLive(_)
            | Self::TestLimit { .. }
            | Self::Other { .. } => None,
        }
    }
}

/// Status plus `error.code` into one error (the wire shape's error list).
pub fn classify_cloud_failure(
    status: u16,
    code: &str,
    message: String,
    live_show: Option<ShowRecord>,
    reset_at: Option<String>,
) -> CloudApiError {
    match (status, code) {
        (401, _) => CloudApiError::Unauthorized,
        (403, "cloud-not-entitled") => CloudApiError::NotEntitled,
        (409, "cloud-show-live") => CloudApiError::ShowLive(live_show.map(Box::new)),
        (429, "cloud-hours-used-up") => CloudApiError::HoursUsedUp { reset_at },
        (429, "cloud-test-limit") => CloudApiError::TestLimit { reset_at },
        (429, "cloud-show-limit") => CloudApiError::ShowLimit { reset_at },
        (503, "cloud-disabled") => CloudApiError::Disabled,
        (503, "cloud-full") => CloudApiError::Full,
        (503, "cloud-node-unreachable") => CloudApiError::NodeUnreachable,
        (429, "cloud-guest-hours-used-up") => CloudApiError::GuestHoursUsedUp { reset_at },
        (503, "cloud-rooms-unavailable") => CloudApiError::RoomsUnavailable,
        (422, "cloud-quality") => CloudApiError::Quality,
        _ => CloudApiError::Other {
            status,
            code: code.to_string(),
            message,
        },
    }
}

#[derive(Debug, thiserror::Error)]
#[error("Your show is live on another device. Use Continue here, or end it first.")]
struct CloudShowLiveElsewhere;

pub(crate) fn cloud_refusal(code: &str) -> anyhow::Error {
    if code == "cloud-show-live-elsewhere" {
        return anyhow::Error::new(CloudShowLiveElsewhere);
    }
    anyhow::Error::new(CloudApiError::Other {
        status: 409,
        code: code.into(),
        message: match code {
            "cloud-handoff-update" => {
                "Update Videorc on the other computer first, or end the stream and go live again."
            }
            "cloud-handoff-unsupported" => "This show cannot continue on another device.",
            "cloud-source-not-ready" => "This computer is not sending to the show yet. Try again.",
            "cloud-not-on-air" => "This computer is not on air.",
            "cloud-show-live-elsewhere" => {
                "Your show is live on another device. Use Continue here, or end it first."
            }
            _ => "There is no Videorc Cloud show to resume.",
        }
        .into(),
    })
}

pub(crate) fn safe_continuation_error(error: CloudApiError) -> CloudApiError {
    match error {
        CloudApiError::Other { status, code, .. } => CloudApiError::Other {
            status,
            message: match code.as_str() {
                "cloud-handoff-update" => "Update Videorc on the other computer first, or end the stream and go live again.",
                "cloud-handoff-unsupported" => "This show cannot continue on another device.",
                "cloud-source-not-ready" => "This computer is not sending to the show yet. Try again.",
                "cloud-not-on-air" => "This computer is not on air.",
                _ => "Videorc Cloud could not continue the show. Try again.",
            }.into(), code,
        },
        other => other,
    }
}

pub(crate) fn continuation_error_code(error: &anyhow::Error) -> Option<&'static str> {
    if error.is::<CloudShowLiveElsewhere>() {
        return Some("cloud-show-live-elsewhere");
    }
    let CloudApiError::Other { code, .. } = error.downcast_ref::<CloudApiError>()? else {
        return None;
    };
    [
        "cloud-handoff-update",
        "cloud-handoff-unsupported",
        "cloud-source-not-ready",
        "cloud-not-on-air",
        "cloud-show-live-elsewhere",
        "cloud-nothing-to-resume",
    ]
    .into_iter()
    .find(|known| *known == code)
}

/// The web API as the show needs it. Implemented by `VideorcApiClient` and by
/// the tests' fake. Static dispatch keeps the futures `Send` without a trait
/// object.
pub trait CloudWebApi: Send + Sync + 'static {
    fn create_show(
        &self,
        bearer: &str,
        request: &CreateShowRequest,
    ) -> impl Future<Output = std::result::Result<CreateShowResponse, CloudApiError>> + Send;
    fn current_show(
        &self,
        bearer: &str,
    ) -> impl Future<Output = std::result::Result<CurrentShowResponse, CloudApiError>> + Send;
    fn on_air(
        &self,
        bearer: &str,
        show_id: &str,
        device: &CloudDevice,
        source: &str,
        step: &str,
    ) -> impl Future<Output = std::result::Result<OnAirAnswer, CloudApiError>> + Send;
    fn hand_off(
        &self,
        bearer: &str,
        show_id: &str,
        device: &CloudDevice,
    ) -> impl Future<Output = std::result::Result<(), CloudApiError>> + Send;
    fn end_show(
        &self,
        bearer: &str,
        show_id: &str,
    ) -> impl Future<Output = std::result::Result<(), CloudApiError>> + Send;
    fn allowance(
        &self,
        bearer: &str,
    ) -> impl Future<Output = std::result::Result<AiCapabilitiesCloud, CloudApiError>> + Send;
    /// Plan 222 D7: this computer lost its show; the web asks the node.
    fn report_lost_show(
        &self,
        bearer: &str,
        show_id: &str,
        report: &LostShowReport,
    ) -> impl Future<Output = std::result::Result<LostShowResponse, CloudApiError>> + Send;
    // --- Plan 224: talk shows (the web's `talk-route.ts`) ---
    fn room_token(
        &self,
        bearer: &str,
        show_id: &str,
    ) -> impl Future<Output = std::result::Result<RoomTokenAnswer, CloudApiError>> + Send;
    fn get_room(
        &self,
        bearer: &str,
        show_id: &str,
    ) -> impl Future<Output = std::result::Result<RoomSettingsAnswer, CloudApiError>> + Send;
    fn patch_room(
        &self,
        bearer: &str,
        show_id: &str,
        patch: &RoomPatch,
    ) -> impl Future<Output = std::result::Result<RoomSettingsAnswer, CloudApiError>> + Send;
    fn rotate_invite(
        &self,
        bearer: &str,
        show_id: &str,
    ) -> impl Future<Output = std::result::Result<ShowInvite, CloudApiError>> + Send;
    fn list_guests(
        &self,
        bearer: &str,
        show_id: &str,
        since: Option<&str>,
    ) -> impl Future<Output = std::result::Result<GuestsAnswer, CloudApiError>> + Send;
    fn decide_request(
        &self,
        bearer: &str,
        show_id: &str,
        request_id: &str,
        decision: GuestDecision,
    ) -> impl Future<Output = std::result::Result<(), CloudApiError>> + Send;
    fn guest_action(
        &self,
        bearer: &str,
        show_id: &str,
        guest_id: &str,
        body: &GuestActionBody,
    ) -> impl Future<Output = std::result::Result<GuestActionAnswer, CloudApiError>> + Send;
    // --- Plan 234: web control (`docs/cloud/managed-media-wire.md`, section 2) ---
    /// `GET …/state?since=<rev>`, long-polled: the socket's `welcome` and
    /// `state`.
    fn control_state(
        &self,
        bearer: &str,
        show_id: &str,
        since: Option<u64>,
        idle: bool,
    ) -> impl Future<Output = std::result::Result<ControlStateAnswer, CloudApiError>> + Send;
    /// `PUT …/destinations`: the socket's `destinations.set`. The body
    /// carries the stream keys and is never logged.
    fn set_destinations(
        &self,
        bearer: &str,
        show_id: &str,
        body: &DestinationsBody,
    ) -> impl Future<Output = std::result::Result<DestinationsAnswer, DestinationsFailure>> + Send;
    /// `PUT …/hold-image`: the socket's `hold.image.set`.
    fn set_hold_image(
        &self,
        bearer: &str,
        show_id: &str,
        png_base64: &str,
    ) -> impl Future<Output = std::result::Result<(), CloudApiError>> + Send;
    /// `PUT …/stage`: the socket's `stage.set`. `stage` is the frame's
    /// fields.
    fn set_stage(
        &self,
        bearer: &str,
        show_id: &str,
        stage: &Value,
    ) -> impl Future<Output = std::result::Result<ControlRevAnswer, CloudApiError>> + Send;
    /// `POST …/legs/end`: the socket's `legs.end`. The body carries the
    /// addresses this computer holds and is never logged.
    fn end_legs(
        &self,
        bearer: &str,
        show_id: &str,
        body: &DestinationsBody,
    ) -> impl Future<Output = std::result::Result<ControlRevAnswer, CloudApiError>> + Send;
    /// `POST …/recording`: the socket's `recording.start` and `.stop`.
    fn set_recording(
        &self,
        bearer: &str,
        show_id: &str,
        on: bool,
    ) -> impl Future<Output = std::result::Result<ControlRevAnswer, CloudApiError>> + Send;
    // --- Plan 234: cloud recordings (wire section 13.2) ---
    /// `GET /api/cloud/recordings`: the account's recordings, without URLs.
    fn list_recordings(
        &self,
        bearer: &str,
    ) -> impl Future<Output = std::result::Result<Vec<CloudRecordingItem>, CloudApiError>> + Send;
    /// `GET /api/cloud/recordings/:id/playlist`: a managed take's playlist.
    /// Its segment lines are presigned URLs: a secret, never logged.
    fn recording_playlist(
        &self,
        bearer: &str,
        recording_id: &str,
    ) -> impl Future<Output = std::result::Result<String, CloudApiError>> + Send;
    /// A presigned segment, through the verified HTTP client, never FFmpeg.
    fn recording_segment(
        &self,
        url: &str,
        path: &std::path::Path,
    ) -> impl Future<Output = std::result::Result<(), crate::cloud_control_web::SegmentFetchError>> + Send;
}

// --- Wire: the control socket -------------------------------------------------

/// A frame from the runner, or the socket's end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlFrameIn {
    Text(String),
    Closed { code: Option<u16> },
}

pub trait ControlTransport: Send + 'static {
    fn send(&mut self, frame: Value) -> impl Future<Output = Result<()>> + Send;
    /// `None` when the socket is gone without a close frame.
    fn recv(&mut self) -> impl Future<Output = Option<ControlFrameIn>> + Send;
    fn close(&mut self) -> impl Future<Output = ()> + Send;
}

pub trait ControlConnector: Send + Sync + 'static {
    type Transport: ControlTransport;
    fn connect(&self, url: &str) -> impl Future<Output = Result<Self::Transport>> + Send;
}

/// The control socket carries the show token and every platform key in
/// `destinations.set`, so a release build speaks to a node over TLS only
/// (`wss://`). A dev build also takes `ws://`, for the local agent the smokes
/// run. `None` when the url may be used.
pub fn control_url_problem(url: &str, dev_build: bool) -> Option<String> {
    let scheme = reqwest::Url::parse(url)
        .map(|parsed| parsed.scheme().to_string())
        .unwrap_or_default();
    match scheme.as_str() {
        "wss" => None,
        "ws" if dev_build => {
            tracing::warn!("The Videorc Cloud control socket is not encrypted (dev build).");
            None
        }
        _ => Some(
            "Videorc Cloud gave a control address without TLS, so this computer won't send it your stream keys."
                .to_string(),
        ),
    }
}

/// The feed, before any key is handed over: a release build sends video
/// only over RTMPS to a node it can check by name (C1c). FFmpeg's OpenSSL
/// backend binds the name only for a DNS host, so an IP literal is refused
/// too. A dev build allows both for a local MediaMTX, and says so.
pub fn ingest_url_problem(server_url: &str, dev_build: bool) -> Option<String> {
    let Ok(parsed) = reqwest::Url::parse(server_url) else {
        return Some("Videorc Cloud gave an ingest address this computer can't read.".to_string());
    };
    let by_ip = parsed.host_str().is_some_and(|host| {
        host.trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok()
    });
    if parsed.scheme() != "rtmps" {
        if !dev_build {
            return Some(
                "Videorc Cloud gave an ingest address without TLS, so this computer won't send video to it."
                    .to_string(),
            );
        }
        tracing::warn!("The cloud feed is not encrypted (dev build).");
    }
    if by_ip {
        if !dev_build {
            return Some(
                "Videorc Cloud gave an ingest address by IP, whose certificate this computer can't check by name."
                    .to_string(),
            );
        }
        tracing::warn!(
            "The cloud feed's host is an IP address: FFmpeg checks its certificate chain but not its name (dev build)."
        );
    }
    None
}

/// `tokio-tungstenite` over TLS, the production transport.
pub struct WsConnector;

pub struct WsTransport {
    ws: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
}

impl ControlConnector for WsConnector {
    type Transport = WsTransport;

    async fn connect(&self, url: &str) -> Result<WsTransport> {
        if let Some(problem) = control_url_problem(url, cfg!(debug_assertions)) {
            bail!(problem);
        }
        let (ws, _) = tokio::time::timeout(
            CONTROL_CONNECT_TIMEOUT,
            tokio_tungstenite::connect_async(url),
        )
        .await
        .context("Videorc Cloud control socket connect timed out.")?
        .context("Videorc Cloud control socket connect failed.")?;
        Ok(WsTransport { ws })
    }
}

impl ControlTransport for WsTransport {
    async fn send(&mut self, frame: Value) -> Result<()> {
        use tokio_tungstenite::tungstenite::Message;
        self.ws
            .send(Message::Text(frame.to_string().into()))
            .await
            .context("Videorc Cloud control socket send failed.")
    }

    async fn recv(&mut self) -> Option<ControlFrameIn> {
        use tokio_tungstenite::tungstenite::Message;
        loop {
            match self.ws.next().await {
                None | Some(Err(_)) => return None,
                Some(Ok(Message::Text(text))) => {
                    return Some(ControlFrameIn::Text(text.to_string()));
                }
                Some(Ok(Message::Close(frame))) => {
                    return Some(ControlFrameIn::Closed {
                        code: frame.map(|frame| u16::from(frame.code)),
                    });
                }
                Some(Ok(Message::Ping(payload))) => {
                    let _ = self.ws.send(Message::Pong(payload)).await;
                }
                Some(Ok(_)) => continue,
            }
        }
    }

    async fn close(&mut self) {
        use tokio_tungstenite::tungstenite::Message;
        let _ = self.ws.send(Message::Close(None)).await;
    }
}

/// `state` from the runner (wire shape, Runner -> client). Open strings for
/// the phases and states: a runner one release ahead must never break the
/// desktop's parse.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunnerState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_interval: Option<CloudLiveInterval>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provider_lifecycle: Vec<CloudProviderSettlement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_air: Option<CloudOnAirWire>,
    #[serde(default)]
    pub phase: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<CloudHoldStatus>,
    #[serde(default)]
    pub live_seconds: u64,
    #[serde(default)]
    pub feeds: Vec<CloudFeedStatus>,
    #[serde(default)]
    pub legs: Vec<RunnerLeg>,
    /// This runner process holds a destination list (from a client or from
    /// the agent). `None` from a runner older than the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destinations_set: Option<bool>,
    /// How many times the agent restarted this show's runner after a crash;
    /// it only grows. `None` from a runner older than the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarts: Option<u32>,
    /// This runner process holds a custom hold image (the agent hands a
    /// restarted runner the last one it relayed). `None` from an older runner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_image_set: Option<bool>,
    /// Plan 223 C1: the program as the runner measures it, once a second.
    /// Absent on `starting`, `ending` and `ended`, and from an older runner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<CloudProgram>,
    /// Plan 249 S26: each program output's health, layer by layer, from the
    /// web (`lib/cloud/media/output-health.ts`). Empty from an older web.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_health: Vec<CloudOutputHealth>,
    /// Plan 224: the room, on a talk show only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<RunnerRoomState>,
    /// Plan 224 D10: the cloud recording, on a talk show only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<RunnerRecordingState>,
}

/// The runner's `program` block (plan 223 C1, `docs/wire-notes.md`): what
/// leaves our servers, as numbers. Every field optional and skipped when
/// absent; nothing here is stored or forwarded.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CloudProgram {
    /// RMS of the program audio over the last second, dBFS, floored at -100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_rms_db: Option<f64>,
    /// Whole seconds in a row under -60 dBFS (climbs during a hold).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_silent_seconds: Option<u64>,
    /// Whole seconds in a row whose composed frame averages 16/255 or darker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub black_seconds: Option<u64>,
    /// Seconds since the last decoded frame while the feed's bytes still
    /// arrive; present once that is 3 s or more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_seconds: Option<u64>,
    /// How far the sound is behind the picture at the output, ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub av_skew_ms: Option<f64>,
}

// The frame and the status derive `Eq` for their change detection; a
// parsed JSON number is never NaN, so the marker holds.
impl Eq for CloudProgram {}

/// Plan 249 S26: one program output's health, as the web builds it
/// (`lib/cloud/media/output-health.ts`, the wire contract's section 3).
/// Open strings: a web one release ahead never breaks the parse, and a
/// value this desktop does not know is read as Unknown, never as healthy.
/// Counts and states only: no address, token, frame, asset or name.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudOutputHealth {
    /// `stream` or `recording`.
    #[serde(default)]
    pub output: String,
    /// `horizontal` or `vertical`.
    #[serde(default)]
    pub orientation: String,
    /// The egress's status (`starting`, `active`, `ending`, …, or `none`).
    #[serde(default)]
    pub egress: String,
    /// The streaming egress also writes the take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub also_records: Option<bool>,
    /// `reporting`, `stale` or `missing`.
    #[serde(default)]
    pub page: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_age_seconds: Option<u64>,
    #[serde(default)]
    pub joined: bool,
    /// `measured`, `unmeasured` (the page reports without a meter) or
    /// `unknown` (the page does not report). The page measures what it
    /// plays, never the encoded audio.
    #[serde(default)]
    pub audio: String,
    /// The page's counters, only while it reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<CloudProgram>,
    /// The stage the page last said it applied, only while it reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faults: Option<CloudOutputFaults>,
}

/// Plan 249 S26: the page's fault counts since its load.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudOutputFaults {
    /// Graphic, avatar or scene snapshots that failed to draw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<u64>,
    /// Streams the page refused unread at a size, rate or concurrency bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunnerLeg {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broadcast_id: Option<String>,
    pub id: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub orientation: String,
    #[serde(default)]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Plan 234 (web control, section 8.4): the web asks for this leg's
    /// address again, because only this computer holds it. Never sent by a
    /// runner, and never part of the status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resend: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum RunnerFrame {
    Welcome {
        #[serde(default)]
        state: RunnerState,
    },
    State {
        #[serde(default)]
        state: RunnerState,
    },
    Ack {
        id: String,
        #[serde(default)]
        ok: bool,
        #[serde(default)]
        error: Option<String>,
        /// Wire shape: only `ingest.get` acks carry a result.
        #[serde(default)]
        result: Option<Value>,
    },
    Pong,
    #[serde(other)]
    Unknown,
}

/// A runner leg in the desktop's leg model (C2). The runner's `id` is the
/// desktop's target id, so the row maps straight back onto the destination.
pub fn runner_leg_to_runtime(leg: &RunnerLeg) -> StreamTargetRuntime {
    StreamTargetRuntime {
        target_id: leg.id.clone(),
        platform: parse_platform(&leg.platform),
        label: leg.label.clone(),
        state: match leg.state.as_str() {
            "connecting" => StreamTargetState::Connecting,
            "live" => StreamTargetState::Live,
            "reconnecting" => StreamTargetState::Reconnecting,
            "failed" => StreamTargetState::Failed,
            "ended" => StreamTargetState::Stopped,
            _ => StreamTargetState::Warning,
        },
        message: leg.error.clone(),
        redacted_url: None,
        // Plan 218 counts this computer's own fifo overflows; a runner leg
        // has none (the node's uplink is not the streamer's).
        uplink_overflows: None,
        uplink_overflow_at: None,
    }
}

fn parse_platform(id: &str) -> StreamPlatform {
    serde_json::from_value::<StreamPlatform>(Value::String(id.to_string()))
        .unwrap_or(StreamPlatform::Custom)
}

/// One destination for `destinations.set`: `url` carries the key, so this
/// value lives in memory only and `Debug` never shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct HandoverDestination {
    pub broadcast_id: Option<String>,
    pub id: String,
    pub platform: String,
    pub label: String,
    pub orientation: String,
    pub url: String,
}

impl std::fmt::Debug for HandoverDestination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HandoverDestination")
            .field("id", &self.id)
            .field("platform", &self.platform)
            .field("label", &self.label)
            .field("orientation", &self.orientation)
            .field("url", &"••••")
            .finish()
    }
}

/// The `destinations.set` intent. `replace` (plan 222 review M3, additive on
/// the wire: sent only when true) makes the runner end the legs the list
/// does not name; the Go Live hand-over sets it, because the list is every
/// platform the host has now, and a show held since before a platform was
/// switched off must not keep that leg beside the chosen ones. A single-id
/// Reconnect and the re-send after a runner restart leave it off: the
/// runner's upsert (plan 223 C2) keeps every running leg.
pub(crate) fn destinations_set_frame(
    id: &str,
    destinations: &[HandoverDestination],
    replace: bool,
) -> Value {
    let mut frame = json!({
        "t": "intent",
        "id": id,
        "kind": "destinations.set",
        "destinations": destinations
            .iter()
            .map(|destination| { let mut value = json!({
                "id": destination.id,
                "platform": destination.platform,
                "label": destination.label,
                "orientation": destination.orientation,
                "url": destination.url,
            });
                if let Some(id) = &destination.broadcast_id { value["broadcastId"] = json!(id); }
                value
            })
            .collect::<Vec<_>>(),
    });
    if replace {
        frame["replace"] = Value::Bool(true);
    }
    frame
}

fn reconnect_candidates(
    legs: &[RunnerLeg],
    candidates: &[HandoverDestination],
) -> Vec<HandoverDestination> {
    legs.iter()
        .filter_map(|leg| {
            let matching: Vec<_> = candidates
                .iter()
                .filter(|c| c.platform == leg.platform && c.orientation == leg.orientation)
                .collect();
            let same_platform_legs = legs
                .iter()
                .filter(|other| {
                    other.platform == leg.platform && other.orientation == leg.orientation
                })
                .count();
            let candidate = if matching.len() == 1 && same_platform_legs == 1 {
                matching.first().copied()
            } else {
                let by_label: Vec<_> = matching
                    .into_iter()
                    .filter(|c| c.label == leg.label)
                    .collect();
                let unique_leg = legs
                    .iter()
                    .filter(|other| {
                        other.platform == leg.platform
                            && other.orientation == leg.orientation
                            && other.label == leg.label
                    })
                    .count()
                    == 1;
                (by_label.len() == 1 && unique_leg).then(|| by_label[0])
            }?;
            let mut destination = candidate.clone();
            destination.id = leg.id.clone();
            destination.label = leg.label.clone();
            destination.broadcast_id = leg.broadcast_id.clone();
            Some(destination)
        })
        .collect()
}

fn hello_frame(token: &str) -> Value {
    json!({ "t": "hello", "token": token, "client": client_info() })
}

fn intent_frame(id: &str, kind: &str) -> Value {
    json!({ "t": "intent", "id": id, "kind": kind })
}

pub(crate) fn new_intent_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub(crate) fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

// --- Runtime (the slot) -----------------------------------------------------

/// An intent's ack: `Ok` carries the runner's optional `result` (only
/// `ingest.get` has one today), `Err` the refusal or transport problem.
pub(crate) type AckResult = std::result::Result<Option<Value>, String>;
type AckSender = oneshot::Sender<AckResult>;

/// A request from the show's owner to the socket task.
pub(crate) struct ControlRequest {
    frame: Value,
    ack: Option<(String, AckSender)>,
}

#[cfg(test)]
impl ControlRequest {
    /// Test support: what a test's stand-in runner received, acked `ok` or
    /// refused with `refusal`.
    pub(crate) fn answer_for_tests(self, refusal: Option<&str>) -> Value {
        if let Some((_, waiter)) = self.ack {
            let _ = waiter.send(match refusal {
                None => Ok(None),
                Some(problem) => Err(problem.to_string()),
            });
        }
        self.frame
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ActiveShow {
    pub(crate) record: ShowRecord,
    pub(crate) control: ShowControl,
    /// Present after a create, or when `GET current` handed it back.
    pub(crate) ingest: Option<Vec<ShowIngest>>,
    /// The local session feeding the show; `None` is a resumable show.
    pub(crate) session_id: Option<String>,
    pub(crate) destinations: Vec<HandoverDestination>,
    /// The runner acked `destinations` for this show: from then on a state
    /// without legs means it restarted and lost them.
    pub(crate) handed_over: bool,
    /// The hold image this computer handed over, in memory only: a runner
    /// that restarts draws its default card until it gets it again.
    pub(crate) hold_image_png_base64: Option<String>,
    /// Set by a resume until the runner reports live again.
    pub(crate) resuming: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FailedShow {
    end_reason: String,
    message: String,
    /// The web confirmed the show gone while a session fed it (C2).
    direct_fallback: bool,
}

/// Clears an abandoned prepare, including cancellation of the resume future.
struct ResumeClaimGuard {
    slot: CloudShowSlot,
    show_id: String,
    session_id: String,
    keep: bool,
}

impl Drop for ResumeClaimGuard {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        let mut runtime = lock(&self.slot);
        if runtime.show.as_ref().is_some_and(|show| {
            show.record.id == self.show_id
                && show
                    .session_id
                    .as_deref()
                    .is_none_or(|id| id == self.session_id)
        }) {
            runtime.pending_feed_go = false;
            runtime.claiming_air = false;
        }
    }
}

#[derive(Default)]
pub struct CloudShowRuntime {
    pub(crate) device: CloudDevice,
    pub(crate) device_name: Option<Arc<tokio::sync::OnceCell<String>>>,
    pub(crate) stopped_by: Option<CloudStoppedBy>,
    pub settings: CloudSettings,
    pub entitlement: CloudEntitlement,
    pub(crate) connected: bool,
    ending: bool,
    continuation_stop_in_flight: bool,
    pub(crate) pending_feed_go: bool,
    pub(crate) claiming_air: bool,
    // The foreign talk claim already given its duplicate-join grace window.
    talk_claim_seen: Option<(String, String)>,
    created_this_run: std::collections::HashSet<String>,
    last_discovery: Option<tokio::time::Instant>,
    pub(crate) show: Option<ActiveShow>,
    pub(crate) runner: Option<RunnerState>,
    /// Which cloud recording runs (plan 265).
    recording_runs: crate::cloud_talk::RecordingRuns,
    pub(crate) failed: Option<FailedShow>,
    pub(crate) fallback: Option<CloudFallback>,
    pub(crate) end_reason: Option<String>,
    pub(crate) message: Option<String>,
    /// Bumped with every new show or socket owner so a stale task stops.
    pub(crate) generation: u64,
    pub(crate) destinations_generation: Arc<crate::cloud_control_web::DestinationGeneration>,
    pub(crate) control_tx: Option<ControlHandle>,
    pub(crate) downloads: Arc<crate::cloud_control_web::RecordingDownloadJobs>,
    /// Plan 253 S7: the show whose web commands were timed, and their
    /// times. On the status only while that show is the one held.
    pub(crate) command_times: Option<(String, crate::cloud_latency::CloudCommandTimes)>,
    /// Plan 224: the room this desktop holds, beside `show`; cleared with
    /// it. Its token is the one secret in the runtime.
    pub(crate) talk: Option<TalkShowState>,
    /// A failed open still owns its camera return; a later lend must wait.
    pub(crate) room_camera_returning: bool,
    /// Serialize camera acquisition across open and resume, including failed opens.
    pub(crate) room_open_gate: Arc<tokio::sync::Mutex<()>>,
    /// A failed open must finish End before this process can recover its room.
    pub(crate) failed_room_open_end: Option<String>,
    pub(crate) failed_room_end_in_flight: bool,
    /// Changes whenever failed-open cleanup begins; orders current-show reads.
    pub(crate) failed_room_cleanup_generation: u64,
    /// C6b: the test that runs or the last one that ran, and the running
    /// test task's cancel switch (`Some` only while it runs).
    test: Option<CloudTestStatus>,
    test_run: Option<watch::Sender<bool>>,
    pub(crate) restart: Option<CloudRestart>,
    /// The show this desktop holds, or last held without seeing it end,
    /// kept across launches (`CLOUD_OPEN_SHOW_KEY`): a relaunch asks the web
    /// for it even when the account's cloud is off right now (lane 3 F2).
    remembered_show: Option<String>,
    /// The show id the last emit saw: a change moves `remembered_show`.
    show_seen: Option<String>,
    /// `remembered_show` as last handed to the `remember` hook.
    remembered_persisted: Option<String>,
    /// Plan 222 D7: when this computer's own feed leg to the show went down
    /// (reconnecting or failed), while a session feeds it; `None` while it
    /// is up. Set by the session's FFmpeg monitor (`note_feed_leg`).
    feed_down_since: Option<tokio::time::Instant>,
    /// The last lost report the web kept, so it is not repeated at once.
    lost_reported_at: Option<tokio::time::Instant>,
    /// Plan 222 U5: the runner's `live_seconds` when the cached allowance
    /// was last replaced, so the minutes on air since then add to its
    /// `secondsUsed`. `None` until a runner reports after the replacement.
    allowance_live_mark: Option<u64>,
    /// Plan 222 U1: this account has not seen "Videorc Cloud is on" here.
    announce_due: bool,
    /// Plan 222 review L4: the launch check (C5) got the web's answer for
    /// this sign-in. Until it has, every successful entitlement refresh
    /// runs it again; a sign-out clears it.
    launch_checked: bool,
    /// A launch check is on the web right now: a second one waits for it
    /// rather than racing its socket.
    launch_check_in_flight: bool,
}

/// Plan 222 U5 (plan 184 D18): seconds on air past the month's cloud hours,
/// or `None` while within them. The cached allowance counts what the web had
/// metered when it arrived; the runner's clock adds the time since (`mark`).
/// The web's `secondsUsed` already includes any overage (its meter).
pub fn allowance_past_seconds(
    allowance: Option<&AiCapabilitiesCloud>,
    live_seconds: u64,
    mark: u64,
) -> Option<u64> {
    let allowance = allowance?;
    if allowance.seconds_per_month == 0 {
        return None;
    }
    let used = allowance
        .seconds_used
        .saturating_add(live_seconds.saturating_sub(mark));
    let past = used.saturating_sub(allowance.seconds_per_month);
    (past > 0).then_some(past)
}

/// Plan 222 U1: the key `CLOUD_ANNOUNCED_KEY` lists for an account: a
/// SHA-256 prefix of its username (else its email), so the settings table
/// never holds the name. `None` for an account without either.
pub fn announce_account_key(username: Option<&str>, email: Option<&str>) -> Option<String> {
    use sha2::{Digest, Sha256};
    let name = username
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| email.map(str::trim).filter(|email| !email.is_empty()))?;
    let digest = Sha256::digest(name.to_lowercase().as_bytes());
    Some(
        digest[..12]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// The accounts that saw the notice, or none (nothing saved, or a row that
/// does not parse): never a startup failure.
pub fn load_announced(database: &crate::storage::Database) -> Vec<String> {
    match database.load_setting::<Vec<String>>(CLOUD_ANNOUNCED_KEY) {
        Ok(Some(keys)) => keys,
        Ok(None) => Vec::new(),
        Err(error) => {
            tracing::warn!("Could not load the Videorc Cloud notice list: {error:#}");
            Vec::new()
        }
    }
}

/// `seen` with `key` added at the end, the oldest dropped past the cap.
pub fn announced_with(mut seen: Vec<String>, key: &str) -> Vec<String> {
    seen.retain(|entry| entry != key);
    seen.push(key.to_string());
    if seen.len() > CLOUD_ANNOUNCED_MAX {
        let extra = seen.len() - CLOUD_ANNOUNCED_MAX;
        seen.drain(..extra);
    }
    seen
}

pub type CloudShowSlot = Arc<StdMutex<CloudShowRuntime>>;

/// The slot at launch, with the show the last run remembered.
pub fn new_cloud_show_slot_remembering(
    settings: CloudSettings,
    remembered_show: Option<String>,
) -> CloudShowSlot {
    Arc::new(StdMutex::new(CloudShowRuntime {
        settings: settings.normalized(),
        remembered_persisted: remembered_show.clone(),
        remembered_show,
        ..CloudShowRuntime::default()
    }))
}

/// The show the last run remembered, or `None` (nothing saved, `null`, or a
/// row that does not parse): never a startup failure.
pub fn load_remembered_show(database: &crate::storage::Database) -> Option<String> {
    match database.load_setting::<Option<String>>(CLOUD_OPEN_SHOW_KEY) {
        Ok(remembered) => remembered.flatten(),
        Err(error) => {
            tracing::warn!("Could not load the remembered Videorc Cloud show: {error:#}");
            None
        }
    }
}

/// The persisted settings, or the defaults when nothing was saved or the
/// saved row does not parse (an older build): never a startup failure.
pub fn load_settings(database: &crate::storage::Database) -> CloudSettings {
    match database.load_setting::<CloudSettings>(CLOUD_SETTINGS_KEY) {
        Ok(Some(settings)) => settings.normalized(),
        Ok(None) => CloudSettings::default(),
        Err(error) => {
            tracing::warn!("Could not load the Videorc Cloud settings: {error:#}");
            CloudSettings::default()
        }
    }
}

/// The show kinds `backend-rpc-contract.ts` closes `show.kind` to. The web's
/// `kind` is an open string, so a kind it adds later reads as absent here
/// (plan 222 review L6) rather than failing a shipped desktop's strict
/// contract; `ShowRecord::kind` keeps the raw value.
const SHOW_KINDS: [&str; 3] = ["solo", "talk", "test"];

fn known_show_kind(kind: &str) -> Option<String> {
    SHOW_KINDS.contains(&kind).then(|| kind.to_string())
}

pub(crate) fn lock(slot: &CloudShowSlot) -> std::sync::MutexGuard<'_, CloudShowRuntime> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl CloudShowRuntime {
    /// Replace the cached allowance (plan 222 U5): the runner's clock from
    /// here on adds to its `secondsUsed`.
    pub(crate) fn replace_allowance(&mut self, allowance: Option<AiCapabilitiesCloud>) {
        self.entitlement.cloud = allowance;
        self.allowance_live_mark = self.runner.as_ref().map(|runner| runner.live_seconds);
    }

    /// A runner state arrived: the first after an allowance replacement
    /// marks where its clock stood.
    fn set_runner(&mut self, state: RunnerState) {
        if self.allowance_live_mark.is_none() {
            self.allowance_live_mark = Some(state.live_seconds);
        }
        self.recording_runs.note(state.recording.as_ref());
        self.runner = Some(state);
    }

    /// Plan 222 U1: whether this account still has "Videorc Cloud is on" to
    /// see here. Returns whether the status changed.
    pub fn set_announce_due(&mut self, due: bool) -> bool {
        let before = self.status().announce;
        self.announce_due = due;
        before != self.status().announce
    }

    pub fn phase(&self) -> CloudPhase {
        if self.failed.is_some() {
            return CloudPhase::Failed;
        }
        if self.ending {
            return CloudPhase::Ending;
        }
        let Some(show) = &self.show else {
            return CloudPhase::Off;
        };
        if !self.connected {
            return CloudPhase::Connecting;
        }
        match self.runner.as_ref().map(|runner| runner.phase.as_str()) {
            Some("live") => CloudPhase::Live,
            Some("hold") if show.resuming => CloudPhase::Resuming,
            Some("hold") => CloudPhase::Hold,
            Some("ending") => CloudPhase::Ending,
            _ if show.resuming => CloudPhase::Resuming,
            _ => CloudPhase::Connecting,
        }
    }

    /// At launch, ask the web for a live show (C5) when the account could
    /// own one: entitled now, or on a paid plan whose cloud block says off.
    /// The rollback switch turns the block off (lane 3 R1), but a show that
    /// was live when it flipped keeps running, and only `current` tells a
    /// relaunched desktop which one to resume or end.
    pub fn may_own_a_show(&self) -> bool {
        self.entitlement.entitled() || self.entitlement.plan.is_some()
    }

    /// The switch is on and the account is entitled.
    #[cfg(test)]
    pub fn cloud_mode_on(&self) -> bool {
        self.settings.switch_on() && self.entitlement.entitled()
    }

    pub fn status(&self) -> CloudStatus {
        let runner = self.runner.as_ref();
        CloudStatus {
            controller: self
                .show
                .as_ref()
                .and_then(|show| crate::cloud_controller::facts_for(&show.record.id)),
            live_interval: runner.and_then(|r| r.live_interval.clone()),
            provider_lifecycle: runner
                .map(|r| r.provider_lifecycle.clone())
                .unwrap_or_default(),
            on_air: runner.and_then(|r| r.on_air.as_ref()).and_then(|air| {
                Some(CloudOnAirStatus {
                    name: air.name.as_ref().map(|name| sanitize_device_name(name)),
                    kind: match air.kind.clone()? {
                        CloudDeviceKind::Unknown => CloudDeviceKind::Computer,
                        kind => kind,
                    },
                    source: match air.source.clone()? {
                        CloudAirSource::Unknown => CloudAirSource::Feed,
                        source => source,
                    },
                    waiting: air.waiting,
                    this_device: air.device_id.as_deref() == Some(&self.device.id),
                    since: air.since.clone(),
                })
            }),
            stopped_by: self.stopped_by,
            phase: self.phase(),
            entitled: self.entitlement.entitled(),
            plan: self.entitlement.plan,
            settings: CloudSettingsView {
                enabled: self.settings.switch_on(),
                hold_max_seconds: self.settings.hold_max_seconds,
                hold_max_choices: HOLD_MAX_CHOICES.to_vec(),
                hold_image_screen_id: self.settings.hold_image_screen_id.clone(),
            },
            allowance: self.entitlement.cloud.clone(),
            show: self.show.as_ref().map(|show| CloudShowSummary {
                output_profile: show.record.output_profile.clone(),
                id: show.record.id.clone(),
                node_id: show.record.node_id.clone(),
                created_at: show.record.created_at.clone(),
                expires_at: show.record.expires_at.clone(),
                resumable: show.session_id.is_none() && self.talk.is_none(),
                kind: known_show_kind(&show.record.kind),
            }),
            session_id: self.show.as_ref().and_then(|show| show.session_id.clone()),
            connected: self.connected,
            hold: runner.and_then(|runner| runner.hold.clone()),
            feeds: runner
                .map(|runner| runner.feeds.clone())
                .unwrap_or_default(),
            legs: runner
                .map(|runner| runner.legs.iter().map(runner_leg_to_runtime).collect())
                .unwrap_or_default(),
            live_seconds: runner.map(|runner| runner.live_seconds),
            fallback: self.fallback.clone(),
            end_reason: self
                .failed
                .as_ref()
                .map(|failed| failed.end_reason.clone())
                .or_else(|| self.end_reason.clone()),
            message: self
                .failed
                .as_ref()
                .map(|failed| failed.message.clone())
                .or_else(|| self.message.clone()),
            direct_fallback_available: self
                .failed
                .as_ref()
                .is_some_and(|failed| failed.direct_fallback),
            test: self.test.clone(),
            restart: self.restart.clone(),
            allowance_past: self
                .show
                .as_ref()
                .and(runner)
                .and_then(|runner| {
                    allowance_past_seconds(
                        self.entitlement.cloud.as_ref(),
                        runner.live_seconds,
                        self.allowance_live_mark.unwrap_or(runner.live_seconds),
                    )
                })
                .map(|seconds| CloudAllowancePast { seconds }),
            program: runner.and_then(|runner| runner.program),
            // At most one stream and one recording egress per orientation.
            output_health: runner
                .map(|runner| runner.output_health.iter().take(4).cloned().collect())
                .unwrap_or_default(),
            announce: (self.announce_due && self.entitlement.entitled()).then_some(true),
            room: self
                .talk
                .as_ref()
                .map(|talk| talk.status(runner.and_then(|runner| runner.room.as_ref()))),
            recording: runner
                .and_then(|runner| runner.recording.as_ref())
                .map(|recording| CloudRecordingStatus::from_runner(recording, self.recording_runs)),
            command_times: self.show.as_ref().and_then(|show| {
                self.command_times
                    .as_ref()
                    .filter(|(show_id, _)| *show_id == show.record.id)
                    .map(|(_, times)| *times)
            }),
        }
    }

    /// Plan 223 C3: the runner's legs carry `session_id` (the destinations
    /// were handed over), so a down leg's Reconnect is a real fix.
    pub fn carries_session(&self, session_id: &str) -> bool {
        self.show.as_ref().is_some_and(|show| {
            show.session_id.as_deref() == Some(session_id)
                && (show.handed_over
                    // A resumed show (C5b) never re-sends its destinations:
                    // the runner's legs are the hand-over.
                    || self
                        .runner
                        .as_ref()
                        .is_some_and(|runner| !runner.legs.is_empty()))
        })
    }

    /// Plan 223 C3: the program block as the watchdog reads it, with the
    /// hold flag its readers need. None while no runner carries this
    /// session.
    pub fn watchdog_signal(&self, session_id: &str) -> Option<crate::watchdog::CloudSignal> {
        if !self.carries_session(session_id) {
            return None;
        }
        let runner = self.runner.as_ref()?;
        let program = runner.program.unwrap_or_default();
        Some(crate::watchdog::CloudSignal {
            hold_active: runner.hold.as_ref().is_some_and(|hold| hold.active),
            audio_silent_seconds: program.audio_silent_seconds,
            black_seconds: program.black_seconds,
            frozen_seconds: program.frozen_seconds,
            av_skew_ms: program.av_skew_ms,
            feed_low_since: None,
        })
    }

    /// A test is running (C6b): its task owns a show on the web.
    pub fn test_running(&self) -> bool {
        self.test_run.is_some()
    }

    /// Tells a running test to stop, without waiting (C6b): a recording or a
    /// livestream starting needs the upload and the encoder, so the test
    /// yields. Its task kills its FFmpeg and ends its show on its own, and
    /// its result is dropped. True when a test was running.
    pub fn signal_test_cancel(&self) -> bool {
        match self.test_run.as_ref() {
            Some(cancel) => {
                let _ = cancel.send(true);
                true
            }
            None => false,
        }
    }

    /// Non-secret activation fence for this desktop's accepted room output.
    pub(crate) fn provider_output_owner(
        &self,
        session: &str,
        target: &str,
        platform: &str,
        require_live_leg: bool,
    ) -> Option<String> {
        let show = self.show.as_ref()?;
        let talk = self.talk.as_ref()?;
        let status = self.status();
        // Stable across a late first server interval observation. This is a
        // local activation fence only, never the canonical archival identity.
        let interval = talk.live_since.as_deref()?;
        let owned = show
            .destinations
            .iter()
            .any(|destination| destination.id == target && destination.platform == platform);
        let ready = !require_live_leg
            || status
                .legs
                .iter()
                .any(|leg| leg.target_id == target && leg.state == StreamTargetState::Live);
        crate::provider_output::CloudProviderOutput {
            show_id: &show.record.id,
            interval,
            connected: self.connected,
            live: talk.live,
            ending: matches!(
                self.phase(),
                CloudPhase::Ending | CloudPhase::Failed | CloudPhase::Off
            ),
            elsewhere: self.stopped_by.is_some() || self.air_names_another_device(),
        }
        .owner_token(session, owned && ready)
    }

    /// The local session feeding the show, when there is one.
    pub(crate) fn held_connected_talk(&self) -> bool {
        self.talk
            .as_ref()
            .is_some_and(|talk| talk.client == crate::cloud_talk::CloudRoomClientState::Connected)
    }

    pub(crate) fn air_names_another_device(&self) -> bool {
        self.runner
            .as_ref()
            .and_then(|runner| runner.on_air.as_ref())
            .and_then(|air| air.device_id.as_deref())
            .is_some_and(|id| id != self.device.id)
    }

    pub(crate) fn live_elsewhere(&self) -> bool {
        self.air_names_another_device()
            && self
                .runner
                .as_ref()
                .and_then(|runner| runner.on_air.as_ref())
                .is_some_and(|air| !air.waiting)
    }

    pub(crate) fn poll_as_idle(&self) -> bool {
        self.show
            .as_ref()
            .is_some_and(|show| show.session_id.is_none() && show.destinations.is_empty())
    }

    pub fn feeding_session(&self) -> Option<String> {
        self.show.as_ref().and_then(|show| show.session_id.clone())
    }

    /// A show that is live on the runner with no local feed (C5).
    pub fn resumable_show_id(&self) -> Option<String> {
        self.show
            .as_ref()
            .filter(|show| show.session_id.is_none())
            .map(|show| show.record.id.clone())
    }

    /// A session start that bound this show and then failed before it ran
    /// (FFmpeg, capture, an unrelated refusal) leaves the show without a
    /// feed: make it resumable again rather than bound to a dead session.
    /// True when anything changed.
    pub fn release_unfed_session(&mut self, active_session_id: Option<&str>) -> bool {
        let Some(show) = self.show.as_mut() else {
            return false;
        };
        match show.session_id.as_deref() {
            Some(bound) if Some(bound) != active_session_id => {
                show.session_id = None;
                show.resuming = false;
                self.pending_feed_go = false;
                self.claiming_air = false;
                true
            }
            _ => false,
        }
    }

    fn bump_generation(&mut self) -> u64 {
        self.talk_claim_seen = None;
        self.destinations_generation.invalidate();
        self.generation += 1;
        self.control_tx = None;
        self.connected = false;
        self.feed_down_since = None;
        self.lost_reported_at = None;
        self.generation
    }

    /// How long this computer's feed to the show has been down, while a
    /// session feeds it; `None` while it is up or nothing feeds the show.
    pub fn feed_down_for(&self, now: tokio::time::Instant) -> Option<Duration> {
        self.feeding_session()?;
        self.feed_down_since
            .map(|since| now.saturating_duration_since(since))
    }

    /// Plan 222 D7: when the lost report is due, given the feed clock and
    /// the last report the web kept; `None` while the feed is up.
    pub(crate) fn lost_report_due_at(&self) -> Option<tokio::time::Instant> {
        self.feeding_session()?;
        let feed_due = self.feed_down_since? + LOST_SHOW_FEED_DOWN;
        Some(match self.lost_reported_at {
            Some(reported) => feed_due.max(reported + LOST_SHOW_REPORT_COOLDOWN),
            None => feed_due,
        })
    }

    pub(crate) fn clear_show(&mut self, end_reason: Option<String>) {
        self.pending_feed_go = false;
        self.claiming_air = false;
        self.show = None;
        self.talk = None;
        self.runner = None;
        self.allowance_live_mark = None;
        self.restart = None;
        self.ending = false;
        self.end_reason = end_reason;
        self.bump_generation();
    }

    /// The show this desktop remembers holding (lane 3 F2).
    #[cfg(test)]
    pub fn remembered_show(&self) -> Option<&str> {
        self.remembered_show.as_deref()
    }

    /// The web said there is no open show: nothing is left to remember.
    fn forget_remembered_show(&mut self) {
        self.remembered_show = None;
    }

    /// The show left this runtime without the web confirming its end (a
    /// hand-over that failed with the web unreachable): keep remembering it,
    /// so the next launch or Go Live asks the web again.
    pub(crate) fn keep_remembering(&mut self, show_id: &str) {
        self.show_seen = None;
        self.remembered_show = Some(show_id.to_string());
        // The next successful entitlement refresh asks the web again (L4).
        self.launch_checked = false;
    }

    /// A late failed-open cleanup cannot forget a newer or recovered show.
    pub(crate) fn forget_failed_open_if_remembered(&mut self, show_id: &str) {
        if self.show.is_none() && self.remembered_show.as_deref() == Some(show_id) {
            self.forget_remembered_show();
        }
    }

    /// Follows the show into `remembered_show` (a new show is remembered,
    /// one that left is forgotten) and returns the value to persist when it
    /// changed since the last call. A launch that has not found its show yet
    /// changes nothing, so the remembered show survives until the web
    /// answers.
    fn take_remembered_change(&mut self) -> Option<Option<String>> {
        let current = self.show.as_ref().map(|show| show.record.id.clone());
        if current != self.show_seen {
            self.show_seen = current.clone();
            self.remembered_show = current;
        }
        if self.remembered_show == self.remembered_persisted {
            return None;
        }
        self.remembered_persisted = self.remembered_show.clone();
        Some(self.remembered_show.clone())
    }
}

/// C5 at launch (lane 3 F2): ask the web for a live show whenever the user
/// is signed in and either could own a show (`may_own_a_show`: entitled, or
/// on a paid plan whose cloud block says off), has a plan with cloud hours,
/// or this desktop remembers a show, whatever the cloud switch, the rollout
/// switch or the cohort say. A show started before a rollback (or before the
/// plan or the cohort changed) is still live on its node, and only `current`
/// finds it. A Basic account that never held a show is never asked.
pub fn launch_check_due(runtime: &CloudShowRuntime, signed_in: bool) -> bool {
    signed_in
        && !runtime.launch_checked
        && (runtime.may_own_a_show()
            || runtime.entitlement.has_cloud_plan()
            || runtime.remembered_show.is_some())
}

/// Plan 222 D7: the session's own FFmpeg monitor reports its cloud feed leg
/// down (reconnecting or failed) or up again. Only the session feeding the
/// show moves the clock; a repeat while down keeps the first instant.
pub fn note_feed_leg(slot: &CloudShowSlot, session_id: &str, down: bool) {
    let mut runtime = lock(slot);
    if runtime.feeding_session().as_deref() != Some(session_id) {
        return;
    }
    if down {
        if runtime.feed_down_since.is_none() {
            runtime.feed_down_since = Some(tokio::time::Instant::now());
        }
    } else {
        runtime.feed_down_since = None;
        runtime.lost_reported_at = None;
    }
}

/// Hands a session id and the runner's legs to the session's leg model.
pub type CloudLegsHook = Arc<dyn Fn(&str, Vec<StreamTargetRuntime>) + Send + Sync>;

/// Persists the remembered show's id (`None`: nothing to remember).
pub type CloudRememberHook = Arc<dyn Fn(Option<String>) + Send + Sync>;

#[derive(Debug)]
pub enum CloudStopFailure {
    NoActiveSession,
    Failed(String),
}

pub type CloudStopHook = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = std::result::Result<(), CloudStopFailure>> + Send>>
        + Send
        + Sync,
>;

/// How the socket task reaches the app without owning `AppState`: emit the
/// whole state, hand the runner's legs to the session's leg model, and keep
/// the remembered show across launches.
#[derive(Clone)]
pub struct CloudHooks {
    pub emit: Arc<dyn Fn(CloudStatus) + Send + Sync>,
    pub legs: CloudLegsHook,
    pub remember: CloudRememberHook,
    /// Plan 224 D6: the camera lent to the room and taken back.
    pub camera: CloudCameraHook,
    /// Plan 224: `cloud.room.requests`, one per new "wants to join".
    pub request: CloudRequestHook,
    /// Plan 234 T3: `cloud.room.overlay`, an overlay for the host's
    /// renderer to send to the room. Web control only.
    pub overlay: CloudOverlayHook,
    pub stop: CloudStopHook,
}

impl CloudHooks {
    pub(crate) fn emit_from(&self, slot: &CloudShowSlot) {
        let (status, remembered) = {
            let mut runtime = lock(slot);
            let remembered = runtime.take_remembered_change();
            (runtime.status(), remembered)
        };
        if let Some(remembered) = remembered {
            (self.remember)(remembered);
        }
        (self.emit)(status);
    }
}

// --- Go Live decision (D11, D18) ---------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoLiveDecision {
    /// Stream directly as today, silently: the user switched the cloud off,
    /// or the account has no cloud right now (Basic, signed out, the rollout
    /// switch off, outside the cohort). Nothing was expected, so nothing is
    /// explained: a Basic user's Go Live never mentions the cloud. The web's
    /// kill switch (`VIDEORC_CLOUD_DISABLED`) lands here too once a
    /// capabilities refresh has carried `enabled: false`; before that
    /// refresh the create answers `cloud-disabled` and Go Live says so once
    /// (plan 222 O1's drill names both).
    DirectByChoice,
    /// Stream directly and say why once: the account expected the cloud.
    DirectWithReason(CloudFallbackReason),
    /// Create a show, or resume the one that is live.
    Cloud,
}

pub fn decide_go_live(runtime: &CloudShowRuntime, signed_in: bool) -> GoLiveDecision {
    if !runtime.settings.switch_on() || !signed_in || !runtime.entitlement.entitled() {
        return GoLiveDecision::DirectByChoice;
    }
    if runtime.entitlement.seconds_remaining() < MIN_SECONDS_LEFT_TO_START {
        return GoLiveDecision::DirectWithReason(CloudFallbackReason::CloudHoursUsedUp);
    }
    GoLiveDecision::Cloud
}

/// Plan 222 D5: the first nodes re-encode on CPU and carry up to 1080p60.
/// Pixels, not a side: a vertical 1080x1920 is 1080p and goes through.
pub fn output_above_cloud_limit(output: &ShowOutputSpec) -> bool {
    output.width.saturating_mul(output.height) > CLOUD_MAX_OUTPUT_PIXELS
        || output.fps > CLOUD_MAX_OUTPUT_FPS
}

// --- The session seam (C3 calls these) ---------------------------------------

/// Clears `launch_check_in_flight` when the launch check ends, however it
/// ends.
struct LaunchCheckInFlight(CloudShowSlot);

impl Drop for LaunchCheckInFlight {
    fn drop(&mut self) {
        lock(&self.0).launch_check_in_flight = false;
    }
}

/// What `recording.rs` needs to swap the targets: the show and its ingest.
#[derive(Debug, Clone)]
pub struct SessionHandover {
    pub show_id: String,
    pub ingest: Vec<ShowIngest>,
}

/// Everything a session start needs from the cloud, with the web and the
/// socket behind traits so the state machine runs against fakes.
pub struct CloudShowContext<W: CloudWebApi, C: ControlConnector> {
    pub slot: CloudShowSlot,
    pub hooks: CloudHooks,
    pub web: Arc<W>,
    pub connector: Arc<C>,
}

impl<W: CloudWebApi, C: ControlConnector> Clone for CloudShowContext<W, C> {
    fn clone(&self) -> Self {
        Self {
            slot: self.slot.clone(),
            hooks: self.hooks.clone(),
            web: self.web.clone(),
            connector: self.connector.clone(),
        }
    }
}

pub(crate) enum HelloFailure {
    BadToken,
    NoSuchShow,
    Transport(String),
}

async fn connect_and_hello<C: ControlConnector>(
    connector: &C,
    control: &ShowControl,
) -> std::result::Result<(C::Transport, RunnerState), HelloFailure> {
    let mut transport = connector
        .connect(&control.url)
        .await
        .map_err(|error| HelloFailure::Transport(format!("{error:#}")))?;
    transport
        .send(hello_frame(&control.token))
        .await
        .map_err(|error| HelloFailure::Transport(format!("{error:#}")))?;
    let first = tokio::time::timeout(WELCOME_TIMEOUT, transport.recv()).await;
    match first {
        Ok(Some(ControlFrameIn::Text(text))) => match serde_json::from_str::<RunnerFrame>(&text) {
            Ok(RunnerFrame::Welcome { state }) => Ok((transport, state)),
            Ok(_) => Err(HelloFailure::Transport(
                "the node answered hello with something other than welcome".to_string(),
            )),
            Err(error) => Err(HelloFailure::Transport(format!(
                "the node's welcome did not parse: {error}"
            ))),
        },
        Ok(Some(ControlFrameIn::Closed {
            code: Some(CLOSE_CODE_BAD_TOKEN),
        })) => Err(HelloFailure::BadToken),
        Ok(Some(ControlFrameIn::Closed {
            code: Some(CLOSE_CODE_NO_SUCH_SHOW),
        })) => Err(HelloFailure::NoSuchShow),
        Ok(Some(ControlFrameIn::Closed { code })) => Err(HelloFailure::Transport(format!(
            "the node closed the control socket ({})",
            code.map(|code| code.to_string())
                .unwrap_or_else(|| "no code".to_string())
        ))),
        Ok(None) => Err(HelloFailure::Transport(
            "the control socket closed before welcome".to_string(),
        )),
        Err(_) => Err(HelloFailure::Transport(
            "the node did not answer hello in time".to_string(),
        )),
    }
}

// --- The control transport (plan 234 D2, C1) ---------------------------------
//
// One type between a show and whoever holds it, with one kind per way of
// reaching them. A show does four things with it: connect or resume
// (`CloudShowContext::open_control`), send an intent and get its answer
// (`ControlHandle::intent`), receive states (`ControlLoop::run`, or
// `ControlLink::next_state` on a transport no loop owns), and close
// (`ControlLink::close`). The node socket is the first kind; web control
// (C2, `cloud_control_web.rs`) is the second.

/// A show's control transport, connected: past its first state.
pub(crate) enum ControlLink<T: ControlTransport, W: CloudWebApi> {
    /// The node's control socket, past `hello` and `welcome` (plan 184).
    Node(T),
    /// Web control, past its first state poll (plan 234).
    Web(Box<WebControl<W>>),
}

impl<T: ControlTransport, W: CloudWebApi> ControlLink<T, W> {
    /// Where the slot sends this transport's intents. `tx` feeds the task
    /// that runs the transport; on web control nothing is sent on it, and
    /// the handle only keeps it open.
    fn handle(&self, tx: mpsc::UnboundedSender<ControlRequest>) -> ControlHandle {
        match self {
            Self::Node(_) => ControlHandle::Node(tx),
            Self::Web(web) => ControlHandle::Web(web.intents(tx)),
        }
    }

    /// The show's ingest from whoever holds the show, for a resume after a
    /// relaunch. States that arrive first replace `latest`.
    async fn fetch_ingest(
        &mut self,
        latest: &mut RunnerState,
    ) -> std::result::Result<Vec<ShowIngest>, String> {
        match self {
            Self::Node(transport) => fetch_ingest_over(transport, latest).await,
            // `GET current` replaces `ingest.get`: it lists the ingest from
            // LiveKit on every call, and a call it could not make leaves
            // nothing else to ask.
            Self::Web(_) => Err("videorc.com did not list the show's ingest".to_string()),
        }
    }

    /// The next state on a transport no loop owns (the test show's), or why
    /// there is none. Whatever else the transport carries is dropped.
    async fn next_state(&mut self) -> std::result::Result<RunnerState, String> {
        match self {
            Self::Node(transport) => loop {
                match transport.recv().await {
                    None | Some(ControlFrameIn::Closed { .. }) => {
                        return Err("the control socket closed".to_string());
                    }
                    Some(ControlFrameIn::Text(text)) => {
                        if let Ok(RunnerFrame::State { state } | RunnerFrame::Welcome { state }) =
                            serde_json::from_str::<RunnerFrame>(&text)
                        {
                            return Ok(state);
                        }
                    }
                }
            },
            Self::Web(web) => web.next_state().await,
        }
    }

    /// Whether `ping` keeps this transport alive. Web control has nothing
    /// to keep open: each poll is its own request.
    fn pings(&self) -> bool {
        matches!(self, Self::Node(_))
    }

    /// The keep-alive of a transport no loop owns.
    async fn ping(&mut self) {
        match self {
            Self::Node(transport) => {
                let _ = transport.send(json!({ "t": "ping" })).await;
            }
            Self::Web(_) => {}
        }
    }

    /// Ends the show on a transport no loop owns, and waits for the answer.
    async fn end_show(&mut self) {
        match self {
            Self::Node(transport) => {
                let id = new_intent_id();
                if transport.send(intent_frame(&id, "show.end")).await.is_ok() {
                    let _ = await_ack(transport, &id, END_ACK_TIMEOUT).await;
                }
            }
            // `POST …/end` is the caller's, on either transport.
            Self::Web(_) => {}
        }
    }

    pub(crate) async fn close(&mut self) {
        match self {
            Self::Node(transport) => transport.close().await,
            // Nothing is held open between polls.
            Self::Web(_) => {}
        }
    }
}

/// A show's control transport as the slot holds it: where its intents go.
#[derive(Clone)]
pub(crate) enum ControlHandle {
    /// To the socket's task, which writes the frame and delivers the
    /// runner's ack.
    Node(mpsc::UnboundedSender<ControlRequest>),
    /// Web control: the intent is its own HTTPS call, and the route's
    /// answer is its ack.
    Web(WebIntents),
}

impl ControlHandle {
    /// Send an intent and wait for its answer. `id` and `timeout` are the
    /// socket's: an ack is matched by id and waited for that long. On web
    /// control the request's own timeout bounds the call (a route may wait
    /// on LiveKit longer than a runner takes to ack).
    pub(crate) async fn intent(&self, frame: Value, id: String, timeout: Duration) -> AckResult {
        match self {
            Self::Node(tx) => send_intent(tx, frame, id, timeout).await,
            Self::Web(intents) => intents.send(frame).await,
        }
    }

    /// Test support: both handles lead to the same transport.
    #[cfg(test)]
    pub(crate) fn same_channel(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Node(tx), Self::Node(other)) => tx.same_channel(other),
            (Self::Web(intents), Self::Web(other)) => intents.same(other),
            _ => false,
        }
    }
}

impl<W: CloudWebApi, C: ControlConnector> CloudShowContext<W, C> {
    pub(crate) async fn device(&self) -> CloudDevice {
        let (mut device, name) = {
            let runtime = lock(&self.slot);
            (runtime.device.clone(), runtime.device_name.clone())
        };
        if let Some(name) = name {
            device.name = name
                .get_or_init(|| async {
                    tokio::task::spawn_blocking(resolve_device_name)
                        .await
                        .unwrap_or_else(|_| "This computer".into())
                })
                .await
                .clone();
        }
        device
    }

    pub(crate) async fn request_device(&self) -> Option<CloudDevice> {
        if lock(&self.slot).device.id.is_empty() {
            return None;
        }
        Some(self.device().await)
    }

    pub(crate) fn destination_frame(&self, frame: Value) -> Value {
        let runtime = lock(&self.slot);
        if runtime
            .show
            .as_ref()
            .is_some_and(|show| show.control.transport_kind() == ControlKind::Web)
        {
            runtime.destinations_generation.stamp(frame)
        } else {
            frame
        }
    }

    /// Connect or resume: the show's control transport and its first state.
    /// `control` is the create's or `current`'s block, and its kind picks
    /// the transport. The node socket needs neither the bearer nor the show
    /// id (its token names the show); web control is nothing else.
    pub(crate) async fn open_control(
        &self,
        bearer: &str,
        show_id: &str,
        control: &ShowControl,
    ) -> std::result::Result<(ControlLink<C::Transport, W>, RunnerState), HelloFailure> {
        match control.transport_kind() {
            ControlKind::Node => {
                let (transport, welcome) =
                    connect_and_hello(self.connector.as_ref(), control).await?;
                Ok((ControlLink::Node(transport), welcome))
            }
            ControlKind::Web => {
                let destinations = lock(&self.slot).destinations_generation.clone();
                let (web, first) = WebControl::open(
                    self.web.clone(),
                    bearer,
                    show_id,
                    destinations,
                    self.slot.clone(),
                )
                .await?;
                Ok((ControlLink::Web(Box::new(web)), first))
            }
            ControlKind::Unknown => Err(HelloFailure::Transport(
                "Videorc Cloud named a control transport this version of Videorc does not know"
                    .to_string(),
            )),
        }
    }
}

/// Install a connected transport as the show's control channel and run its
/// loop on its own task. Returns the handle its intents go to.
pub(crate) fn install_control_loop<W: CloudWebApi, C: ControlConnector>(
    context: &CloudShowContext<W, C>,
    bearer: String,
    control: ShowControl,
    show_id: String,
    transport: ControlLink<C::Transport, W>,
    welcome: RunnerState,
) -> ControlHandle {
    match install_control_loop_inner(context, bearer, control, show_id, transport, welcome, None) {
        Ok(tx) => tx,
        Err(_) => unreachable!("an unguarded install is never refused"),
    }
}

/// The launch check's install (plan 222 review L1): a Resume or Go Live
/// that bound the show while the check's connect was in flight installed
/// its own socket, and this one must not displace it. Under the one lock,
/// the install happens only while the slot's generation is still
/// `generation` and no session feeds the show; otherwise the transport
/// comes back for the caller to close.
fn install_control_loop_unless_claimed<W: CloudWebApi, C: ControlConnector>(
    context: &CloudShowContext<W, C>,
    bearer: String,
    control: ShowControl,
    show_id: String,
    transport: ControlLink<C::Transport, W>,
    welcome: RunnerState,
    generation: u64,
) -> std::result::Result<ControlHandle, ControlLink<C::Transport, W>> {
    install_control_loop_inner(
        context,
        bearer,
        control,
        show_id,
        transport,
        welcome,
        Some(InstallOnlyWhile::Unclaimed(generation)),
    )
}

/// When a guarded install may still happen, checked under the one lock.
enum InstallOnlyWhile {
    /// The launch check's (L1): the slot's generation is still this one and
    /// no session feeds the show.
    Unclaimed(u64),
    /// Plan 234: the slot's generation is still this one and the show still
    /// has no control. A show on web control that a session feeds, whose
    /// poll stopped at a refused sign-in, gets its poll back this way.
    Uncontrolled(u64),
}

fn install_control_loop_inner<W: CloudWebApi, C: ControlConnector>(
    context: &CloudShowContext<W, C>,
    bearer: String,
    control: ShowControl,
    show_id: String,
    transport: ControlLink<C::Transport, W>,
    welcome: RunnerState,
    only_while: Option<InstallOnlyWhile>,
) -> std::result::Result<ControlHandle, ControlLink<C::Transport, W>> {
    let (tx, rx) = mpsc::unbounded_channel();
    let tx = transport.handle(tx);
    let generation = {
        let mut runtime = lock(&context.slot);
        let claimed = match only_while {
            None => false,
            Some(InstallOnlyWhile::Unclaimed(expected)) => {
                runtime.generation != expected
                    || runtime
                        .show
                        .as_ref()
                        .is_none_or(|show| show.record.id != show_id || show.session_id.is_some())
            }
            Some(InstallOnlyWhile::Uncontrolled(expected)) => {
                runtime.generation != expected
                    || runtime.control_tx.is_some()
                    || runtime
                        .show
                        .as_ref()
                        .is_none_or(|show| show.record.id != show_id)
            }
        };
        if claimed {
            return Err(transport);
        }
        let generation = runtime.bump_generation();
        runtime.control_tx = Some(tx.clone());
        runtime.connected = true;
        runtime.set_runner(welcome);
        generation
    };
    let task = ControlLoop {
        context: context.clone(),
        bearer,
        control,
        show_id,
        generation,
        restart_seen_on_socket: false,
        resend: None,
        resend_hold_image: None,
        // The hand-over that installs this socket sends the image itself.
        hold_image_sent_on_socket: true,
        resend_stage: false,
    };
    tokio::spawn(task.run(transport, rx));
    Ok(tx)
}

pub(crate) struct ControlLoop<W: CloudWebApi, C: ControlConnector> {
    pub(crate) context: CloudShowContext<W, C>,
    pub(crate) bearer: String,
    control: ShowControl,
    pub(crate) show_id: String,
    pub(crate) generation: u64,
    /// A runner restart was already handled on this socket: re-send once.
    pub(crate) restart_seen_on_socket: bool,
    /// Destinations to send again on the current socket (a runner restart).
    pub(crate) resend: Option<(Vec<HandoverDestination>, u64)>,
    /// The hold image to send again on the current socket (a runner restart).
    resend_hold_image: Option<String>,
    /// The hold image went (or was queued) on this socket: at most once each.
    hold_image_sent_on_socket: bool,
    /// Plan 224: the runner reports no `stage.set` while this desktop holds
    /// a stage (a restart): send it again, once per socket.
    pub(crate) resend_stage: bool,
}

/// A runner that restarted mid-show (plan 184 "When things break"). The
/// agent restarts a crashed runner and hands it the destinations it last
/// relayed, but they live in memory only: after an agent restart too, the
/// runner has none. The runner says so (`destinationsSet`, `restarts`); an
/// older runner only shows it as a state without legs. Pure, so the decision
/// is a test.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RunnerRestart {
    /// The runner has no destinations: send these again; the legs reconnect.
    Resend(Vec<HandoverDestination>),
    /// The node gave the runner its destinations back by itself.
    Recovered,
    /// The runner has none and this computer holds no keys for the show (it
    /// was resumed after a relaunch, C5b): dark until a new Go Live, unless
    /// the node still gives them back.
    CannotResend,
}

fn detect_runner_restart(
    show: &ActiveShow,
    previous: Option<&RunnerState>,
    state: &RunnerState,
) -> Option<RunnerRestart> {
    if state.phase == "ended" {
        return None;
    }
    let previous_legs = previous.map(|runner| runner.legs.as_slice()).unwrap_or(&[]);
    let lost = match state.destinations_set {
        Some(set) => !set,
        None => state.legs.is_empty(),
    };
    let restarted = match (previous.and_then(|runner| runner.restarts), state.restarts) {
        (Some(before), Some(now)) => now > before,
        _ => false,
    } || (state.destinations_set.is_none()
        && state.legs.is_empty()
        && !previous_legs.is_empty());
    if lost && show.handed_over && !show.destinations.is_empty() {
        return Some(RunnerRestart::Resend(show.destinations.clone()));
    }
    if !restarted {
        return None;
    }
    Some(if lost {
        RunnerRestart::CannotResend
    } else {
        RunnerRestart::Recovered
    })
}

/// The rows the session shows after a restart; `None` keeps the runner's own.
fn restart_leg_rows(
    restart: &RunnerRestart,
    previous_legs: &[RunnerLeg],
) -> Option<Vec<StreamTargetRuntime>> {
    Some(match restart {
        RunnerRestart::Resend(destinations) => destinations
            .iter()
            .map(|destination| StreamTargetRuntime {
                target_id: destination.id.clone(),
                platform: parse_platform(&destination.platform),
                label: destination.label.clone(),
                state: StreamTargetState::Reconnecting,
                message: Some("Videorc Cloud restarted your show.".to_string()),
                redacted_url: None,
                uplink_overflows: None,
                uplink_overflow_at: None,
            })
            .collect(),
        RunnerRestart::CannotResend => previous_legs
            .iter()
            .map(|leg| StreamTargetRuntime {
                state: StreamTargetState::Failed,
                message: Some(
                    "Videorc Cloud restarted your show. Stop, then go live again to reconnect."
                        .to_string(),
                ),
                ..runner_leg_to_runtime(leg)
            })
            .collect(),
        RunnerRestart::Recovered => return None,
    })
}

/// The session's rows for a show the runner ended (L5): every leg it last
/// reported, Stopped, with the end named in plain words.
/// A host End observed by the poll came from the website only when this
/// computer did not already request it. Other end causes keep their words.
fn external_talk_end_reason(
    reason: Option<String>,
    talk: bool,
    ending_here: bool,
) -> Option<String> {
    if talk && !ending_here && reason.as_deref() == Some("host-ended") {
        Some("ended-elsewhere".to_string())
    } else {
        reason
    }
}

fn stopped_leg_rows(legs: &[RunnerLeg], end_reason: Option<&str>) -> Vec<StreamTargetRuntime> {
    let message = match end_reason {
        Some("hold-limit") => "Videorc Cloud ended the show: the hold ran past its limit.",
        Some("max-show") => "Videorc Cloud ended the show: a show runs 12 hours at most.",
        Some("no-feed") => "Videorc Cloud ended the show: no feed arrived.",
        _ => "Videorc Cloud ended the show.",
    };
    legs.iter()
        .map(|leg| StreamTargetRuntime {
            state: StreamTargetState::Stopped,
            message: Some(message.to_string()),
            ..runner_leg_to_runtime(leg)
        })
        .collect()
}

pub(crate) enum LoopExit {
    /// A newer owner took the show over.
    Superseded,
    /// Web control (plan 234): videorc.com refused this computer's sign-in.
    /// Polling stops and the show stays held; the next sign-in's launch
    /// check finds it again.
    SignedOut,
    /// The show is over, with the runner's or the web's reason.
    Ended(Option<String>),
    /// The web confirmed the show gone while the socket was down.
    Gone,
    /// Plan 222 D7: this computer reported the show lost and the web ended
    /// it (`node-unreachable` when the node did not answer).
    Lost(String),
}

/// What one reconnect round produced: a connect attempt's answer, or the
/// lost report coming due while the attempt was still in flight.
enum ReconnectRound<T> {
    /// Boxed: the runner's state carries the program block now (plan 223).
    Attempt(Box<std::result::Result<(T, RunnerState), HelloFailure>>),
    LostDue,
}

/// Sleeps until `deadline`; never wakes without one.
pub(crate) async fn until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending::<()>().await,
    }
}

impl<W: CloudWebApi, C: ControlConnector> ControlLoop<W, C> {
    pub(crate) fn current(&self) -> bool {
        lock(&self.context.slot).generation == self.generation
    }

    async fn run(
        mut self,
        transport: ControlLink<C::Transport, W>,
        mut rx: mpsc::UnboundedReceiver<ControlRequest>,
    ) {
        let exit = match transport {
            ControlLink::Node(socket) => self.run_node(socket, &mut rx).await,
            ControlLink::Web(web) => self.run_web(*web, &mut rx).await,
        };
        self.finish(exit).await;
    }

    /// The node socket until the show leaves it: read and relay, and
    /// reconnect whenever it drops.
    async fn run_node(
        &mut self,
        mut transport: C::Transport,
        rx: &mut mpsc::UnboundedReceiver<ControlRequest>,
    ) -> LoopExit {
        let mut pending: HashMap<String, AckSender> = HashMap::new();
        let exit = loop {
            match self.run_socket(&mut transport, rx, &mut pending).await {
                Ok(exit) => break exit,
                Err(()) => {
                    // The socket dropped. Fail every waiting intent, show
                    // Connecting, then reconnect with backoff; the runner
                    // keeps the show, and only the web may say it is gone.
                    for (_, waiter) in pending.drain() {
                        let _ = waiter.send(Err(SOCKET_DROPPED.to_string()));
                    }
                    if !self.current() {
                        break LoopExit::Superseded;
                    }
                    {
                        let mut runtime = lock(&self.context.slot);
                        runtime.connected = false;
                    }
                    self.context.hooks.emit_from(&self.context.slot);
                    match self.reconnect().await {
                        Ok(reconnected) => transport = reconnected,
                        Err(exit) => break exit,
                    }
                }
            }
        };
        let _ = transport.close().await;
        exit
    }

    /// What the loop's exit means for the slot, whatever the transport.
    async fn finish(&self, exit: LoopExit) {
        match exit {
            LoopExit::Superseded => {}
            LoopExit::SignedOut => {
                let held = {
                    let mut runtime = lock(&self.context.slot);
                    let held = runtime.generation == self.generation;
                    if held {
                        // The show stays: only its control is gone, and the
                        // next sign-in owes a launch check (L4).
                        runtime.control_tx = None;
                        runtime.connected = false;
                        runtime.launch_checked = false;
                    }
                    held
                };
                if held {
                    tracing::warn!(
                        show = %self.show_id,
                        "videorc.com refused this computer's sign-in; the Videorc Cloud show stays held until the next sign-in"
                    );
                    self.context.hooks.emit_from(&self.context.slot);
                }
            }
            LoopExit::Ended(reason) => {
                if self.current() {
                    let reason = {
                        let runtime = lock(&self.context.slot);
                        external_talk_end_reason(reason, runtime.talk.is_some(), runtime.ending)
                    };
                    self.context.forget_talk_show().await;
                    // Plan 222 review L5: the rows the runner last reported
                    // go Stopped before the show (their source) is
                    // forgotten, so the session's list stops saying Live.
                    let stopped = {
                        let runtime = lock(&self.context.slot);
                        runtime.feeding_session().and_then(|session| {
                            let legs = runtime
                                .runner
                                .as_ref()
                                .map(|runner| runner.legs.as_slice())
                                .unwrap_or_default();
                            (!legs.is_empty())
                                .then(|| (session, stopped_leg_rows(legs, reason.as_deref())))
                        })
                    };
                    if let Some((session, rows)) = stopped {
                        (self.context.hooks.legs)(&session, rows);
                    }
                    lock(&self.context.slot).clear_show(reason);
                    self.context.hooks.emit_from(&self.context.slot);
                }
            }
            LoopExit::Gone => {
                if self.current() {
                    self.context.forget_talk_show().await;
                    self.mark_gone("show-gone", "Videorc Cloud no longer has this show.");
                }
            }
            LoopExit::Lost(end_reason) => {
                if self.current() {
                    self.context.forget_talk_show().await;
                    let message = if end_reason == "node-unreachable" {
                        "Videorc Cloud lost your show: its server stopped answering."
                    } else {
                        "Videorc Cloud no longer has this show."
                    };
                    self.mark_gone(&end_reason, message);
                }
            }
        }
    }

    /// Read frames and relay requests until the socket drops (`Err`) or the
    /// show ends (`Ok`).
    async fn run_socket(
        &mut self,
        transport: &mut C::Transport,
        rx: &mut mpsc::UnboundedReceiver<ControlRequest>,
        pending: &mut HashMap<String, AckSender>,
    ) -> std::result::Result<LoopExit, ()> {
        let mut ping = tokio::time::interval(PING_INTERVAL);
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ping.tick().await;
        loop {
            if !self.current() {
                return Ok(LoopExit::Superseded);
            }
            if let Some((destinations, _generation)) = self.resend.take() {
                self.send_destinations_again(transport, pending, &destinations)
                    .await?;
            }
            // After the destinations, best effort: the runner acks it, and a
            // refusal leaves the default card, as at the hand-over.
            if let Some(png) = self.resend_hold_image.take() {
                let id = new_intent_id();
                transport
                    .send(json!({ "t": "intent", "id": id, "kind": "hold.image.set", "pngBase64": png }))
                    .await
                    .map_err(|_| ())?;
            }
            // Plan 224: the stage again after a runner restart, written to the
            // socket like the hold image: this loop delivers the acks, so it
            // never waits for one. The runner's `stageSet` says it landed.
            if self.resend_stage {
                self.resend_stage = false;
                let stage = lock(&self.context.slot)
                    .talk
                    .as_ref()
                    .map(|talk| talk.stage.clone());
                if let Some(stage) = stage {
                    let id = new_intent_id();
                    transport.send(stage.frame(&id)).await.map_err(|_| ())?;
                }
            }
            tokio::select! {
                frame = transport.recv() => {
                    match frame {
                        None | Some(ControlFrameIn::Closed { .. }) => return Err(()),
                        Some(ControlFrameIn::Text(text)) => {
                            if let Some(exit) = self.handle_frame(&text, pending) {
                                return Ok(exit);
                            }
                        }
                    }
                }
                request = rx.recv() => {
                    let Some(request) = request else {
                        return Ok(LoopExit::Superseded);
                    };
                    if let Some((id, waiter)) = request.ack {
                        pending.insert(id, waiter);
                    }
                    if transport.send(request.frame).await.is_err() {
                        return Err(());
                    }
                }
                _ = ping.tick() => {
                    if transport.send(json!({ "t": "ping" })).await.is_err() {
                        return Err(());
                    }
                }
            }
        }
    }

    fn handle_frame(
        &mut self,
        text: &str,
        pending: &mut HashMap<String, AckSender>,
    ) -> Option<LoopExit> {
        let frame = match serde_json::from_str::<RunnerFrame>(text) {
            Ok(frame) => frame,
            Err(error) => {
                tracing::debug!("Videorc Cloud control frame did not parse: {error}");
                return None;
            }
        };
        match frame {
            RunnerFrame::State { state } | RunnerFrame::Welcome { state } => {
                if state.phase == "ended" {
                    return Some(LoopExit::Ended(state.end_reason.clone()));
                }
                self.absorb_state(state);
                None
            }
            RunnerFrame::Ack {
                id,
                ok,
                error,
                result,
            } => {
                if let Some(waiter) = pending.remove(&id) {
                    let _ = waiter.send(if ok {
                        Ok(result)
                    } else {
                        Err(error.unwrap_or_else(|| "the runner refused the intent".to_string()))
                    });
                }
                None
            }
            RunnerFrame::Pong | RunnerFrame::Unknown => None,
        }
    }

    /// A runner state into the slot and the session's legs. A runner that
    /// lists no legs after the hand-over restarted and lost its destinations
    /// (plan 184 "When things break"): once per socket, the rows go to
    /// Reconnecting and the destinations go again, or, with no keys on this
    /// computer, the rows say so.
    fn absorb_state(&mut self, state: RunnerState) {
        self.absorb_state_if(state, || true);
    }

    /// `absorb_state`, unless `fresh` says the state is not the show's any
    /// more. Asked under the slot's lock, the one `handed_over` is set
    /// under, so a state and a hand-over are never read in two orders (web
    /// control, where a state and an intent's answer are two requests).
    /// False when the state was dropped.
    pub(crate) fn absorb_state_if(
        &mut self,
        state: RunnerState,
        fresh: impl FnOnce() -> bool,
    ) -> bool {
        let (session, legs, taken_over, reclaim_host) = {
            let mut runtime = lock(&self.context.slot);
            if !fresh() {
                return false;
            }
            let taken_over = !runtime.claiming_air
                && runtime.stopped_by.is_none()
                && runtime.show.as_ref().is_some_and(|show| {
                    show.control.transport_kind() == ControlKind::Web && show.session_id.is_some()
                })
                && state
                    .on_air
                    .as_ref()
                    .and_then(|air| air.device_id.as_deref())
                    .is_some_and(|id| id != runtime.device.id);
            if taken_over {
                runtime.stopped_by = Some(CloudStoppedBy::TakenOver);
                runtime.feed_down_since = None;
                runtime.failed = None;
                runtime.destinations_generation.stop();
                self.resend = None;
                self.resend_stage = false;
                self.resend_hold_image = None;
            }
            if state.phase == "live"
                && let Some(show) = runtime.show.as_mut()
            {
                show.resuming = false;
            }
            let previous = runtime.runner.take();
            let previous_legs = previous
                .as_ref()
                .map(|runner| runner.legs.clone())
                .unwrap_or_default();
            let restart = if self.restart_seen_on_socket || runtime.stopped_by.is_some() {
                None
            } else {
                runtime
                    .show
                    .as_ref()
                    .and_then(|show| detect_runner_restart(show, previous.as_ref(), &state))
            };
            let session = runtime.feeding_session();
            let mut legs: Vec<StreamTargetRuntime> =
                state.legs.iter().map(runner_leg_to_runtime).collect();
            // Legs back after a restart: the platforms are reconnecting.
            if !state.legs.is_empty()
                && let Some(open) = runtime.restart.as_mut()
            {
                open.destinations_resent = true;
            }
            let mut restarted = false;
            if let Some(restart) = restart {
                self.restart_seen_on_socket = true;
                if let Some(rows) = restart_leg_rows(&restart, &previous_legs) {
                    legs = rows;
                }
                let destinations_resent = !matches!(restart, RunnerRestart::CannotResend);
                tracing::warn!(
                    show = %self.show_id,
                    destinations_resent,
                    "Videorc Cloud restarted the show"
                );
                // One restart until the legs come back: a socket that drops
                // before the ack sends again, under the same notice.
                let at = match &runtime.restart {
                    Some(open) if previous_legs.is_empty() => open.at.clone(),
                    _ => now_rfc3339(),
                };
                runtime.restart = Some(CloudRestart {
                    at,
                    destinations_resent,
                });
                if let RunnerRestart::Resend(destinations) = restart {
                    self.resend = Some((destinations, runtime.destinations_generation.current()));
                }
                restarted = true;
            }
            // A restarted runner draws its default card until it gets the
            // image again; the agent hands it back (`holdImageSet`), and when
            // it could not (it restarted too) this computer sends its own.
            if runtime.stopped_by.is_none()
                && ((restarted && state.hold_image_set != Some(true))
                    || state.hold_image_set == Some(false))
                && !self.hold_image_sent_on_socket
                && let Some(png) = runtime
                    .show
                    .as_ref()
                    .and_then(|show| show.hold_image_png_base64.clone())
            {
                self.resend_hold_image = Some(png);
                self.hold_image_sent_on_socket = true;
            }
            // Plan 224: a restarted runner shows the host alone on Solo
            // until it gets the stage again (`stageSet: false`). A stage
            // this desktop never sent is that default already.
            let stage_lost = runtime.stopped_by.is_none()
                && runtime.talk.as_ref().is_some_and(|talk| {
                    talk.stage_sent
                        && state
                            .room
                            .as_ref()
                            .is_some_and(|room| room.connected && !room.stage_set)
                });
            if stage_lost {
                self.resend_stage = true;
            }
            let reclaim_host = if runtime.stopped_by.is_none()
                && runtime.held_connected_talk()
                && runtime
                    .show
                    .as_ref()
                    .is_some_and(|show| show.control.transport_kind() == ControlKind::Web)
            {
                state
                    .on_air
                    .as_ref()
                    .filter(|air| !air.waiting)
                    .and_then(|air| {
                        air.device_id
                            .as_ref()
                            .filter(|id| *id != &runtime.device.id)
                            .map(|id| (id.clone(), air.since.clone()))
                    })
            } else {
                None
            };
            let reclaim_host = match reclaim_host {
                Some(claim) if runtime.talk_claim_seen.as_ref() != Some(&claim) => {
                    runtime.talk_claim_seen = Some(claim.clone());
                    Some(claim)
                }
                Some(_) => None,
                None => {
                    runtime.talk_claim_seen = None;
                    None
                }
            };
            runtime.set_runner(state);
            runtime.talk_layout_from_runner();
            runtime.talk_live_from_runner();
            runtime.connected = true;
            (
                if runtime.stopped_by.is_some() {
                    None
                } else {
                    session
                },
                legs,
                taken_over,
                reclaim_host,
            )
        };
        if let Some(session_id) = session
            && !legs.is_empty()
        {
            (self.context.hooks.legs)(&session_id, legs);
        }
        self.context.hooks.emit_from(&self.context.slot);
        if let Some(claim) = reclaim_host {
            let context = self.context.clone();
            let bearer = self.bearer.clone();
            let show_id = self.show_id.clone();
            let generation = self.generation;
            tokio::spawn(async move {
                // The renderer waits up to three seconds for duplicate identity.
                // Only a host still connected after that window may reclaim.
                tokio::time::sleep(Duration::from_secs(5)).await;
                let reclaim = {
                    let runtime = lock(&context.slot);
                    runtime.generation == generation
                        && runtime.stopped_by.is_none()
                        && runtime.held_connected_talk()
                        && runtime.air_names_another_device()
                        && runtime.talk_claim_seen.as_ref() == Some(&claim)
                };
                if reclaim {
                    let _ = context
                        .claim_talk_host(
                            &bearer,
                            &show_id,
                            Some(
                                tokio::time::Instant::now()
                                    + crate::cloud_control_web::CONTROL_INTENT_BUDGET,
                            ),
                        )
                        .await;
                    context.hooks.emit_from(&context.slot);
                }
            });
        }
        if taken_over {
            let context = self.context.clone();
            let show_id = self.show_id.clone();
            tokio::spawn(async move {
                let _ = context
                    .stop_for_continuation(&show_id, CloudStoppedBy::TakenOver)
                    .await;
            });
        }
        true
    }

    /// `destinations.set` again after a runner restart. The ack is awaited
    /// off the loop: a refusal or silence marks the restart unrecovered; a
    /// socket that drops first sends them again after the reconnect.
    async fn send_destinations_again(
        &self,
        transport: &mut C::Transport,
        pending: &mut HashMap<String, AckSender>,
        destinations: &[HandoverDestination],
    ) -> std::result::Result<(), ()> {
        let id = new_intent_id();
        let (ack_tx, ack_rx) = oneshot::channel();
        pending.insert(id.clone(), ack_tx);
        // The upsert, not `replace`: the restarted runner may have got its
        // legs back from the agent, and this list is the same one.
        transport
            .send(destinations_set_frame(&id, destinations, false))
            .await
            .map_err(|_| ())?;
        let slot = self.context.slot.clone();
        let hooks = self.context.hooks.clone();
        let generation = self.generation;
        tokio::spawn(async move {
            let problem = match tokio::time::timeout(ACK_TIMEOUT, ack_rx).await {
                Ok(Ok(Ok(_))) | Ok(Err(_)) => return,
                Ok(Ok(Err(problem))) if problem == SOCKET_DROPPED => return,
                Ok(Ok(Err(problem))) => problem,
                Err(_) => "the runner did not acknowledge in time".to_string(),
            };
            tracing::warn!("Videorc Cloud did not take the destinations again: {problem}");
            {
                let mut runtime = lock(&slot);
                if runtime.generation != generation {
                    return;
                }
                if let Some(restart) = runtime.restart.as_mut() {
                    restart.destinations_resent = false;
                }
            }
            hooks.emit_from(&slot);
        });
        Ok(())
    }

    /// Reconnect with backoff. From the second failure on, ask the web
    /// whether the show still exists: gone means the runner no longer holds
    /// the platforms, and only then may the desktop treat the show as lost.
    async fn reconnect(&mut self) -> std::result::Result<C::Transport, LoopExit> {
        let mut attempt = 0usize;
        loop {
            let wait = RECONNECT_BACKOFF_SECONDS[attempt.min(RECONNECT_BACKOFF_SECONDS.len() - 1)];
            // Plan 222 D7: the lost report is on its own clock. A connect to
            // a node that fell off the network sits in its timeout for 8 s,
            // so the report would otherwise wait for the attempt to fail.
            let round = {
                let connector = self.context.connector.as_ref();
                let control = &self.control;
                let lost_due = lock(&self.context.slot).lost_report_due_at();
                tokio::select! {
                    result = async {
                        tokio::time::sleep(Duration::from_secs(wait)).await;
                        connect_and_hello(connector, control).await
                    } => ReconnectRound::Attempt(Box::new(result)),
                    _ = until(lost_due) => ReconnectRound::LostDue,
                }
            };
            if !self.current() {
                return Err(LoopExit::Superseded);
            }
            let result = match round {
                ReconnectRound::LostDue => {
                    if let Some(exit) = self.report_lost_show(true).await {
                        return Err(exit);
                    }
                    // Kept, or unknown: the next round starts its backoff
                    // over, with the cooldown holding the next report.
                    continue;
                }
                ReconnectRound::Attempt(result) => *result,
            };
            match result {
                Ok((transport, welcome)) => {
                    self.restart_seen_on_socket = false;
                    self.resend = None;
                    self.resend_hold_image = None;
                    self.hold_image_sent_on_socket = false;
                    self.absorb_state(welcome);
                    return Ok(transport);
                }
                Err(HelloFailure::NoSuchShow) => {
                    if self.confirm_show_gone().await == Some(true) {
                        return Err(LoopExit::Gone);
                    }
                }
                Err(HelloFailure::BadToken) => {
                    // The token expired or rotated: the web mints a fresh one
                    // with the current show, or says the show is gone. An
                    // unreachable web changes nothing: keep trying. The same
                    // show without a token (the web cannot mint one right
                    // now) is unknown, not gone (plan 222 review L2): the
                    // runner still holds the platforms, so keep trying.
                    if let Ok(current) = self.context.web.current_show(&self.bearer).await {
                        match (current.show, current.control) {
                            (Some(show), control)
                                if show.id == self.show_id && !show.is_ended() =>
                            {
                                match control {
                                    Some(control) => self.control = control,
                                    None => tracing::info!(
                                        "Videorc Cloud lists the show without a control token; still reconnecting"
                                    ),
                                }
                            }
                            _ => return Err(LoopExit::Gone),
                        }
                    }
                }
                Err(HelloFailure::Transport(message)) => {
                    tracing::info!("Videorc Cloud control socket reconnect failed: {message}");
                    if attempt >= 1 && self.confirm_show_gone().await == Some(true) {
                        return Err(LoopExit::Gone);
                    }
                }
            }
            attempt += 1;
        }
    }

    /// `Some(true)` when the web says the show is over or another show is
    /// current; `None` when the web could not be reached (unknown: keep the
    /// show, never go direct).
    pub(crate) async fn confirm_show_gone(&self) -> Option<bool> {
        match self.context.web.current_show(&self.bearer).await {
            Ok(current) => Some(
                current
                    .show
                    .map(|show| show.id != self.show_id || show.status == "ended")
                    .unwrap_or(true),
            ),
            Err(_) => None,
        }
    }

    /// Plan 222 D7: the control socket is gone and this computer's feed has
    /// been down for `LOST_SHOW_FEED_DOWN`. Ask the web whether the show is
    /// still live (gone: the old rule); if it is, report it lost, and go
    /// direct only when the web ends it. A kept show (the node answered the
    /// web, or the web could not ask) and a report the web could not take
    /// both keep the show: the hold covers a feed that is the broken side.
    /// `control_lost` is what the report says of the control: always true
    /// from the socket's reconnect, the last poll's failure on web control.
    pub(crate) async fn report_lost_show(&mut self, control_lost: bool) -> Option<LoopExit> {
        let now = tokio::time::Instant::now();
        let feed_down = lock(&self.context.slot).feed_down_for(now)?;
        {
            lock(&self.context.slot).lost_reported_at = Some(now);
        }
        match self.confirm_show_gone().await {
            Some(true) => return Some(LoopExit::Gone),
            Some(false) => {}
            // The web unreachable: unknown, never direct.
            None => return None,
        }
        let report = LostShowReport {
            at: Some(now_rfc3339()),
            feed_failed_seconds: Some(feed_down.as_secs()),
            control_lost: Some(control_lost),
        };
        match self
            .context
            .web
            .report_lost_show(&self.bearer, &self.show_id, &report)
            .await
        {
            Ok(answer) if answer.show.id != self.show_id => {
                tracing::info!(
                    "Videorc Cloud answered the lost report with another show; this one is gone"
                );
                Some(LoopExit::Gone)
            }
            Ok(answer) if answer.show.is_ended() => {
                let end_reason = answer
                    .show
                    .end_reason
                    .unwrap_or_else(|| "node-unreachable".to_string());
                tracing::warn!(
                    show = %self.show_id,
                    %end_reason,
                    feed_down_seconds = feed_down.as_secs(),
                    "Videorc Cloud ended the show this computer reported lost"
                );
                Some(LoopExit::Lost(end_reason))
            }
            Ok(_) => {
                tracing::info!(
                    "Videorc Cloud kept the show this computer reported lost (its node answered); still reconnecting"
                );
                None
            }
            Err(error) => {
                tracing::info!("Videorc Cloud could not take the lost report: {error}");
                None
            }
        }
    }

    fn mark_gone(&self, end_reason: &str, message: &str) {
        mark_show_gone(&mut lock(&self.context.slot), end_reason, message);
        self.context.hooks.emit_from(&self.context.slot);
    }
}

/// The show is gone: forget it, and say so, with direct streaming offered
/// when a session was feeding it. The caller emits.
fn mark_show_gone(runtime: &mut CloudShowRuntime, end_reason: &str, message: &str) {
    let fed_by_session = runtime.feeding_session().is_some();
    runtime.show = None;
    runtime.runner = None;
    runtime.allowance_live_mark = None;
    runtime.restart = None;
    runtime.ending = false;
    runtime.failed = Some(FailedShow {
        end_reason: end_reason.to_string(),
        message: message.to_string(),
        direct_fallback: fed_by_session,
    });
    runtime.bump_generation();
}

async fn send_intent(
    tx: &mpsc::UnboundedSender<ControlRequest>,
    frame: Value,
    id: String,
    timeout: Duration,
) -> AckResult {
    let (ack_tx, ack_rx) = oneshot::channel();
    tx.send(ControlRequest {
        frame,
        ack: Some((id, ack_tx)),
    })
    .map_err(|_| "the control socket is gone".to_string())?;
    match tokio::time::timeout(timeout, ack_rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err("the control socket dropped before the ack".to_string()),
        Err(_) => Err("the runner did not acknowledge in time".to_string()),
    }
}

/// `hold.image.set`, best effort: the runner draws its default card without
/// one, so a refusal is a warning, never a failed start.
async fn send_hold_image(tx: &ControlHandle, hold_image_png_base64: Option<String>) {
    let Some(png) = hold_image_png_base64 else {
        return;
    };
    let id = new_intent_id();
    let frame = json!({ "t": "intent", "id": id, "kind": "hold.image.set", "pngBase64": png });
    if let Err(problem) = tx.intent(frame, id, ACK_TIMEOUT).await {
        tracing::warn!("Videorc Cloud did not take the hold image: {problem}");
    }
}

/// Wire shape: `ingest.get` on a connected, authenticated socket answers with
/// the show's ingest in the ack's `result` (`{ "ingest": [...] }`). Frames
/// that arrive first are state; the newest one replaces `latest`.
async fn fetch_ingest_over<T: ControlTransport>(
    transport: &mut T,
    latest: &mut RunnerState,
) -> std::result::Result<Vec<ShowIngest>, String> {
    let id = new_intent_id();
    transport
        .send(intent_frame(&id, "ingest.get"))
        .await
        .map_err(|error| format!("{error:#}"))?;
    let deadline = tokio::time::Instant::now() + ACK_TIMEOUT;
    loop {
        let frame = tokio::time::timeout_at(deadline, transport.recv())
            .await
            .map_err(|_| "the runner did not answer ingest.get in time".to_string())?;
        match frame {
            None | Some(ControlFrameIn::Closed { .. }) => {
                return Err("the control socket closed before the ingest arrived".to_string());
            }
            Some(ControlFrameIn::Text(text)) => match serde_json::from_str::<RunnerFrame>(&text) {
                Ok(RunnerFrame::Ack {
                    id: ack_id,
                    ok,
                    error,
                    result,
                }) if ack_id == id => {
                    if !ok {
                        return Err(
                            error.unwrap_or_else(|| "the runner refused ingest.get".to_string())
                        );
                    }
                    return result
                        .and_then(|result| result.get("ingest").cloned())
                        .and_then(|value| serde_json::from_value::<Vec<ShowIngest>>(value).ok())
                        .filter(|ingest| !ingest.is_empty())
                        .ok_or_else(|| "the runner's ingest.get answer had no ingest".to_string());
                }
                Ok(RunnerFrame::State { state } | RunnerFrame::Welcome { state }) => {
                    *latest = state;
                }
                Ok(_) | Err(_) => {}
            },
        }
    }
}

/// The outcome of asking the cloud to carry a session.
#[derive(Debug)]
pub enum PrepareOutcome {
    /// Stream directly, exactly as today.
    Direct,
    /// Swap the targets for the show's ingest.
    Cloud(SessionHandover),
}

/// A resume either feeds the show again or finds it over: the web no longer
/// lists it, or its node no longer has it. Go Live then starts a new show.
enum ResumeOutcome {
    Resumed(PrepareOutcome),
    ShowGone(String),
}

impl<W: CloudWebApi, C: ControlConnector> CloudShowContext<W, C> {
    fn record_fallback(
        &self,
        session_id: &str,
        reason: CloudFallbackReason,
        message: Option<String>,
    ) {
        {
            let mut runtime = lock(&self.slot);
            runtime.fallback = Some(CloudFallback {
                reason,
                at: now_rfc3339(),
                session_id: session_id.to_string(),
                message,
            });
        }
        self.hooks.emit_from(&self.slot);
    }

    /// Hydrate the account's `cloud` block and plan (from the capabilities
    /// refresh). Emits when anything the renderer shows changed.
    pub fn hydrate_entitlement(
        &self,
        plan: Option<EntitlementPlan>,
        cloud: Option<AiCapabilitiesCloud>,
    ) {
        let changed = {
            let mut runtime = lock(&self.slot);
            let next = CloudEntitlement { plan, cloud };
            // Signed out: the next sign-in owes a launch check (L4).
            if next.plan.is_none() && next.cloud.is_none() {
                runtime.launch_checked = false;
            }
            let changed = runtime.entitlement != next;
            if changed {
                runtime.entitlement.plan = next.plan;
                runtime.replace_allowance(next.cloud);
            }
            changed
        };
        if changed {
            self.hooks.emit_from(&self.slot);
        }
    }

    /// Go Live (C4). `bearer` is the signed-in account's session token, or
    /// `None` when signed out. `destinations` are the resolved targets, keys
    /// plain, for the hand-over; they go to the runner and nowhere else.
    #[cfg(test)]
    pub async fn prepare_session(
        &self,
        session_id: &str,
        bearer: Option<String>,
        outputs: Vec<ShowOutputSpec>,
        destinations: Vec<HandoverDestination>,
        hold_image_png_base64: Option<String>,
    ) -> Result<PrepareOutcome> {
        self.prepare_session_with_feed_setup(
            session_id,
            bearer,
            outputs,
            destinations,
            std::future::ready(Ok(hold_image_png_base64)),
        )
        .await
    }

    /// Local feed preparation runs only after direct streaming is ruled
    /// out, and before handing any destination to the runner.
    pub async fn prepare_session_with_feed_setup(
        &self,
        session_id: &str,
        bearer: Option<String>,
        outputs: Vec<ShowOutputSpec>,
        destinations: Vec<HandoverDestination>,
        feed_setup: impl std::future::Future<Output = Result<Option<String>>>,
    ) -> Result<PrepareOutcome> {
        let (decision, hold_max_seconds, mut resumable, unconfirmed) = {
            let mut runtime = lock(&self.slot);
            runtime.failed = None;
            runtime.fallback = None;
            let decision = decide_go_live(&runtime, bearer.is_some());
            let resumable = runtime.resumable_show_id();
            // A show this desktop remembers but does not hold: the launch
            // check could not reach the web.
            let unconfirmed = runtime.show.is_none() && runtime.remembered_show.is_some();
            (
                decision,
                runtime.settings.hold_max_seconds,
                resumable,
                unconfirmed,
            )
        };
        // C2, whatever the cloud switch, the rollout or the hours say (lane
        // 3 F2): while a show the runner holds may still have these
        // platforms, Go Live feeds that show (C5b) and never opens direct
        // legs beside it, two publishers on one key. A show this computer
        // remembers but does not hold is asked about first; when the web
        // cannot say (plan 222 D6), Go Live streams directly with
        // `cloud-unchecked`, once, and the show stays remembered. Signed
        // out, nobody can ask (plan 222 review M2): the start fails, like a
        // held show's does, and the show stays remembered.
        if unconfirmed && bearer.is_none() {
            bail!("Sign in to Videorc to resume the stream.");
        }
        if unconfirmed && let Some(bearer) = bearer.as_deref() {
            let cleanup_generation = lock(&self.slot).failed_room_cleanup_generation;
            match self.web.current_show(bearer).await {
                Ok(current) => {
                    self.hold_current_show(bearer, current, cleanup_generation)
                        .await?;
                    resumable = lock(&self.slot).resumable_show_id();
                }
                Err(error) => {
                    tracing::info!(
                        "Videorc Cloud could not be asked about the show this computer remembers; Go Live streams directly: {error}"
                    );
                    self.record_fallback(
                        session_id,
                        CloudFallbackReason::CloudUnchecked,
                        Some(error.to_string()),
                    );
                    return Ok(PrepareOutcome::Direct);
                }
            }
        }
        if lock(&self.slot).live_elsewhere() {
            return Err(cloud_refusal("cloud-show-live-elsewhere"));
        }
        let needs_feed = resumable.is_some() || decision == GoLiveDecision::Cloud;
        let hold_image_png_base64 = if needs_feed { feed_setup.await? } else { None };
        if decision != GoLiveDecision::Cloud
            && let Some(show_id) = resumable.as_deref()
        {
            let Some(bearer) = bearer.as_deref() else {
                bail!("Sign in to Videorc to resume the stream.");
            };
            if destinations.is_empty() {
                bail!("Videorc Cloud needs at least one destination to hand over.");
            }
            self.cancel_test().await;
            match self
                .resume_into_session(
                    session_id,
                    bearer,
                    show_id,
                    Some(destinations.clone()),
                    hold_image_png_base64.clone(),
                )
                .await?
            {
                ResumeOutcome::Resumed(outcome) => return Ok(outcome),
                // The web or the node confirmed it gone: direct is safe.
                ResumeOutcome::ShowGone(_) => {}
            }
        }
        let bearer = match decision {
            GoLiveDecision::DirectByChoice => return Ok(PrepareOutcome::Direct),
            GoLiveDecision::DirectWithReason(reason) => {
                self.record_fallback(session_id, reason, None);
                return Ok(PrepareOutcome::Direct);
            }
            GoLiveDecision::Cloud => bearer.expect("a Cloud decision needs a bearer"),
        };
        if destinations.is_empty() {
            bail!("Videorc Cloud needs at least one destination to hand over.");
        }
        // A Test cloud mid-run holds the account's one open show (C6b): the
        // show wins, so the test ends first.
        self.cancel_test().await;

        // A show that is live without a feed is what Go Live resumes (C5),
        // with the destinations it just prepared: Go Live is a new broadcast
        // by choice. One that ended while this computer was away starts a new
        // show. The Resume notice takes `resume_session` instead (C5b).
        if let Some(show_id) = resumable {
            match self
                .resume_into_session(
                    session_id,
                    &bearer,
                    &show_id,
                    Some(destinations.clone()),
                    hold_image_png_base64.clone(),
                )
                .await?
            {
                ResumeOutcome::Resumed(outcome) => return Ok(outcome),
                ResumeOutcome::ShowGone(_) => {}
            }
        }

        // Plan 222 D5 (L4): above 1080p60 the first nodes do not carry the
        // show; direct keeps the quality, and no show is created.
        if let Some(output) = outputs
            .iter()
            .find(|output| output_above_cloud_limit(output))
        {
            self.record_fallback(
                session_id,
                CloudFallbackReason::CloudQuality,
                Some(format!(
                    "the {} output is {}x{} at {} fps; Videorc Cloud carries up to 1080p60 for now",
                    orientation_id(output.orientation),
                    output.width,
                    output.height,
                    output.fps
                )),
            );
            return Ok(PrepareOutcome::Direct);
        }
        let request = CreateShowRequest {
            device: self.request_device().await,
            kind: "solo".to_string(),
            outputs,
            hold_max_seconds,
            client: client_info(),
            preferred_region: None,
            room: None,
        };
        let created = match self.web.create_show(&bearer, &request).await {
            Ok(created) => created,
            // A Test cloud still open on the web (C6b): one a crashed desktop
            // left, or one whose end did not reach the web. The web never
            // offers a test for resume, so the show closes it and starts
            // anew, once.
            Err(CloudApiError::ShowLive(Some(live))) if live.is_test() => {
                let _ = self.web.end_show(&bearer, &live.id).await;
                match self.web.create_show(&bearer, &request).await {
                    Ok(created) => created,
                    Err(error) => return self.create_failed(session_id, error),
                }
            }
            Err(CloudApiError::ShowLive(live)) => {
                match self
                    .adopt_live_show(
                        session_id,
                        &bearer,
                        live.map(|live| *live),
                        destinations.clone(),
                        hold_image_png_base64.clone(),
                    )
                    .await?
                {
                    ResumeOutcome::Resumed(outcome) => return Ok(outcome),
                    // The web still lists a show its node already ended (the
                    // node's next heartbeat would close it): close it here
                    // and start a new show, once.
                    ResumeOutcome::ShowGone(stale) => {
                        let _ = self.web.end_show(&bearer, &stale).await;
                        match self.web.create_show(&bearer, &request).await {
                            Ok(created) => created,
                            Err(error) => return self.create_failed(session_id, error),
                        }
                    }
                }
            }
            Err(error) => return self.create_failed(session_id, error),
        };
        if let Some(allowance) = created.allowance.clone() {
            let mut runtime = lock(&self.slot);
            runtime.replace_allowance(Some(allowance));
        }
        let show_id = created.show.id.clone();
        let ingest = created.ingest.clone();
        if ingest.is_empty() {
            let _ = self.web.end_show(&bearer, &show_id).await;
            bail!("Videorc Cloud created a show without an ingest address.");
        }
        // Nothing crosses to a node this computer can't feed securely: no
        // key has left yet, so direct is safe (D11).
        if let Some(problem) = ingest
            .iter()
            .find_map(|entry| ingest_url_problem(&entry.server_url, cfg!(debug_assertions)))
        {
            let _ = self.web.end_show(&bearer, &show_id).await;
            self.record_fallback(
                session_id,
                CloudFallbackReason::CloudNodeUnreachable,
                Some(problem),
            );
            return Ok(PrepareOutcome::Direct);
        }

        // Nothing is handed over until the node says welcome. A node that
        // cannot be reached has no keys, so direct is safe here (D11).
        let (transport, welcome) =
            match self.open_control(&bearer, &show_id, &created.control).await {
                Ok(connected) => connected,
                Err(failure) => {
                    let _ = self.web.end_show(&bearer, &show_id).await;
                    let message = match failure {
                        HelloFailure::BadToken => "the node refused the show token".to_string(),
                        HelloFailure::NoSuchShow => "the node does not know the show".to_string(),
                        HelloFailure::Transport(message) => message,
                    };
                    self.record_fallback(
                        session_id,
                        CloudFallbackReason::CloudNodeUnreachable,
                        Some(message),
                    );
                    return Ok(PrepareOutcome::Direct);
                }
            };
        {
            let mut runtime = lock(&self.slot);
            runtime.created_this_run.insert(show_id.clone());
            runtime.show = Some(ActiveShow {
                record: created.show.clone(),
                control: created.control.clone(),
                ingest: Some(ingest.clone()),
                session_id: Some(session_id.to_string()),
                destinations: destinations.clone(),
                handed_over: false,
                hold_image_png_base64: None,
                resuming: false,
            });
            runtime.stopped_by = None;
            runtime.end_reason = None;
            runtime.message = None;
            runtime.restart = None;
        }
        let tx = install_control_loop(
            self,
            bearer.clone(),
            created.control.clone(),
            show_id.clone(),
            transport,
            welcome,
        );
        self.hooks.emit_from(&self.slot);
        self.hand_over(&tx, &bearer, &show_id, &destinations, hold_image_png_base64)
            .await?;
        Ok(PrepareOutcome::Cloud(SessionHandover { show_id, ingest }))
    }

    /// A create the web refused: stream directly with the reason when it has
    /// one (D11), or fail the start.
    fn create_failed(&self, session_id: &str, error: CloudApiError) -> Result<PrepareOutcome> {
        match error.fallback_reason() {
            Some(reason) => {
                self.record_fallback(session_id, reason, Some(error.to_string()));
                Ok(PrepareOutcome::Direct)
            }
            None => Err(anyhow::Error::new(error)),
        }
    }

    /// The web knows a live show this computer forgot (a crash before launch
    /// detection ran): adopt it and resume it.
    async fn adopt_live_show(
        &self,
        session_id: &str,
        bearer: &str,
        live: Option<ShowRecord>,
        destinations: Vec<HandoverDestination>,
        hold_image_png_base64: Option<String>,
    ) -> Result<ResumeOutcome> {
        match self.web.current_show(bearer).await {
            Ok(CurrentShowResponse {
                on_air,
                show: Some(show),
                control: Some(control),
                ingest,
            }) if live.as_ref().is_none_or(|live| live.id == show.id) => {
                let device_id = lock(&self.slot).device.id.clone();
                if on_air.as_ref().is_some_and(|air| {
                    !air.waiting && air.device_id.as_deref().is_some_and(|id| id != device_id)
                }) {
                    return Err(cloud_refusal("cloud-show-live-elsewhere"));
                }
                let show_id = show.id.clone();
                {
                    let mut runtime = lock(&self.slot);
                    runtime.runner = Some(RunnerState {
                        on_air,
                        ..RunnerState::default()
                    });
                    runtime.show = Some(ActiveShow {
                        record: show,
                        control,
                        ingest,
                        session_id: None,
                        destinations: Vec::new(),
                        handed_over: false,
                        hold_image_png_base64: None,
                        resuming: false,
                    });
                    runtime.bump_generation();
                }
                self.resume_into_session(
                    session_id,
                    bearer,
                    &show_id,
                    Some(destinations),
                    hold_image_png_base64,
                )
                .await
            }
            _ => bail!("Your show could not be picked up. Try Continue here again."),
        }
    }

    /// The Resume notice (C5b): feed the show that is live again, with the
    /// legs the runner already holds. Nothing is prepared on a platform and
    /// no `destinations.set` is sent, so a YouTube broadcast keeps its key and
    /// its VOD stays one piece. The hold image goes only if the user picked
    /// one. A show that is gone is an error here, never a new show: Go Live
    /// is the one that starts one.
    pub async fn resume_session(
        &self,
        session_id: &str,
        bearer: Option<String>,
        hold_image_png_base64: Option<String>,
    ) -> Result<SessionHandover> {
        let Some(bearer) = bearer else {
            bail!("Sign in to Videorc to resume the stream.");
        };
        let show_id = {
            let mut runtime = lock(&self.slot);
            runtime.failed = None;
            runtime.fallback = None;
            runtime.resumable_show_id()
        };
        let Some(show_id) = show_id else {
            bail!("There's no Videorc Cloud show to resume.");
        };
        self.cancel_test().await;
        match self
            .resume_into_session(session_id, &bearer, &show_id, None, hold_image_png_base64)
            .await?
        {
            ResumeOutcome::Resumed(PrepareOutcome::Cloud(handover)) => Ok(handover),
            ResumeOutcome::Resumed(PrepareOutcome::Direct) => {
                bail!("Videorc Cloud did not take the resume.")
            }
            ResumeOutcome::ShowGone(_) => {
                bail!("The stream already ended on Videorc Cloud. Go live to start a new one.")
            }
        }
    }

    /// Send the destinations (and the hold image) and wait for the ack. A
    /// refused or silent hand-over ends the show and, once the web confirms
    /// it gone, lets the session stream directly; an unconfirmed end fails
    /// the start instead, because the runner may still hold the keys (C2).
    async fn hand_over(
        &self,
        tx: &ControlHandle,
        bearer: &str,
        show_id: &str,
        destinations: &[HandoverDestination],
        hold_image_png_base64: Option<String>,
    ) -> Result<()> {
        let id = new_intent_id();
        // The hand-over replaces the runner's legs (M3): a held show that
        // still runs a platform the host switched off since ends that leg.
        let frame = self.destination_frame(destinations_set_frame(&id, destinations, true));
        if let Err(problem) = tx.intent(frame, id, ACK_TIMEOUT).await {
            lock(&self.slot).destinations_generation.stop();
            if !lock(&self.slot).created_this_run.contains(show_id) {
                let mut runtime = lock(&self.slot);
                if let Some(show) = runtime
                    .show
                    .as_mut()
                    .filter(|show| show.record.id == show_id)
                {
                    show.session_id = None;
                    show.resuming = false;
                    show.destinations.clear();
                }
                drop(runtime);
                self.hooks.emit_from(&self.slot);
                bail!(
                    "Videorc Cloud did not take the destinations. Use Continue here to keep the live show."
                );
            }
            let end_id = new_intent_id();
            let _ = tx
                .intent(intent_frame(&end_id, "show.end"), end_id, END_ACK_TIMEOUT)
                .await;
            let _ = self.web.end_show(bearer, show_id).await;
            let gone = match self.web.current_show(bearer).await {
                Ok(current) => current
                    .show
                    .map(|show| show.id != show_id || show.status == "ended")
                    .unwrap_or(true),
                Err(_) => false,
            };
            {
                let mut runtime = lock(&self.slot);
                runtime.clear_show(Some("handover-failed".to_string()));
                if !gone {
                    // The runner may still hold the platforms: the next
                    // launch or Go Live asks the web about it again.
                    runtime.keep_remembering(show_id);
                }
            }
            if !gone {
                self.hooks.emit_from(&self.slot);
                bail!(
                    "Videorc Cloud did not take the destinations ({problem}) and the show could not be confirmed ended. Try again in a moment."
                );
            }
            bail!("Videorc Cloud did not take the destinations: {problem}.");
        }
        if let Some(show) = lock(&self.slot)
            .show
            .as_mut()
            .filter(|show| show.record.id == show_id)
        {
            show.handed_over = true;
            show.hold_image_png_base64 = hold_image_png_base64.clone();
        }
        send_hold_image(tx, hold_image_png_base64).await;
        Ok(())
    }

    /// The lost route for a resume whose node did not answer hello (L4):
    /// `Some(end_reason)` when the web ended the show (or lists another),
    /// `None` when it kept the show or could not be asked.
    pub(crate) async fn report_lost_on_resume(
        &self,
        bearer: &str,
        show_id: &str,
    ) -> Option<String> {
        let report = LostShowReport {
            at: Some(now_rfc3339()),
            feed_failed_seconds: None,
            control_lost: Some(true),
        };
        match self.web.report_lost_show(bearer, show_id, &report).await {
            Ok(answer) if answer.show.id != show_id => {
                tracing::info!(
                    "Videorc Cloud answered the resume's lost report with another show; this one is gone"
                );
                Some("show-gone".to_string())
            }
            Ok(answer) if answer.show.is_ended() => {
                let end_reason = answer
                    .show
                    .end_reason
                    .unwrap_or_else(|| "node-unreachable".to_string());
                tracing::warn!(
                    show = %show_id,
                    %end_reason,
                    "Videorc Cloud ended the show this computer could not resume"
                );
                Some(end_reason)
            }
            Ok(_) => {
                tracing::info!(
                    "Videorc Cloud kept the show this computer could not resume (its node answered)"
                );
                None
            }
            Err(error) => {
                tracing::info!("Videorc Cloud could not take the resume's lost report: {error}");
                None
            }
        }
    }

    /// Feed the show again. `destinations` is `Some` for a Go Live, which
    /// hands its freshly prepared destinations over, and `None` for the
    /// Resume notice (C5b), which keeps the runner's legs as they are.
    async fn resume_into_session(
        &self,
        session_id: &str,
        bearer: &str,
        show_id: &str,
        destinations: Option<Vec<HandoverDestination>>,
        hold_image_png_base64: Option<String>,
    ) -> Result<ResumeOutcome> {
        // A fresh token and, when the web hands it back, the ingest.
        let current = self.web.current_show(bearer).await;
        let (record, control, ingest) = {
            let mut runtime = lock(&self.slot);
            let Some(show) = runtime
                .show
                .as_mut()
                .filter(|show| show.record.id == show_id)
            else {
                bail!("There is no Videorc Cloud show to resume.");
            };
            if let Ok(current) = &current {
                match &current.show {
                    Some(fresh) if fresh.id == show_id => {
                        show.record = fresh.clone();
                        if let Some(control) = &current.control {
                            show.control = control.clone();
                        }
                        if let Some(ingest) = &current.ingest {
                            show.ingest = Some(ingest.clone());
                        }
                    }
                    _ => {
                        runtime.clear_show(Some("show-gone".to_string()));
                        drop(runtime);
                        self.hooks.emit_from(&self.slot);
                        return Ok(ResumeOutcome::ShowGone(show_id.to_string()));
                    }
                }
            }
            (
                show.record.clone(),
                show.control.clone(),
                show.ingest.clone(),
            )
        };
        if destinations.is_some() {
            let runtime = lock(&self.slot);
            let elsewhere = match current
                .as_ref()
                .ok()
                .and_then(|current| current.on_air.as_ref())
            {
                Some(air) => {
                    !air.waiting
                        && air
                            .device_id
                            .as_deref()
                            .is_some_and(|id| id != runtime.device.id)
                }
                None => runtime.live_elsewhere(),
            };
            if elsewhere {
                return Err(cloud_refusal("cloud-show-live-elsewhere"));
            }
        }
        // Plan 234: a show on a control transport this build does not know
        // is neither gone nor lost. The resume fails before anything is
        // asked or reported, and the show stays held.
        if control.transport_kind() == ControlKind::Unknown {
            bail!(
                "This version of Videorc can't resume this Videorc Cloud show. Update Videorc, or end the show from videorc.com/live."
            );
        }
        let mut claim = ResumeClaimGuard {
            slot: self.slot.clone(),
            show_id: show_id.into(),
            session_id: session_id.into(),
            keep: false,
        };
        let ingest = if control.transport_kind() == ControlKind::Web {
            let device = self.device().await;
            let answer = self
                .web
                .on_air(bearer, show_id, &device, "feed", "prepare")
                .await
                .map_err(anyhow::Error::new)?;
            let mut runtime = lock(&self.slot);
            runtime.pending_feed_go = answer
                .on_air
                .as_ref()
                .is_some_and(|air| air.source == Some(CloudAirSource::Camera) && !air.waiting);
            let ingest = answer.ingest.filter(|entries| !entries.is_empty());
            if ingest.is_none() {
                runtime.pending_feed_go = false;
                runtime.claiming_air = false;
                bail!(
                    "Videorc Cloud could not hand back the show's ingest address. Try Continue here again."
                );
            }
            runtime.claiming_air = true;
            ingest
        } else {
            ingest
        };
        let (mut transport, mut welcome) = match self.open_control(bearer, show_id, &control).await
        {
            Ok(connected) => connected,
            Err(HelloFailure::NoSuchShow) => {
                lock(&self.slot).clear_show(Some("show-gone".to_string()));
                self.hooks.emit_from(&self.slot);
                return Ok(ResumeOutcome::ShowGone(show_id.to_string()));
            }
            Err(HelloFailure::BadToken) => {
                bail!("Videorc Cloud refused the show token; try again.")
            }
            Err(HelloFailure::Transport(message)) => {
                // Plan 222 review L4: a relaunched desktop has no socket
                // loop to report the show lost from (D7), so the resume
                // asks the lost route itself. The web probes the node
                // and ends the show only when the node does not answer;
                // then the show is gone and Go Live may start anew. Kept
                // or unknown: the resume fails and the show stays
                // resumable, never direct beside it.
                if let Some(end_reason) = self.report_lost_on_resume(bearer, show_id).await {
                    lock(&self.slot).clear_show(Some(end_reason));
                    self.hooks.emit_from(&self.slot);
                    return Ok(ResumeOutcome::ShowGone(show_id.to_string()));
                }
                bail!("Videorc Cloud could not be reached to resume the show: {message}")
            }
        };
        // The web never stores ingest keys and this computer never persists
        // them, so after a relaunch the node hands the ingest back to the
        // show's owner over the authenticated socket (Wire shape: ingest.get).
        let ingest = match ingest.filter(|ingest| !ingest.is_empty()) {
            Some(ingest) => ingest,
            None => match transport.fetch_ingest(&mut welcome).await {
                Ok(ingest) => ingest,
                Err(problem) => {
                    transport.close().await;
                    bail!(
                        "Videorc Cloud could not hand back the show's ingest address ({problem}), so this computer cannot resume it. End the show and go live again."
                    );
                }
            },
        };
        {
            let mut runtime = lock(&self.slot);
            if let Some(show) = runtime.show.as_mut() {
                show.session_id = Some(session_id.to_string());
                if let Some(destinations) = &destinations {
                    show.destinations = destinations.clone();
                }
                show.resuming = true;
                show.record = record;
                show.ingest = Some(ingest.clone());
            }
            runtime.stopped_by = None;
            runtime.end_reason = None;
            runtime.message = None;
            runtime.restart = None;
        }
        let tx = install_control_loop(
            self,
            bearer.to_string(),
            control,
            show_id.to_string(),
            transport,
            welcome,
        );
        self.hooks.emit_from(&self.slot);
        match destinations {
            Some(destinations) => {
                self.hand_over(&tx, bearer, show_id, &destinations, hold_image_png_base64)
                    .await?;
            }
            // No destinations.set: the runner keeps every leg (and key) it
            // holds, so the platforms never see a restart.
            None => {
                if let Some(show) = lock(&self.slot)
                    .show
                    .as_mut()
                    .filter(|show| show.record.id == show_id)
                {
                    show.hold_image_png_base64 = hold_image_png_base64.clone();
                }
                send_hold_image(&tx, hold_image_png_base64).await
            }
        }
        claim.keep = true;
        Ok(ResumeOutcome::Resumed(PrepareOutcome::Cloud(
            SessionHandover {
                show_id: show_id.to_string(),
                ingest,
            },
        )))
    }

    /// D10: idle discovery and a throttled focus check share one clock.
    pub async fn check_current_show(&self, bearer: &str, focus: bool) -> Result<()> {
        {
            let mut runtime = lock(&self.slot);
            let spacing = Duration::from_secs(if focus { 10 } else { 60 });
            if runtime.show.is_some()
                || runtime.talk.is_some()
                || !runtime.may_own_a_show()
                || runtime
                    .last_discovery
                    .is_some_and(|at| at.elapsed() < spacing)
            {
                return Ok(());
            }
            runtime.last_discovery = Some(tokio::time::Instant::now());
        }
        self.detect_current_show(bearer).await.map(|_| ())
    }

    /// Runs only after the local session starts: never wait for a feed before sending it.
    pub async fn finish_resume(&self, bearer: &str, started_session: &str) -> Result<()> {
        let (show_id, generation, session_id) = {
            let mut runtime = lock(&self.slot);
            // Only the successful start that bound this prepare may finish it.
            // Local recordings and direct starts do not own a resume claim.
            if !runtime.claiming_air
                || runtime.feeding_session().as_deref() != Some(started_session)
            {
                return Ok(());
            }
            if !runtime.pending_feed_go {
                runtime.claiming_air = false;
                return Ok(());
            }
            let show = runtime
                .show
                .as_ref()
                .ok_or_else(|| cloud_refusal("cloud-nothing-to-resume"))?;
            (
                show.record.id.clone(),
                runtime.generation,
                show.session_id.clone(),
            )
        };
        let _claim = ResumeClaimGuard {
            slot: self.slot.clone(),
            show_id: show_id.clone(),
            session_id: started_session.into(),
            keep: false,
        };
        let device = self.device().await;
        let still_feeding = || {
            let runtime = lock(&self.slot);
            runtime.generation == generation
                && runtime.stopped_by.is_none()
                && runtime.show.as_ref().is_some_and(|show| {
                    show.record.id == show_id
                        && show.session_id == session_id
                        && session_id.is_some()
                })
        };
        let result = async {
            let go_deadline = tokio::time::Instant::now() + Duration::from_secs(40);
            loop {
                if !still_feeding() {
                    return Err(cloud_refusal("cloud-not-on-air"));
                }
                if tokio::time::Instant::now() >= go_deadline {
                    return Err(cloud_refusal("cloud-source-not-ready"));
                }
                match tokio::time::timeout_at(
                    go_deadline,
                    self.web.on_air(bearer, &show_id, &device, "feed", "go"),
                )
                .await
                {
                    Ok(Ok(answer)) => {
                        let mut runtime = lock(&self.slot);
                        if let Some(ControlHandle::Web(tx)) = runtime.control_tx.as_ref() {
                            tx.observe_revision(answer.rev);
                        }
                        if let Some(state) = runtime.runner.as_mut() {
                            state.on_air = answer.on_air;
                        }
                        return Ok(());
                    }
                    Ok(Err(CloudApiError::Other { status, code, .. }))
                        if (status == 503
                            || (status == 409 && code == "cloud-source-not-ready"))
                            && tokio::time::Instant::now() < go_deadline =>
                    {
                        tokio::time::sleep_until(
                            (tokio::time::Instant::now() + Duration::from_secs(1)).min(go_deadline),
                        )
                        .await
                    }
                    Ok(Err(error)) => return Err(anyhow::Error::new(error)),
                    Err(_) => return Err(cloud_refusal("cloud-source-not-ready")),
                }
            }
        }
        .await;
        if result.is_err() && still_feeding() {
            // Use the continuation intent for finalization; preserve the show.
            self.stop_for_continuation(&show_id, CloudStoppedBy::HandOff)
                .await?;
        }
        {
            let mut runtime = lock(&self.slot);
            runtime.pending_feed_go = false;
            runtime.claiming_air = false;
        }
        self.hooks.emit_from(&self.slot);
        result
    }

    pub fn set_reconnect_candidates(&self, candidates: Vec<HandoverDestination>) {
        let mut runtime = lock(&self.slot);
        let legs = runtime
            .runner
            .as_ref()
            .map(|r| r.legs.clone())
            .unwrap_or_default();
        if let Some(show) = runtime.show.as_mut() {
            show.destinations = reconnect_candidates(&legs, &candidates);
        }
    }

    pub fn resume_chat_settings(&self, streaming: &mut crate::streaming::StreamingSettings) {
        let runtime = lock(&self.slot);
        let legs = runtime
            .runner
            .as_ref()
            .map(|r| r.legs.as_slice())
            .unwrap_or_default();
        for target in streaming
            .targets
            .iter_mut()
            .filter(|t| t.enabled && t.platform == StreamPlatform::Youtube)
        {
            let matching: Vec<_> = legs
                .iter()
                .filter(|leg| {
                    leg.platform == "youtube"
                        && leg.orientation == orientation_id(target.effective_output_orientation())
                })
                .collect();
            if let Some(leg) = if matching.len() == 1 {
                matching.first().copied()
            } else {
                let by_label: Vec<_> = matching
                    .into_iter()
                    .filter(|leg| leg.label == target.label)
                    .collect();
                (by_label.len() == 1).then(|| by_label[0])
            } {
                target.platform_broadcast_id = leg
                    .broadcast_id
                    .clone()
                    .or_else(|| target.platform_broadcast_id.clone());
            }
        }
    }

    /// Plan 243 D7: stop this computer while leaving every cloud leg open.
    pub async fn hand_off(&self, bearer: Option<String>) -> Result<HandOffAnswer> {
        let device = self.device().await;
        let (show_id, device, reclaim_host) = {
            let runtime = lock(&self.slot);
            let show = runtime
                .show
                .as_ref()
                .ok_or_else(|| cloud_refusal("cloud-nothing-to-resume"))?;
            if show.control.transport_kind() != ControlKind::Web || show.record.is_test() {
                return Err(cloud_refusal("cloud-handoff-unsupported"));
            }
            if show.session_id.is_none() && runtime.talk.is_none() {
                return Err(cloud_refusal("cloud-not-on-air"));
            }
            let reclaim_host = runtime.held_connected_talk() && runtime.air_names_another_device();
            if !reclaim_host
                && runtime
                    .runner
                    .as_ref()
                    .and_then(|r| r.on_air.as_ref())
                    .is_some_and(|air| air.device_id.as_deref() != Some(&runtime.device.id))
            {
                return Err(cloud_refusal("cloud-not-on-air"));
            }
            (show.record.id.clone(), device, reclaim_host)
        };
        if reclaim_host {
            let token = bearer
                .as_deref()
                .ok_or_else(|| anyhow::Error::new(CloudApiError::Unauthorized))?;
            self.claim_talk_host(
                token,
                &show_id,
                Some(tokio::time::Instant::now() + crate::cloud_control_web::CONTROL_INTENT_BUDGET),
            )
            .await?;
        }
        {
            let mut runtime = lock(&self.slot);
            if runtime
                .show
                .as_ref()
                .is_none_or(|show| show.record.id != show_id)
            {
                return Err(cloud_refusal("cloud-not-on-air"));
            }
            // The isolated Stop lane can run while the POST is pending.
            runtime.stopped_by = Some(CloudStoppedBy::HandOff);
        }
        self.hooks.emit_from(&self.slot);
        // A failed POST must still leave viewers on the hold card.
        let posted = match bearer {
            Some(bearer) => self
                .web
                .hand_off(&bearer, &show_id, &device)
                .await
                .map_err(anyhow::Error::new),
            None => Err(anyhow::Error::new(CloudApiError::Unauthorized)),
        };
        self.stop_for_continuation(&show_id, CloudStoppedBy::HandOff)
            .await?;
        if posted.is_err() {
            lock(&self.slot).message = Some(
                "This computer stopped sending. Videorc Cloud could not confirm the hand-off."
                    .into(),
            );
            self.hooks.emit_from(&self.slot);
        }
        Ok(HandOffAnswer {
            ok: true,
            confirmed: posted.is_ok(),
        })
    }

    pub(crate) async fn stop_for_continuation(
        &self,
        show_id: &str,
        reason: CloudStoppedBy,
    ) -> Result<()> {
        let (session, talk) = {
            let mut runtime = lock(&self.slot);
            if runtime.continuation_stop_in_flight
                || runtime.show.as_ref().is_none_or(|s| s.record.id != show_id)
            {
                return Ok(());
            }
            runtime.continuation_stop_in_flight = true;
            runtime.stopped_by = Some(reason);
            runtime.destinations_generation.stop();
            runtime.feed_down_since = None;
            runtime.failed = None;
            (runtime.feeding_session(), runtime.talk.is_some())
        };
        // Must reach the renderer before the local stop event (D7).
        self.hooks.emit_from(&self.slot);
        let stopped = if session.is_some() || talk {
            match (self.hooks.stop)().await {
                Ok(()) | Err(CloudStopFailure::NoActiveSession) => Ok(()),
                Err(CloudStopFailure::Failed(message)) => Err(message),
            }
        } else {
            Ok(())
        };
        if talk && stopped.is_ok() {
            for slot in [
                crate::cloud_talk::CloudOverlaySlot::Card,
                crate::cloud_talk::CloudOverlaySlot::Takeover,
                crate::cloud_talk::CloudOverlaySlot::Hold,
            ] {
                for orientation in [
                    crate::cloud_talk::CloudOverlayOrientation::H,
                    crate::cloud_talk::CloudOverlayOrientation::V,
                ] {
                    let _ = self.clear_overlay(slot, orientation).await;
                }
            }
            self.forget_talk_show().await;
        }
        {
            let mut runtime = lock(&self.slot);
            runtime.continuation_stop_in_flight = false;
            if stopped.is_err() {
                // Nothing stopped: a later ordinary Stop keeps its normal intent.
                runtime.stopped_by = None;
                runtime.message =
                    Some("This computer could not stop sending. Try Stop again.".into());
            }
            if stopped.is_ok()
                && let Some(show) = runtime.show.as_mut().filter(|s| s.record.id == show_id)
            {
                show.session_id = None;
                show.resuming = false;
                show.destinations.clear();
                runtime.ending = false;
                runtime.keep_remembering(show_id);
            }
        }
        self.hooks.emit_from(&self.slot);
        stopped.map_err(anyhow::Error::msg)
    }

    /// The desktop's Stop (C4): end the show this session fed. The YouTube
    /// `complete` transition stays with the renderer, as today.
    pub async fn on_session_stopped(&self, session_id: &str, bearer: Option<String>) {
        let feeding = {
            let runtime = lock(&self.slot);
            runtime.feeding_session().as_deref() == Some(session_id)
        };
        if feeding && lock(&self.slot).stopped_by.is_some() {
            let mut runtime = lock(&self.slot);
            if let Some(show) = runtime.show.as_mut() {
                show.session_id = None;
                show.resuming = false;
            }
            drop(runtime);
            self.hooks.emit_from(&self.slot);
            return;
        }
        if feeding {
            // A Stop has no Retry End to show its error to: an end nobody
            // confirmed is settled by the launch check and the next Go Live,
            // which ask the web first (plan 222 review M1, D6).
            let _ = self.end_current_show_remembering(bearer).await;
            return;
        }
        // A failed cloud leg of this session (show gone) is settled by the stop.
        let cleared = lock(&self.slot).failed.take().is_some();
        if cleared {
            self.hooks.emit_from(&self.slot);
        }
    }

    /// End the current show: `show.end` on the socket, `POST …/end` on the
    /// web, both best effort, then Off. An end neither the runner's ack nor
    /// the web confirmed (a Stop while offline) keeps the show remembered
    /// (plan 222 review M1): the runner may still hold the platforms, so the
    /// next launch or Go Live asks the web about it before any direct leg.
    pub async fn end_current_show(&self, bearer: Option<String>) -> Result<CloudStatus> {
        self.end_current_show_unconfirmed(bearer, UnconfirmedEnd::KeepEnding)
            .await
    }

    /// End the show for a Stop or a failed hand-over, where no Retry End
    /// reaches the streamer: unconfirmed, the show leaves this runtime but
    /// stays remembered for the launch check and the next Go Live.
    pub(crate) async fn end_current_show_remembering(
        &self,
        bearer: Option<String>,
    ) -> Result<CloudStatus> {
        self.end_current_show_unconfirmed(bearer, UnconfirmedEnd::Remember)
            .await
    }

    async fn end_current_show_unconfirmed(
        &self,
        bearer: Option<String>,
        unconfirmed: UnconfirmedEnd,
    ) -> Result<CloudStatus> {
        let deadline =
            tokio::time::Instant::now() + crate::cloud_control_web::CONTROL_INTENT_BUDGET;
        let (show_id, tx, on_web_control) = {
            let mut runtime = lock(&self.slot);
            runtime.failed = None;
            let Some((show_id, on_web_control)) = runtime.show.as_ref().map(|show| {
                (
                    show.record.id.clone(),
                    show.control.transport_kind() == ControlKind::Web,
                )
            }) else {
                return Ok(runtime.status());
            };
            runtime.destinations_generation.stop();
            runtime.ending = true;
            (show_id, runtime.control_tx.clone(), on_web_control)
        };
        self.hooks.emit_from(&self.slot);
        let mut confirmed = false;
        if let Some(tx) = tx {
            let id = new_intent_id();
            confirmed = tx
                .intent(intent_frame(&id, "show.end"), id, END_ACK_TIMEOUT)
                .await
                .is_ok_and(|answer| {
                    !answer.as_ref().is_some_and(|body| {
                        body.get("ending").and_then(Value::as_bool) == Some(true)
                    })
                });
        }
        if let Some(bearer) = bearer {
            let destinations = lock(&self.slot).destinations_generation.clone();
            // On web control this request is the show's only end (the
            // intent above sends nothing), so it gets the route's one retry
            // (plan 234, wire section 2). On the socket it stays one try.
            let ended = if on_web_control {
                tokio::time::timeout_at(deadline, async {
                    let _stopping = destinations.stopping().await;
                    crate::cloud_control_web::with_one_cloud_retry_until(deadline, || {
                        self.web.end_show(&bearer, &show_id)
                    })
                    .await
                })
                .await
                .unwrap_or_else(|_| {
                    Err(CloudApiError::Transport(
                        "The cloud request timed out.".to_string(),
                    ))
                })
            } else {
                self.web.end_show(&bearer, &show_id).await
            };
            match ended {
                Ok(()) => confirmed = true,
                Err(error) => tracing::info!(
                    "Videorc Cloud end request failed (the runner's end stands): {error}"
                ),
            }
        }
        if !confirmed && unconfirmed == UnconfirmedEnd::KeepEnding {
            {
                let mut runtime = lock(&self.slot);
                runtime.ending = true;
                runtime.message = Some(
                    "Cloud output stop is unconfirmed; provider reconciliation remains pending."
                        .to_string(),
                );
                runtime.keep_remembering(&show_id);
            }
            self.hooks.emit_from(&self.slot);
            anyhow::bail!(
                "Videorc Cloud has not confirmed the end. Retry End; the show remains reserved."
            );
        }
        // Plan 224: the room goes with the show, and its camera comes back
        // before the slot forgets the talk state (`clear_show` drops it).
        self.forget_talk_show().await;
        let status = {
            let mut runtime = lock(&self.slot);
            runtime.clear_show(Some("ended-by-host".to_string()));
            if !confirmed {
                tracing::warn!(
                    show = %show_id,
                    "Videorc Cloud show end not confirmed by the runner or the web; the show stays remembered"
                );
                runtime.keep_remembering(&show_id);
            }
            runtime.status()
        };
        self.hooks.emit_from(&self.slot);
        Ok(status)
    }

    /// Plan 223 C3, D8: Reconnect one destination of a cloud show. The
    /// runner reads a `destinations.set` with one id as "start this leg over"
    /// (an upsert since C2: a running leg is untouched). Nothing else is
    /// sent, and no other platform notices.
    pub async fn reconnect_destination(&self, target_id: &str) -> Result<CloudStatus> {
        let id = new_intent_id();
        let (tx, frame) = {
            let runtime = lock(&self.slot);
            let Some(show) = runtime.show.as_ref() else {
                bail!("No cloud show is running.");
            };
            let Some(destination) = show
                .destinations
                .iter()
                .find(|destination| destination.id == target_id)
                .cloned()
            else {
                // A resumed show (C5b) keeps its keys on the runner; this
                // computer never got them back, so it cannot re-send one.
                if show.destinations.is_empty() {
                    bail!(
                        "Videorc Cloud holds this show's keys from before the restart, so this computer can't reconnect one destination. End the livestream and go live again."
                    );
                }
                bail!("That destination is not part of this show.");
            };
            let Some(tx) = runtime.control_tx.clone() else {
                bail!("Videorc Cloud is not connected right now.");
            };
            let frame = destinations_set_frame(&id, std::slice::from_ref(&destination), false);
            let frame = if matches!(tx, ControlHandle::Web(_)) {
                runtime.destinations_generation.stamp(frame)
            } else {
                frame
            };
            (tx, frame)
        };
        if let Err(problem) = tx.intent(frame, id, ACK_TIMEOUT).await {
            if problem.contains("destination-changed") {
                bail!(
                    "This computer's saved stream key does not match the live show. Use the same key to reconnect this destination."
                );
            }
            bail!("Videorc Cloud did not take the reconnect: {problem}");
        }
        Ok(lock(&self.slot).status())
    }

    /// C5: at launch, ask the web for a live show and keep it as resumable.
    /// Connects the control socket so the hold timer shows on the banner.
    /// Runs again after every successful entitlement refresh until the web
    /// has answered once for this sign-in (plan 222 review L4,
    /// `launch_check_due`); two at once are one.
    pub async fn detect_current_show(&self, bearer: &str) -> Result<CloudStatus> {
        let cleanup_generation = {
            let mut runtime = lock(&self.slot);
            runtime.last_discovery = Some(tokio::time::Instant::now());
            if runtime.launch_check_in_flight {
                return Ok(runtime.status());
            }
            runtime.launch_check_in_flight = true;
            runtime.failed_room_cleanup_generation
        };
        let _in_flight = LaunchCheckInFlight(self.slot.clone());
        let current = self
            .web
            .current_show(bearer)
            .await
            .map_err(anyhow::Error::new)?;
        self.hold_current_show(bearer, current, cleanup_generation)
            .await
    }

    /// What `GET current` answered, held: an open show becomes resumable and
    /// its socket connects; no open show means nothing is left to remember.
    async fn hold_current_show(
        &self,
        bearer: &str,
        current: CurrentShowResponse,
        cleanup_generation: u64,
    ) -> Result<CloudStatus> {
        let pending_end = {
            let mut runtime = lock(&self.slot);
            if runtime.failed_room_cleanup_generation != cleanup_generation {
                // A no-show (or different-show) response requested before
                // cleanup began cannot release its barrier or finish detection.
                bail!("The cloud room changed while checking it. Try again.");
            }
            let pending_end = runtime.failed_room_open_end.clone();
            if let Some(show_id) = pending_end.as_deref()
                && current
                    .show
                    .as_ref()
                    .is_some_and(|show| show.id == show_id && show.status != "ended")
            {
                pending_end
            } else {
                // This request began after cleanup: absence is fresh evidence.
                runtime.failed_room_open_end = None;
                runtime.failed_room_end_in_flight = false;
                runtime.launch_checked = true;
                None
            }
        };
        if let Some(show_id) = pending_end {
            self.retry_failed_room_end(bearer, &show_id);
            bail!("The previous room is still closing. Try again.");
        }
        let Some(show) = current.show.filter(|show| show.status != "ended") else {
            // Plan 234 (wire section 3, the 401 row): a show on web control
            // whose poll a refused sign-in stopped, and that ended before
            // this sign-in. No poll is left to see its end, so the web's
            // answer settles it here, as a poll would have.
            let held_without_poll = |runtime: &CloudShowRuntime| {
                runtime.control_tx.is_none()
                    && runtime
                        .show
                        .as_ref()
                        .is_some_and(|held| held.control.transport_kind() == ControlKind::Web)
            };
            if held_without_poll(&lock(&self.slot)) {
                self.forget_talk_show().await;
                {
                    let mut runtime = lock(&self.slot);
                    if runtime.failed_room_cleanup_generation != cleanup_generation {
                        bail!("The cloud room changed while checking it. Try again.");
                    }
                    if held_without_poll(&runtime) {
                        mark_show_gone(
                            &mut runtime,
                            "show-gone",
                            "Videorc Cloud no longer has this show.",
                        );
                    }
                }
                self.hooks.emit_from(&self.slot);
                return Ok(lock(&self.slot).status());
            }
            let forgot = {
                let mut runtime = lock(&self.slot);
                if runtime.failed_room_cleanup_generation != cleanup_generation {
                    bail!("The cloud room changed while checking it. Try again.");
                }
                let forget = runtime.show.is_none() && runtime.remembered_show.is_some();
                if forget {
                    runtime.forget_remembered_show();
                }
                forget
            };
            if forgot {
                self.hooks.emit_from(&self.slot);
            }
            return Ok(lock(&self.slot).status());
        };
        let Some(control) = current.control else {
            bail!("Videorc Cloud reported a live show without a control token.");
        };
        // `Err` carries the generation of a fed show whose poll starts again.
        let generation = 'held: {
            let mut runtime = lock(&self.slot);
            if runtime.failed_room_cleanup_generation != cleanup_generation
                || runtime.failed_room_open_end.as_deref() == Some(&show.id)
            {
                // Recheck under the adoption lock in case cleanup began on
                // another executor thread after the check above.
                runtime.launch_checked = false;
                bail!("The previous room is still closing. Try again.");
            }
            if runtime
                .show
                .as_ref()
                .is_some_and(|active| active.session_id.is_some())
                || runtime.talk.is_some()
            {
                // A session is feeding a show right now, or this desktop
                // holds the show's room (plan 224): never replace it. The
                // re-run launch check (L4) may answer after a room opened,
                // and replacing the show would supersede the room's socket
                // and forget its handed-over destinations.
                //
                // Plan 234 (wire section 3, the 401 row): one thing it may
                // still give that show is its poll back. A refused sign-in
                // stopped the poll and left the show held; this is the
                // launch check of the sign-in that followed.
                let poll_stopped = runtime.control_tx.is_none()
                    && control.transport_kind() == ControlKind::Web
                    && runtime
                        .show
                        .as_ref()
                        .is_some_and(|active| active.record.id == show.id);
                if !poll_stopped {
                    return Ok(runtime.status());
                }
                break 'held Err(runtime.generation);
            }
            runtime.failed = None;
            runtime.runner = Some(RunnerState {
                on_air: current.on_air.clone(),
                ..RunnerState::default()
            });
            runtime.show = Some(ActiveShow {
                record: show.clone(),
                control: control.clone(),
                ingest: current.ingest,
                session_id: None,
                destinations: Vec::new(),
                handed_over: false,
                hold_image_png_base64: None,
                resuming: false,
            });
            Ok(runtime.bump_generation())
        };
        let generation = match generation {
            Ok(generation) => generation,
            Err(held) => {
                self.poll_fed_show_again(bearer, show.id, control, held)
                    .await;
                return Ok(lock(&self.slot).status());
            }
        };
        self.hooks.emit_from(&self.slot);
        match self.open_control(bearer, &show.id, &control).await {
            Ok((transport, welcome)) => {
                // L1: a Resume or Go Live that bound the show meanwhile owns
                // the socket; this one closes instead of displacing it.
                if let Err(mut transport) = install_control_loop_unless_claimed(
                    self,
                    bearer.to_string(),
                    control,
                    show.id,
                    transport,
                    welcome,
                    generation,
                ) {
                    transport.close().await;
                }
            }
            Err(HelloFailure::NoSuchShow) => {
                let mut runtime = lock(&self.slot);
                if runtime.generation == generation {
                    runtime.clear_show(Some("show-gone".to_string()));
                }
            }
            Err(_) => {
                // Stay resumable and unconnected; Resume will connect again.
            }
        }
        self.hooks.emit_from(&self.slot);
        Ok(lock(&self.slot).status())
    }

    /// Plan 234: the poll of a show on web control that a session still
    /// feeds, started again with this sign-in. Nothing of the show changes:
    /// its session, its destinations and its hand-over stay, and no
    /// destination is sent. A poll that cannot start leaves the show as it
    /// was; the next launch check tries again.
    async fn poll_fed_show_again(
        &self,
        bearer: &str,
        show_id: String,
        control: ShowControl,
        generation: u64,
    ) {
        let Ok((transport, first)) = self.open_control(bearer, &show_id, &control).await else {
            // Unknown: the show stays held, and the next sign-in's launch
            // check tries again.
            lock(&self.slot).launch_checked = false;
            return;
        };
        match install_control_loop_inner(
            self,
            bearer.to_string(),
            control,
            show_id,
            transport,
            first,
            Some(InstallOnlyWhile::Uncontrolled(generation)),
        ) {
            Ok(_) => self.hooks.emit_from(&self.slot),
            Err(mut transport) => transport.close().await,
        }
    }

    /// `GET /api/cloud/allowance` for the Destinations page.
    pub async fn refresh_allowance(&self, bearer: &str) -> Result<CloudStatus> {
        let allowance = self
            .web
            .allowance(bearer)
            .await
            .map_err(anyhow::Error::new)?;
        {
            let mut runtime = lock(&self.slot);
            runtime.replace_allowance(Some(allowance));
        }
        self.hooks.emit_from(&self.slot);
        Ok(lock(&self.slot).status())
    }
}

// --- App glue (the production context) -------------------------------------

/// The hold image as the runner takes it: PNG, base64. The takeover screen is
/// re-encoded when it is not already a PNG.
pub fn hold_image_png_base64(screen_path: &str) -> Result<String> {
    use base64::Engine as _;
    let bytes = std::fs::read(screen_path)
        .with_context(|| format!("Could not read the hold image at {screen_path}"))?;
    let png = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        bytes
    } else {
        let decoded = image::load_from_memory(&bytes).context("The hold image did not decode.")?;
        let mut out = std::io::Cursor::new(Vec::new());
        decoded
            .write_to(&mut out, image::ImageFormat::Png)
            .context("The hold image could not be re-encoded as PNG.")?;
        out.into_inner()
    };
    if png.len() > HOLD_IMAGE_MAX_BYTES {
        bail!(
            "The hold image is {} bytes; the runner takes at most {HOLD_IMAGE_MAX_BYTES}.",
            png.len()
        );
    }
    Ok(base64::engine::general_purpose::STANDARD.encode(png))
}

// --- Test cloud (C6b) ---------------------------------------------------------
//
// "Test Videorc Cloud" on the Destinations page: a 10-second private test
// against a runner with no platforms, so a streamer learns before the show
// whether the cloud works from this connection and whether the upload keeps
// up with the stream quality. The web's `kind: "test"` show is capped at 30 s
// on the node, costs no cloud hours and is never offered for resume. The test
// never touches the Studio's session or the slot's show: it has its own
// socket, its own FFmpeg children (behind `CloudTestPusher`) and reports
// through `CloudStatus.test`. A Go Live or a Resume ends a running test first,
// because the web allows one open show per account; any other start stops it
// without waiting (`signal_test_cancel`), because the session needs the upload.

/// How long the test pushes video.
pub const TEST_PUSH_SECONDS: u64 = 10;
/// Past this the push phase is abandoned: a stalled push or a silent runner.
const TEST_DEADLINE: Duration = Duration::from_secs(45);
/// A feed that carried less than this share of its target is too slow.
pub const TEST_UPLOAD_OK_RATIO: f64 = 0.85;
/// A cancel waits this long for the test task to end its show and exit.
const TEST_CANCEL_WAIT: Duration = Duration::from_secs(10);

/// `cloud.selftest.run`: the outputs from the user's stream settings (the shape a
/// show would be created with) and the FFmpeg the smokes may point at.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudTestParams {
    pub outputs: Vec<CloudTestOutput>,
    #[serde(default)]
    pub ffmpeg_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudTestOutput {
    pub orientation: StreamOutputOrientation,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_kbps: u32,
}

/// What one output's push came to when its FFmpeg exited.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestPushOutcome {
    /// FFmpeg ran the whole push and exited 0.
    pub ok: bool,
    /// FFmpeg refused the node's certificate (C1c): the test's hardest "no".
    pub certificate_failed: bool,
    /// The last FFmpeg lines, with the key redacted, for the log.
    pub detail: Option<String>,
}

pub type TestPushFuture = Pin<Box<dyn Future<Output = Result<TestPushOutcome>> + Send>>;

/// Pushes synthetic video and audio at one output's shape to its ingest for
/// `seconds`, checking the node's certificate like a show's feed (C1c).
/// `recording.rs` implements it with the app's FFmpeg; the tests use a fake.
/// A push stops when `cancel` turns true and never outlives its future:
/// whatever it spawns, it kills through the child handle it holds, never a
/// process scan.
pub trait CloudTestPusher: Send + Sync {
    fn push(
        &self,
        ingest: ShowIngest,
        output: ShowOutputSpec,
        seconds: u64,
        cancel: watch::Receiver<bool>,
    ) -> TestPushFuture;
}

/// Why `cloud.selftest.run` did not start: an RPC error code and its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudTestRefusal {
    SignedOut,
    NotEntitled,
    ShowLive,
    Running,
    NoOutputs,
}

impl CloudTestRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::SignedOut => "cloud-signed-out",
            Self::NotEntitled => "cloud-not-entitled",
            Self::ShowLive => "cloud-test-show-live",
            Self::Running => "cloud-test-running",
            Self::NoOutputs => "cloud-test-no-outputs",
        }
    }
}

impl std::fmt::Display for CloudTestRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SignedOut => write!(f, "Sign in to use Videorc Cloud."),
            Self::NotEntitled => write!(f, "Videorc Cloud comes with Videorc Premium."),
            Self::ShowLive => write!(f, "A show is live through Videorc Cloud. End it first."),
            Self::Running => write!(f, "A Videorc Cloud test is already running."),
            Self::NoOutputs => write!(
                f,
                "The test needs the stream quality of at least one output."
            ),
        }
    }
}

impl std::error::Error for CloudTestRefusal {}

/// Resolves once the test is canceled, or once its task is gone (the sender
/// dropped). Returns nothing, so no borrow of the channel outlives an await:
/// a `wait_for` guard inside `select!` would make the pushers' futures
/// `!Send`.
pub async fn wait_canceled(cancel: &mut watch::Receiver<bool>) {
    loop {
        let canceled = *cancel.borrow();
        if canceled {
            return;
        }
        if cancel.changed().await.is_err() {
            return;
        }
    }
}

fn orientation_id(orientation: StreamOutputOrientation) -> String {
    match orientation {
        StreamOutputOrientation::Horizontal => "horizontal".to_string(),
        StreamOutputOrientation::Vertical => "vertical".to_string(),
    }
}

/// The web refused the test show: its reason in the renderer's vocabulary.
fn test_result_from_api_error(
    error: CloudApiError,
    uploads: Vec<CloudTestUpload>,
) -> CloudTestResult {
    let (reason, reset_at) = match &error {
        CloudApiError::NotEntitled => (CloudTestReason::NotEntitled, None),
        CloudApiError::ShowLive(_) => (CloudTestReason::ShowLive, None),
        CloudApiError::HoursUsedUp { reset_at } => (CloudTestReason::NoHours, reset_at.clone()),
        CloudApiError::TestLimit { reset_at } | CloudApiError::ShowLimit { reset_at } => {
            (CloudTestReason::Limit, reset_at.clone())
        }
        CloudApiError::Disabled => (CloudTestReason::Off, None),
        CloudApiError::Full => (CloudTestReason::Full, None),
        CloudApiError::NodeUnreachable | CloudApiError::Transport(_) => {
            (CloudTestReason::CantReach, None)
        }
        CloudApiError::Other { status, .. } if *status >= 500 => (CloudTestReason::CantReach, None),
        // Plan 224: a test never creates a talk show; these never reach it.
        CloudApiError::GuestHoursUsedUp { reset_at } => (CloudTestReason::Failed, reset_at.clone()),
        CloudApiError::RoomsUnavailable
        | CloudApiError::Quality
        | CloudApiError::Unauthorized
        | CloudApiError::Other { .. } => (CloudTestReason::Failed, None),
    };
    CloudTestResult {
        ok: false,
        reason: Some(reason),
        message: Some(error.to_string()),
        time_to_live_ms: None,
        uploads,
        reset_at,
        node_id: None,
        region: None,
        handshake_ms: None,
    }
}

/// The middle reading: the first poll after connecting covers a partial
/// window and a stalled link gives a low tail, so neither the max nor the
/// mean says what the link held.
fn median_kbps(samples: &[u32]) -> Option<u32> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    Some(sorted[sorted.len() / 2])
}

/// What the feed had to carry: the video at its bitrate and the audio.
fn test_upload_target_total_kbps(output: &ShowOutputSpec) -> u32 {
    output.video_kbps.saturating_add(output.audio_kbps)
}

/// The verdict on what the runner saw, pure so every rule is a test: the
/// certificate first (nothing else is trusted after it), then a push that
/// never ran (no FFmpeg, an ingest this computer can't stream to: this
/// computer's fault, not the network's), then a feed that never arrived, then
/// a show the runner ended, then a slow upload, then any push that did not
/// run clean.
fn test_verdict(input: TestVerdictInput<'_>) -> CloudTestResult {
    let uploads: Vec<CloudTestUpload> = input
        .outputs
        .iter()
        .map(|output| CloudTestUpload {
            orientation: orientation_id(output.orientation),
            target_kbps: output.video_kbps,
            measured_kbps: input
                .samples
                .get(&orientation_id(output.orientation))
                .and_then(|samples| median_kbps(samples)),
        })
        .collect();
    let detail = input
        .outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Ok(outcome) => outcome.detail.clone(),
            Err(error) => Some(format!("{error:#}")),
        })
        .collect::<Vec<_>>()
        .join(" | ");
    let detail = (!detail.is_empty()).then_some(detail);
    let mut result = CloudTestResult {
        ok: false,
        reason: None,
        message: detail.clone(),
        time_to_live_ms: input.time_to_live_ms,
        uploads: uploads.clone(),
        reset_at: None,
        node_id: None,
        region: None,
        handshake_ms: None,
    };
    if input.outcomes.iter().any(|outcome| {
        outcome
            .as_ref()
            .is_ok_and(|outcome| outcome.certificate_failed)
    }) {
        result.reason = Some(CloudTestReason::Certificate);
        return result;
    }
    if input.outcomes.iter().any(Result::is_err) {
        result.reason = Some(CloudTestReason::Failed);
        return result;
    }
    if input.time_to_live_ms.is_none() {
        result.reason = Some(CloudTestReason::NoFeed);
        return result;
    }
    if let Some(end_reason) = input.ended_by_runner {
        result.reason = Some(CloudTestReason::Failed);
        result.message = Some(format!("the runner ended the test show: {end_reason}"));
        return result;
    }
    // A feed the runner saw live but never measured (its readings come from
    // the node's own ingest) is unmeasured, never slow: the renderer says so
    // rather than blame the upload.
    let slow = input.outputs.iter().zip(&uploads).any(|(output, upload)| {
        let floor =
            (f64::from(test_upload_target_total_kbps(output)) * TEST_UPLOAD_OK_RATIO) as u32;
        upload
            .measured_kbps
            .is_some_and(|measured| measured < floor)
    });
    if slow {
        result.reason = Some(CloudTestReason::TooSlow);
        return result;
    }
    let clean = !input.timed_out
        && input
            .outcomes
            .iter()
            .all(|outcome| outcome.as_ref().is_ok_and(|outcome| outcome.ok));
    if !clean {
        result.reason = Some(CloudTestReason::Failed);
        if input.timed_out {
            result.message = Some("the test did not finish in time".to_string());
        }
        return result;
    }
    result.ok = true;
    result.message = None;
    result
}

struct TestVerdictInput<'a> {
    outputs: &'a [ShowOutputSpec],
    /// The runner's feed readings during the push, by orientation.
    samples: &'a HashMap<String, Vec<u32>>,
    outcomes: &'a [Result<TestPushOutcome>],
    time_to_live_ms: Option<u64>,
    ended_by_runner: Option<String>,
    timed_out: bool,
}

impl<W: CloudWebApi, C: ControlConnector> CloudShowContext<W, C> {
    /// Start the test and answer at once; the task reports through
    /// `cloud.state` (`CloudStatus.test`). The caller refuses while a session
    /// runs; this refuses while a show is live or resumable or a test runs.
    pub fn start_test(
        &self,
        bearer: Option<String>,
        outputs: Vec<ShowOutputSpec>,
        pusher: Arc<dyn CloudTestPusher>,
    ) -> std::result::Result<CloudStatus, CloudTestRefusal> {
        let Some(bearer) = bearer else {
            return Err(CloudTestRefusal::SignedOut);
        };
        if outputs.is_empty() {
            return Err(CloudTestRefusal::NoOutputs);
        }
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (started_at, hold_max_seconds) = {
            let mut runtime = lock(&self.slot);
            if !runtime.entitlement.entitled() {
                return Err(CloudTestRefusal::NotEntitled);
            }
            if runtime.show.is_some() {
                return Err(CloudTestRefusal::ShowLive);
            }
            if runtime.test_run.is_some() {
                return Err(CloudTestRefusal::Running);
            }
            let started_at = now_rfc3339();
            runtime.test = Some(CloudTestStatus {
                phase: CloudTestPhase::Creating,
                started_at: started_at.clone(),
                result: None,
            });
            runtime.test_run = Some(cancel_tx);
            (started_at, runtime.settings.hold_max_seconds)
        };
        let run = CloudTestRun {
            context: self.clone(),
            bearer,
            outputs,
            hold_max_seconds,
            pusher,
            cancel: cancel_rx,
            started_at,
            started: tokio::time::Instant::now(),
        };
        tokio::spawn(run.run());
        let status = lock(&self.slot).status();
        self.hooks.emit_from(&self.slot);
        Ok(status)
    }

    /// Ends a running test and waits for its task to leave: a Go Live or a
    /// Resume needs the account's one open show for itself. The result of a
    /// canceled test is dropped, not shown.
    pub async fn cancel_test(&self) {
        if !lock(&self.slot).signal_test_cancel() {
            return;
        }
        let deadline = tokio::time::Instant::now() + TEST_CANCEL_WAIT;
        while lock(&self.slot).test_running() {
            if tokio::time::Instant::now() >= deadline {
                tracing::warn!("The Videorc Cloud test did not stop in time; starting anyway.");
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

/// One test, on its own task: create the show, connect, push, read the
/// runner's state frames, end the show, judge.
struct CloudTestRun<W: CloudWebApi, C: ControlConnector> {
    context: CloudShowContext<W, C>,
    bearer: String,
    outputs: Vec<ShowOutputSpec>,
    hold_max_seconds: u32,
    pusher: Arc<dyn CloudTestPusher>,
    cancel: watch::Receiver<bool>,
    started_at: String,
    started: tokio::time::Instant,
}

impl<W: CloudWebApi, C: ControlConnector> CloudTestRun<W, C> {
    fn set_phase(&self, phase: CloudTestPhase) {
        {
            let mut runtime = lock(&self.context.slot);
            if let Some(test) = runtime.test.as_mut() {
                test.phase = phase;
            }
        }
        self.context.hooks.emit_from(&self.context.slot);
    }

    fn uploads(&self) -> Vec<CloudTestUpload> {
        self.outputs
            .iter()
            .map(|output| CloudTestUpload {
                orientation: orientation_id(output.orientation),
                target_kbps: output.video_kbps,
                measured_kbps: None,
            })
            .collect()
    }

    fn failed(&self, reason: CloudTestReason, message: String) -> CloudTestResult {
        CloudTestResult {
            ok: false,
            reason: Some(reason),
            message: Some(message),
            time_to_live_ms: None,
            uploads: self.uploads(),
            reset_at: None,
            node_id: None,
            region: None,
            handshake_ms: None,
        }
    }

    async fn run(mut self) {
        let result = self.run_inner().await;
        if let Some(result) = &result {
            match &result.reason {
                None => tracing::info!(
                    "Videorc Cloud test passed: live in {:?} ms, uploads {:?}",
                    result.time_to_live_ms,
                    result.uploads
                ),
                Some(reason) => tracing::info!(
                    "Videorc Cloud test failed ({reason:?}): {}",
                    result.message.as_deref().unwrap_or("no detail")
                ),
            }
        }
        {
            let mut runtime = lock(&self.context.slot);
            runtime.test_run = None;
            // A canceled test shows nothing: Go Live took its place.
            runtime.test = result.map(|result| CloudTestStatus {
                phase: CloudTestPhase::Done,
                started_at: self.started_at.clone(),
                result: Some(result),
            });
        }
        self.context.hooks.emit_from(&self.context.slot);
    }

    /// The test show, or `None` when the test was canceled. A test still open
    /// on the web (a crashed desktop's) would read as a live show nobody can
    /// see, so it is ended and the create tried once more.
    async fn create(
        &self,
        request: &CreateShowRequest,
    ) -> Option<std::result::Result<CreateShowResponse, CloudApiError>> {
        let mut cancel = self.cancel.clone();
        let first = tokio::select! {
            created = self.context.web.create_show(&self.bearer, request) => created,
            _ = wait_canceled(&mut cancel) => return None,
        };
        match first {
            Err(CloudApiError::ShowLive(Some(live))) if live.is_test() => {
                let _ = self.context.web.end_show(&self.bearer, &live.id).await;
                tokio::select! {
                    created = self.context.web.create_show(&self.bearer, request) => Some(created),
                    _ = wait_canceled(&mut cancel) => None,
                }
            }
            other => Some(other),
        }
    }

    /// `None` when the test was canceled.
    async fn run_inner(&mut self) -> Option<CloudTestResult> {
        // 1. The show: `kind: "test"`, the same outputs a show would carry.
        let request = CreateShowRequest {
            device: self.context.request_device().await,
            kind: "test".to_string(),
            outputs: self.outputs.clone(),
            hold_max_seconds: self.hold_max_seconds,
            client: client_info(),
            preferred_region: None,
            room: None,
        };
        let created = match self.create(&request).await? {
            Ok(created) => created,
            Err(error) => return Some(test_result_from_api_error(error, self.uploads())),
        };
        if let Some(allowance) = created.allowance.clone() {
            lock(&self.context.slot).replace_allowance(Some(allowance));
        }
        let show_id = created.show.id.clone();
        // From here the show ends whatever happens below.
        let outcome = self.run_show(&created).await;
        self.set_phase(CloudTestPhase::Ending);
        if let Err(error) = self.context.web.end_show(&self.bearer, &show_id).await {
            tracing::info!(
                "Videorc Cloud test end request failed (the node's cap stands): {error}"
            );
        }
        outcome
    }

    async fn run_show(&mut self, created: &CreateShowResponse) -> Option<CloudTestResult> {
        // 2. The control transport, so the show's own view of the feed is
        //    the measure: the runner's on the socket, the ingress's state on
        //    web control (plan 234 D16).
        self.set_phase(CloudTestPhase::Connecting);
        let mut cancel = self.cancel.clone();
        let connected = tokio::select! {
            connected = self.context.open_control(&self.bearer, &created.show.id, &created.control) => connected,
            _ = wait_canceled(&mut cancel) => return None,
        };
        let (mut transport, welcome) = match connected {
            Ok(connected) => connected,
            Err(failure) => {
                let message = match failure {
                    HelloFailure::BadToken => "the node refused the show token".to_string(),
                    HelloFailure::NoSuchShow => "the node does not know the show".to_string(),
                    HelloFailure::Transport(message) => message,
                };
                return Some(self.failed(CloudTestReason::CantReach, message));
            }
        };

        // 3. The push: one FFmpeg per output, to the ingest of its orientation.
        self.set_phase(CloudTestPhase::Pushing);
        let mut pushes = tokio::task::JoinSet::new();
        for output in &self.outputs {
            let Some(ingest) = created
                .ingest
                .iter()
                .find(|entry| entry.orientation == output.orientation)
            else {
                let _ = transport.close().await;
                return Some(self.failed(
                    CloudTestReason::Failed,
                    format!(
                        "the show has no {} ingest",
                        orientation_id(output.orientation)
                    ),
                ));
            };
            pushes.spawn(self.pusher.push(
                ingest.clone(),
                output.clone(),
                TEST_PUSH_SECONDS,
                self.cancel.clone(),
            ));
        }
        let mut samples: HashMap<String, Vec<u32>> = HashMap::new();
        let mut live_at: Option<tokio::time::Instant> = None;
        let mut observe = |state: &RunnerState| {
            for feed in &state.feeds {
                if feed.connected
                    && let Some(kbps) = feed.kbps
                    && kbps > 0
                {
                    samples
                        .entry(feed.orientation.clone())
                        .or_default()
                        .push(u32::try_from(kbps).unwrap_or(u32::MAX));
                }
            }
            if state.phase == "live" && live_at.is_none() {
                live_at = Some(tokio::time::Instant::now());
            }
        };
        observe(&welcome);
        let mut outcomes: Vec<Result<TestPushOutcome>> = Vec::new();
        let mut ended_by_runner = None;
        let mut canceled = false;
        let mut timed_out = false;
        let mut ping = tokio::time::interval(PING_INTERVAL);
        ping.tick().await;
        // Only a socket is pinged. On web control the branch is off, so a
        // tick never drops a state poll that is in flight.
        let pings = transport.pings();
        let deadline = tokio::time::sleep(TEST_DEADLINE);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                joined = pushes.join_next() => match joined {
                    Some(joined) => {
                        outcomes.push(joined.unwrap_or_else(|error| Err(anyhow::anyhow!("{error}"))));
                        if pushes.is_empty() {
                            break;
                        }
                    }
                    None => break,
                },
                state = transport.next_state() => match state {
                    Err(reason) => {
                        ended_by_runner.get_or_insert(reason);
                        break;
                    }
                    Ok(state) => {
                        observe(&state);
                        if state.phase == "ended" {
                            ended_by_runner = Some(
                                state.end_reason.clone().unwrap_or_else(|| "ended".to_string()),
                            );
                            break;
                        }
                    }
                },
                _ = ping.tick(), if pings => transport.ping().await,
                _ = wait_canceled(&mut cancel) => {
                    canceled = true;
                    break;
                }
                _ = &mut deadline => {
                    timed_out = true;
                    break;
                }
            }
        }
        // Whichever branch broke the loop, a cancel is a cancel: a pusher that
        // saw it first may have ended the loop as the last push.
        let canceled = canceled || *cancel.borrow();
        if canceled {
            // The pushers watch the same cancel: a moment to kill their FFmpeg
            // by its PID and report, before whatever is left is dropped.
            let grace = tokio::time::sleep(Duration::from_secs(5));
            tokio::pin!(grace);
            loop {
                tokio::select! {
                    joined = pushes.join_next() => match joined {
                        Some(joined) => outcomes
                            .push(joined.unwrap_or_else(|error| Err(anyhow::anyhow!("{error}")))),
                        None => break,
                    },
                    _ = &mut grace => break,
                }
            }
        }
        // Whatever is still pushing dies with its future (kill_on_drop).
        pushes.shutdown().await;

        // 4. The show ends on the socket; the web's end follows in the
        //    caller, and on web control it is the only one.
        transport.end_show().await;
        transport.close().await;
        if canceled {
            return None;
        }

        // 5. The verdict.
        Some(test_verdict(TestVerdictInput {
            outputs: &self.outputs,
            samples: &samples,
            outcomes: &outcomes,
            time_to_live_ms: live_at.map(|at| {
                u64::try_from(at.duration_since(self.started).as_millis()).unwrap_or(u64::MAX)
            }),
            ended_by_runner,
            timed_out,
        }))
    }
}

/// Reads frames until the ack for `id` or the timeout; other frames are
/// state and are dropped (the test is over).
async fn await_ack<T: ControlTransport>(
    transport: &mut T,
    id: &str,
    timeout: Duration,
) -> std::result::Result<(), String> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let frame = tokio::time::timeout_at(deadline, transport.recv())
            .await
            .map_err(|_| "the runner did not acknowledge in time".to_string())?;
        match frame {
            None | Some(ControlFrameIn::Closed { .. }) => {
                return Err("the control socket closed".to_string());
            }
            Some(ControlFrameIn::Text(text)) => {
                if let Ok(RunnerFrame::Ack {
                    id: ack_id,
                    ok,
                    error,
                    ..
                }) = serde_json::from_str::<RunnerFrame>(&text)
                    && ack_id == id
                {
                    return if ok {
                        Ok(())
                    } else {
                        Err(error.unwrap_or_else(|| "refused".to_string()))
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Plan 249 S26: the lifecycle guards read the room as live activity:
    /// on air, or recording while off air, unless another device holds it.
    #[test]
    fn a_cloud_room_on_air_or_recording_is_live_activity_for_the_guards() {
        let mut status = CloudShowRuntime::default().status();
        assert_eq!(status.room_activity(), None);
        let room = |live: bool| -> crate::cloud_talk::CloudRoomStatus {
            serde_json::from_value(json!({
                "phase": "open", "doorOpen": false, "declinedCount": 0,
                "stage": {"layout": "solo", "onStage": []}, "hostAway": false,
                "connected": true, "client": "connected", "returnEnabled": false,
                "stageSet": true, "live": live
            }))
            .unwrap()
        };
        status.room = Some(room(true));
        assert_eq!(status.room_activity(), Some("Your cloud room is live."));
        status.room = Some(room(false));
        assert_eq!(status.room_activity(), None);
        status.recording = Some(
            serde_json::from_value(json!({ "active": true, "seconds": 3, "bytes": 0 })).unwrap(),
        );
        assert_eq!(
            status.room_activity(),
            Some("Your cloud room is recording.")
        );
        // Handed off or taken over: this computer holds nothing any more.
        status.stopped_by = Some(CloudStoppedBy::TakenOver);
        assert_eq!(status.room_activity(), None);
    }

    const YOUTUBE_KEY: &str = "ytkey-SECRET-0f3a9b";
    const TWITCH_KEY: &str = "live_12345_SECRETtwitch";
    /// The C1b stream key: the feed's path, the ingest key in its query.
    const INGEST_KEY: &str = "sh_abc-h?key=ingestSECRET";
    /// The show's SRT passphrase (C1b): 32 base62, in every `srt` block.
    const SRT_PASSPHRASE: &str = "srtSECRETpassphrase0123456789abc";
    const TOKEN: &str = "vcs1.eyJ2IjoxfQ.sigSECRET";
    /// Plan 224: the LiveKit host token the create answers with.
    const HOST_TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.hostSECRETlivekit.sig";

    fn destinations() -> Vec<HandoverDestination> {
        vec![
            HandoverDestination {
                broadcast_id: None,
                id: "youtube-main".to_string(),
                platform: "youtube".to_string(),
                label: "YouTube".to_string(),
                orientation: "horizontal".to_string(),
                url: format!("rtmps://a.rtmp.youtube.com/live2/{YOUTUBE_KEY}"),
            },
            HandoverDestination {
                broadcast_id: None,
                id: "twitch-main".to_string(),
                platform: "twitch".to_string(),
                label: "Twitch".to_string(),
                orientation: "horizontal".to_string(),
                url: format!("rtmp://live.twitch.tv/app/{TWITCH_KEY}"),
            },
        ]
    }

    fn created() -> CreateShowResponse {
        CreateShowResponse {
            show: ShowRecord {
                output_profile: None,
                id: "sh_abc".to_string(),
                status: "ready".to_string(),
                kind: "solo".to_string(),
                node_id: "eu-hel-1".to_string(),
                created_at: Some("2026-10-16T10:00:00Z".to_string()),
                expires_at: Some("2026-10-16T22:30:00Z".to_string()),
                region: None,
                end_reason: None,
            },
            ingest: vec![ShowIngest {
                orientation: StreamOutputOrientation::Horizontal,
                server_url: "rtmps://eu-hel-1.live.videorc.com:1936/live".to_string(),
                stream_key: INGEST_KEY.to_string(),
            }],
            control: ShowControl {
                url: "wss://eu-hel-1.live.videorc.com:9443/v1/shows/sh_abc/control".to_string(),
                token: TOKEN.to_string(),
                kind: None,
            },
            allowance: Some(AiCapabilitiesCloud {
                enabled: true,
                seconds_per_month: 36_000,
                seconds_used: 1_200,
                ..AiCapabilitiesCloud::default()
            }),
            room: None,
            invite: None,
            limits: None,
            features: crate::cloud_talk::RoomFeatures::default(),
        }
    }

    /// C1b (Wire shape, 2026-10-20): the web hands the node's pairs over as
    /// they are, so a create answer carries an `srt` block per pair and the
    /// ingest key in the stream key's query. A desktop that feeds RTMPS reads
    /// that answer, keeps the stream key whole for `{serverUrl}/{streamKey}`,
    /// and its Debug shows neither the key nor the passphrase.
    #[test]
    fn a_c1b_create_answer_parses_and_its_debug_shows_no_secret() {
        let answer: CreateShowResponse = serde_json::from_value(json!({
            "show": {
                "id": "sh_abc", "status": "ready", "kind": "solo", "nodeId": "eu-hel-1",
                "createdAt": "2026-10-20T10:00:00Z", "expiresAt": "2026-10-20T22:30:00Z"
            },
            "ingest": [{
                "orientation": "horizontal",
                "serverUrl": "rtmps://eu-hel-1.live.videorc.com:1936/live",
                "streamKey": INGEST_KEY,
                "srt": {
                    "url": "srt://eu-hel-1.live.videorc.com:8890",
                    "streamId": "publish:live/sh_abc-h",
                    "passphrase": SRT_PASSPHRASE,
                    "latencyMs": 1000
                }
            }],
            "control": {
                "url": "wss://eu-hel-1.live.videorc.com:9443/v1/shows/sh_abc/control",
                "token": TOKEN
            },
            "allowance": { "enabled": true, "secondsPerMonth": 36000, "secondsUsed": 1200 }
        }))
        .expect("a C1b create answer parses");
        assert_eq!(answer.ingest.len(), 1);
        assert_eq!(answer.ingest[0].stream_key, INGEST_KEY);
        let printed = format!("{answer:?}");
        for secret in ["ingestSECRET", SRT_PASSPHRASE, TOKEN] {
            assert!(!printed.contains(secret), "{printed}");
        }
    }

    type CurrentReplyGate = (
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    );

    /// The web as the tests script it.
    #[derive(Default)]
    struct FakeWeb {
        create: StdMutex<Option<std::result::Result<CreateShowResponse, CloudApiError>>>,
        /// Answers for the next creates, before `create` (which repeats).
        create_queue: StdMutex<VecDeque<std::result::Result<CreateShowResponse, CloudApiError>>>,
        current: StdMutex<VecDeque<std::result::Result<CurrentShowResponse, CloudApiError>>>,
        create_calls: AtomicUsize,
        /// The `kind` of every create, in order (C6b sends `test`).
        create_kinds: StdMutex<Vec<String>>,
        create_has_device: StdMutex<Vec<bool>>,
        on_air_calls: StdMutex<Vec<(String, String)>>,
        on_air_without_ingest: std::sync::atomic::AtomicBool,
        go_ready: std::sync::atomic::AtomicBool,
        go_errors: StdMutex<VecDeque<CloudApiError>>,
        hand_off_gate: StdMutex<Option<CurrentReplyGate>>,
        hand_off_calls: AtomicUsize,
        hand_off_fails: std::sync::atomic::AtomicBool,
        hand_off_errors: StdMutex<VecDeque<CloudApiError>>,
        end_calls: StdMutex<Vec<String>>,
        /// The web cannot be reached for `end` (plan 222 review M1).
        end_fails: std::sync::atomic::AtomicBool,
        current_calls: AtomicUsize,
        current_reply_gate: StdMutex<Option<CurrentReplyGate>>,
        /// Answers for the lost reports, in order (plan 222 D7); empty means
        /// the web could not be reached.
        lost: StdMutex<VecDeque<std::result::Result<LostShowResponse, CloudApiError>>>,
        /// Every lost report sent: the show id and the body.
        lost_calls: StdMutex<Vec<(String, LostShowReport)>>,
        // Plan 224: the talk-show routes, scripted.
        room_tokens: AtomicUsize,
        room_patches: StdMutex<Vec<RoomPatch>>,
        create_delay_ms: AtomicUsize,
        first_state_delay_ms: AtomicUsize,
        end_delay_ms: AtomicUsize,
        patch_delay_ms: AtomicUsize,
        destinations_delay_ms: AtomicUsize,
        rotations: AtomicUsize,
        guests: StdMutex<VecDeque<GuestsAnswer>>,
        decisions: StdMutex<Vec<(String, GuestDecision)>>,
        actions: StdMutex<Vec<(String, GuestActionBody)>>,
        // Plan 234: web control, the managed show this web holds.
        managed: StdMutex<FakeManaged>,
        managed_changed: tokio::sync::Notify,
        poll_idle: StdMutex<Vec<bool>>,
    }

    /// Plan 234: the managed show as the fake web holds it (web control). A
    /// state poll answers as the wire's section 3 says: at once unless
    /// `since` is the current `rev`, then when the `rev` grows or the wait
    /// runs out.
    #[derive(Default)]
    struct FakeManaged {
        rev: u64,
        /// The `state` object, as the web sends it.
        state: Value,
        /// Answers for the next polls, before the long-poll: the failure
        /// rows of section 3.
        poll_errors: VecDeque<CloudApiError>,
        /// Every poll: its `since` and when it was asked.
        polls: Vec<(Option<u64>, tokio::time::Instant)>,
        /// Every `PUT …/destinations` body, in order.
        destinations: Vec<Value>,
        /// Answers for the next destinations calls; then `{ ok, rev }`.
        destinations_answers: VecDeque<std::result::Result<Value, DestinationsFailure>>,
        /// Every `PUT …/hold-image` PNG, base64, in order.
        hold_images: Vec<String>,
        /// Every `PUT …/stage` body, in order.
        stages: Vec<Value>,
        /// Every `POST …/legs/end` body, in order.
        legs_ends: Vec<Value>,
        /// Runs once as the next `POST …/legs/end` is taken, before its
        /// answer lands.
        during_legs_end: Option<Box<dyn FnOnce() + Send>>,
        /// Every `POST …/recording` `on`, in order.
        recordings: Vec<bool>,
        /// Answers for the next stage, legs/end and recording calls, in the
        /// order they are made; then `{ ok, rev }`.
        route_errors: VecDeque<CloudApiError>,
        /// `GET /api/cloud/recordings`, as the web answers it.
        recording_list: Value,
        /// The playlist `GET …/recordings/:id/playlist` answers, by id.
        playlists: HashMap<String, String>,
        /// Every playlist asked for, by recording id.
        playlist_calls: Vec<String>,
    }

    impl FakeManaged {
        /// The next scripted refusal, else `{ ok, rev }` at the current `rev`.
        fn route_answer(&mut self) -> std::result::Result<ControlRevAnswer, CloudApiError> {
            match self.route_errors.pop_front() {
                Some(error) => Err(error),
                None => Ok(ControlRevAnswer {
                    ending: false,
                    rev: Some(self.rev),
                }),
            }
        }
    }

    impl FakeWeb {
        /// The managed show's next state: the `rev` grows by one and every
        /// waiting poll answers.
        fn set_state(&self, state: Value) {
            {
                let mut managed = self.managed.lock().unwrap();
                managed.rev += 1;
                managed.state = state;
            }
            self.managed_changed.notify_waiters();
        }

        /// The next polls fail with these, in order.
        fn fail_polls(&self, errors: impl IntoIterator<Item = CloudApiError>) {
            self.managed.lock().unwrap().poll_errors.extend(errors);
        }

        fn destination_bodies(&self) -> Vec<Value> {
            self.managed.lock().unwrap().destinations.clone()
        }

        fn polls(&self) -> Vec<(Option<u64>, tokio::time::Instant)> {
            self.managed.lock().unwrap().polls.clone()
        }
    }

    impl CloudWebApi for FakeWeb {
        async fn create_show(
            &self,
            _bearer: &str,
            request: &CreateShowRequest,
        ) -> std::result::Result<CreateShowResponse, CloudApiError> {
            let delay = self.create_delay_ms.load(Ordering::SeqCst);
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay as u64)).await;
            }
            self.create_has_device
                .lock()
                .unwrap()
                .push(request.device.is_some());
            self.create_calls.fetch_add(1, Ordering::SeqCst);
            self.create_kinds.lock().unwrap().push(request.kind.clone());
            if let Some(answer) = self.create_queue.lock().unwrap().pop_front() {
                return answer;
            }
            self.create
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(Err(CloudApiError::NodeUnreachable))
        }

        async fn current_show(
            &self,
            _bearer: &str,
        ) -> std::result::Result<CurrentShowResponse, CloudApiError> {
            self.current_calls.fetch_add(1, Ordering::SeqCst);
            let answer = self
                .current
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Err(CloudApiError::NodeUnreachable));
            let gate = self.current_reply_gate.lock().unwrap().take();
            if let Some((started, release)) = gate {
                let _ = started.send(());
                let _ = release.await;
            }
            answer
        }

        async fn on_air(
            &self,
            _bearer: &str,
            _show_id: &str,
            device: &CloudDevice,
            source: &str,
            step: &str,
        ) -> std::result::Result<OnAirAnswer, CloudApiError> {
            self.on_air_calls
                .lock()
                .unwrap()
                .push((source.into(), step.into()));
            let mut state = self.managed.lock().unwrap().state.clone();
            let browser = state["onAir"]["source"] == "camera";
            if source == "feed"
                && step == "go"
                && let Some(error) = self.go_errors.lock().unwrap().pop_front()
            {
                return Err(error);
            }
            if step == "go"
                && source == "feed"
                && !self.go_ready.load(Ordering::SeqCst)
                && !state["feeds"]
                    .as_array()
                    .is_some_and(|feeds| feeds.iter().all(|f| f["connected"] == true))
            {
                return Err(web_error(409, "cloud-source-not-ready"));
            }
            if !browser || step == "go" || source == "host" {
                state["onAir"] = json!({"deviceId":device.id, "name":device.name, "kind":"computer","source":source,"since":"now","waiting":false});
                self.set_state(state.clone());
            }
            Ok(OnAirAnswer {
                rev: Some(self.managed.lock().unwrap().rev),
                on_air: serde_json::from_value(state["onAir"].clone()).ok(),
                ingest: if self.on_air_without_ingest.load(Ordering::SeqCst) {
                    None
                } else {
                    Some(created_managed().ingest)
                },
            })
        }

        async fn hand_off(
            &self,
            _bearer: &str,
            _show_id: &str,
            _device: &CloudDevice,
        ) -> std::result::Result<(), CloudApiError> {
            self.hand_off_calls.fetch_add(1, Ordering::SeqCst);
            let gate = self.hand_off_gate.lock().unwrap().take();
            if let Some((entered, held)) = gate {
                let _ = entered.send(());
                let _ = held.await;
            }
            if let Some(error) = self.hand_off_errors.lock().unwrap().pop_front() {
                return Err(error);
            }
            if self.hand_off_fails.load(Ordering::SeqCst) {
                Err(CloudApiError::NodeUnreachable)
            } else {
                Ok(())
            }
        }

        async fn end_show(
            &self,
            _bearer: &str,
            show_id: &str,
        ) -> std::result::Result<(), CloudApiError> {
            self.end_calls.lock().unwrap().push(show_id.to_string());
            let delay = self.end_delay_ms.load(Ordering::SeqCst);
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay as u64)).await;
            }
            if self.end_fails.load(Ordering::SeqCst) {
                return Err(CloudApiError::Transport(
                    "videorc.com could not be reached".to_string(),
                ));
            }
            Ok(())
        }

        async fn allowance(
            &self,
            _bearer: &str,
        ) -> std::result::Result<AiCapabilitiesCloud, CloudApiError> {
            Ok(AiCapabilitiesCloud {
                enabled: true,
                seconds_per_month: 36_000,
                seconds_used: 600,
                ..AiCapabilitiesCloud::default()
            })
        }

        async fn report_lost_show(
            &self,
            _bearer: &str,
            show_id: &str,
            report: &LostShowReport,
        ) -> std::result::Result<LostShowResponse, CloudApiError> {
            self.lost_calls
                .lock()
                .unwrap()
                .push((show_id.to_string(), report.clone()));
            self.lost
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Err(CloudApiError::NodeUnreachable))
        }

        async fn room_token(
            &self,
            _bearer: &str,
            _show_id: &str,
        ) -> std::result::Result<RoomTokenAnswer, CloudApiError> {
            self.room_tokens.fetch_add(1, Ordering::SeqCst);
            Ok(RoomTokenAnswer {
                host_token: "lk.hostSECRETtoken.refreshed".to_string(),
                url: "ws://127.0.0.1:7880".to_string(),
            })
        }

        async fn get_room(
            &self,
            _bearer: &str,
            _show_id: &str,
        ) -> std::result::Result<RoomSettingsAnswer, CloudApiError> {
            Ok(RoomSettingsAnswer {
                room: crate::cloud_talk::RoomSettingsRecord {
                    title: "Tuesday talk".to_string(),
                    platforms: vec!["youtube".to_string()],
                    open_door: false,
                    limits: TalkLimits {
                        guests_on_stage: 5,
                        room_size: 10,
                        recording_retention_days: 30,
                    },
                    ..crate::cloud_talk::RoomSettingsRecord::default()
                },
                invite: Some(ShowInvite {
                    slug: "k7m2k7m2k7m2k7m2".to_string(),
                    url: "https://videorc.com/guest/k7m2k7m2k7m2k7m2".to_string(),
                    expires_at: Some("2026-11-15T00:00:00Z".to_string()),
                }),
            })
        }

        async fn patch_room(
            &self,
            _bearer: &str,
            _show_id: &str,
            patch: &RoomPatch,
        ) -> std::result::Result<RoomSettingsAnswer, CloudApiError> {
            let delay = self.patch_delay_ms.load(Ordering::SeqCst) as u64;
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            self.room_patches.lock().unwrap().push(patch.clone());
            Ok(RoomSettingsAnswer {
                room: crate::cloud_talk::RoomSettingsRecord {
                    title: patch.title.clone().unwrap_or_default(),
                    platforms: patch.platforms.clone().unwrap_or_default(),
                    open_door: patch.open_door.unwrap_or(false),
                    limits: TalkLimits {
                        guests_on_stage: 5,
                        room_size: 10,
                        recording_retention_days: 30,
                    },
                    // Plan 267 G2: this fake web offers guest channels.
                    guest_channels: patch.guest_channels.unwrap_or(false),
                    features: crate::cloud_talk::RoomFeatures {
                        guest_channels: true,
                    },
                },
                invite: None,
            })
        }

        async fn rotate_invite(
            &self,
            _bearer: &str,
            _show_id: &str,
        ) -> std::result::Result<ShowInvite, CloudApiError> {
            let n = self.rotations.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(ShowInvite {
                slug: format!("rotated{n:09}slug"),
                url: format!("https://videorc.com/guest/rotated{n:09}slug"),
                expires_at: None,
            })
        }

        async fn list_guests(
            &self,
            _bearer: &str,
            _show_id: &str,
            _since: Option<&str>,
        ) -> std::result::Result<GuestsAnswer, CloudApiError> {
            // Past the scripted answers the poll fails: an empty answer
            // would say every guest left (plan 254 D1).
            self.guests
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| CloudApiError::Transport("no scripted guests answer".into()))
        }

        async fn decide_request(
            &self,
            _bearer: &str,
            _show_id: &str,
            request_id: &str,
            decision: GuestDecision,
        ) -> std::result::Result<(), CloudApiError> {
            self.decisions
                .lock()
                .unwrap()
                .push((request_id.to_string(), decision));
            Ok(())
        }

        async fn guest_action(
            &self,
            _bearer: &str,
            _show_id: &str,
            guest_id: &str,
            body: &GuestActionBody,
        ) -> std::result::Result<GuestActionAnswer, CloudApiError> {
            self.actions
                .lock()
                .unwrap()
                .push((guest_id.to_string(), body.clone()));
            Ok(GuestActionAnswer {
                ok: true,
                invite: (body.action == crate::cloud_talk::GuestAction::Ban).then(|| ShowInvite {
                    slug: "bannedrotatedslug".to_string(),
                    url: "https://videorc.com/guest/bannedrotatedslug".to_string(),
                    expires_at: None,
                }),
            })
        }

        async fn control_state(
            &self,
            _bearer: &str,
            _show_id: &str,
            since: Option<u64>,
            idle: bool,
        ) -> std::result::Result<ControlStateAnswer, CloudApiError> {
            self.poll_idle.lock().unwrap().push(idle);
            let delay = self.first_state_delay_ms.load(Ordering::SeqCst);
            if since.is_none() && delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay as u64)).await;
            }
            {
                let mut managed = self.managed.lock().unwrap();
                managed.polls.push((since, tokio::time::Instant::now()));
                if let Some(error) = managed.poll_errors.pop_front() {
                    return Err(error);
                }
            }
            // The calm wait: 25 s.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
            loop {
                let changed = self.managed_changed.notified();
                tokio::pin!(changed);
                {
                    let managed = self.managed.lock().unwrap();
                    if since != Some(managed.rev) || tokio::time::Instant::now() >= deadline {
                        return Ok(serde_json::from_value(
                            json!({ "rev": managed.rev, "state": managed.state }),
                        )
                        .expect("a state answer parses"));
                    }
                }
                tokio::select! {
                    _ = &mut changed => {}
                    _ = tokio::time::sleep_until(deadline) => {}
                }
            }
        }

        async fn set_destinations(
            &self,
            _bearer: &str,
            _show_id: &str,
            body: &DestinationsBody,
        ) -> std::result::Result<DestinationsAnswer, DestinationsFailure> {
            let delay = self.destinations_delay_ms.load(Ordering::SeqCst) as u64;
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            let mut managed = self.managed.lock().unwrap();
            managed.destinations.push(body.as_json().clone());
            match managed.destinations_answers.pop_front() {
                Some(Ok(answer)) => {
                    Ok(serde_json::from_value(answer).expect("a destinations answer parses"))
                }
                Some(Err(failure)) => Err(failure),
                None => Ok(DestinationsAnswer {
                    rev: Some(managed.rev),
                    refused: Vec::new(),
                }),
            }
        }

        async fn set_hold_image(
            &self,
            _bearer: &str,
            _show_id: &str,
            png_base64: &str,
        ) -> std::result::Result<(), CloudApiError> {
            self.managed
                .lock()
                .unwrap()
                .hold_images
                .push(png_base64.to_string());
            Ok(())
        }

        async fn set_stage(
            &self,
            _bearer: &str,
            _show_id: &str,
            stage: &Value,
        ) -> std::result::Result<ControlRevAnswer, CloudApiError> {
            let mut managed = self.managed.lock().unwrap();
            managed.stages.push(stage.clone());
            managed.route_answer()
        }

        async fn end_legs(
            &self,
            _bearer: &str,
            _show_id: &str,
            body: &DestinationsBody,
        ) -> std::result::Result<ControlRevAnswer, CloudApiError> {
            let during = {
                let mut managed = self.managed.lock().unwrap();
                managed.legs_ends.push(body.as_json().clone());
                managed.during_legs_end.take()
            };
            if let Some(during) = during {
                during();
            }
            self.managed.lock().unwrap().route_answer()
        }

        async fn set_recording(
            &self,
            _bearer: &str,
            _show_id: &str,
            on: bool,
        ) -> std::result::Result<ControlRevAnswer, CloudApiError> {
            let mut managed = self.managed.lock().unwrap();
            managed.recordings.push(on);
            managed.route_answer()
        }

        async fn list_recordings(
            &self,
            _bearer: &str,
        ) -> std::result::Result<Vec<CloudRecordingItem>, CloudApiError> {
            let list = self.managed.lock().unwrap().recording_list.clone();
            let answer: crate::cloud_control_web::CloudRecordingsAnswer =
                serde_json::from_value(list).map_err(|error| CloudApiError::Other {
                    status: 200,
                    code: "malformed-response".to_string(),
                    message: error.to_string(),
                })?;
            Ok(answer.recordings)
        }

        async fn recording_playlist(
            &self,
            _bearer: &str,
            recording_id: &str,
        ) -> std::result::Result<String, CloudApiError> {
            let mut managed = self.managed.lock().unwrap();
            managed.playlist_calls.push(recording_id.to_string());
            managed
                .playlists
                .get(recording_id)
                .cloned()
                .ok_or_else(|| CloudApiError::Other {
                    status: 404,
                    code: "cloud-recording-not-found".to_string(),
                    message: String::new(),
                })
        }
        async fn recording_segment(
            &self,
            _url: &str,
            path: &std::path::Path,
        ) -> std::result::Result<(), crate::cloud_control_web::SegmentFetchError> {
            tokio::fs::write(path, b"segment")
                .await
                .map_err(crate::cloud_control_web::SegmentFetchError::Storage)
        }
    }

    /// The node's end of one faked socket.
    struct FakeServer {
        from_client: mpsc::UnboundedReceiver<Value>,
        to_client: mpsc::UnboundedSender<ControlFrameIn>,
    }

    impl FakeServer {
        async fn next_frame(&mut self) -> Value {
            tokio::time::timeout(Duration::from_secs(30), self.from_client.recv())
                .await
                .expect("a frame from the desktop")
                .expect("the desktop socket is open")
        }

        fn send(&self, frame: Value) {
            self.to_client
                .send(ControlFrameIn::Text(frame.to_string()))
                .unwrap();
        }

        fn drop_socket(self) {
            drop(self.to_client);
        }
    }

    struct FakeTransport {
        to_server: mpsc::UnboundedSender<Value>,
        from_server: mpsc::UnboundedReceiver<ControlFrameIn>,
        sent: Arc<StdMutex<Vec<Value>>>,
    }

    impl ControlTransport for FakeTransport {
        async fn send(&mut self, frame: Value) -> Result<()> {
            self.sent.lock().unwrap().push(frame.clone());
            self.to_server
                .send(frame)
                .map_err(|_| anyhow::anyhow!("socket closed"))
        }

        async fn recv(&mut self) -> Option<ControlFrameIn> {
            self.from_server.recv().await
        }

        async fn close(&mut self) {}
    }

    #[derive(Default)]
    struct FakeConnector {
        servers: Arc<StdMutex<VecDeque<FakeServer>>>,
        /// Every frame any transport ever sent: the leak audit reads it.
        sent: Arc<StdMutex<Vec<Value>>>,
        connects: AtomicUsize,
        refuse_next: StdMutex<VecDeque<Option<u16>>>,
    }

    impl ControlConnector for FakeConnector {
        type Transport = FakeTransport;

        async fn connect(&self, _url: &str) -> Result<FakeTransport> {
            self.connects.fetch_add(1, Ordering::SeqCst);
            let (to_server, from_client) = mpsc::unbounded_channel();
            let (to_client, from_server) = mpsc::unbounded_channel();
            if let Some(refusal) = self.refuse_next.lock().unwrap().pop_front() {
                match refusal {
                    Some(code) => {
                        to_client
                            .send(ControlFrameIn::Closed { code: Some(code) })
                            .unwrap();
                    }
                    None => bail!("connection refused"),
                }
            }
            self.servers.lock().unwrap().push_back(FakeServer {
                from_client,
                to_client,
            });
            Ok(FakeTransport {
                to_server,
                from_server,
                sent: self.sent.clone(),
            })
        }
    }

    impl FakeConnector {
        async fn accept(&self) -> FakeServer {
            self.accept_within(10).await
        }

        /// The next socket the desktop opens, within `seconds` of paused time.
        async fn accept_within(&self, seconds: u64) -> FakeServer {
            for _ in 0..(seconds * 1000) {
                if let Some(server) = self.servers.lock().unwrap().pop_front() {
                    return server;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            panic!("the desktop never connected");
        }
    }

    /// Every `legs` hook call: the session and the runner's legs, in order.
    type RecordedLegs = Arc<StdMutex<Vec<(String, Vec<StreamTargetRuntime>)>>>;

    struct Harness {
        context: CloudShowContext<FakeWeb, FakeConnector>,
        emitted: Arc<StdMutex<Vec<CloudStatus>>>,
        legs: RecordedLegs,
        /// Every value the `remember` hook persisted, in order.
        remembered: Arc<StdMutex<Vec<Option<String>>>>,
        /// Plan 224: every camera hand-over, in order; `camera_busy` makes
        /// the next lend fail like a take that records the camera.
        camera: Arc<StdMutex<Vec<crate::cloud_talk::CameraHandover>>>,
        camera_busy: Arc<std::sync::atomic::AtomicBool>,
        /// Plan 224: every `cloud.room.requests` event.
        requests: Arc<StdMutex<Vec<crate::cloud_talk::CloudRoomRequest>>>,
        /// Plan 234 T3: every `cloud.room.overlay` event, in order.
        overlays: Arc<StdMutex<Vec<crate::cloud_talk::CloudRoomOverlayEvent>>>,
    }

    fn harness(entitled: bool) -> Harness {
        harness_remembering(entitled, None)
    }

    /// A harness whose slot starts as a launch that remembered `remembered`.
    fn harness_remembering(entitled: bool, remembered_show: Option<&str>) -> Harness {
        let emitted = Arc::new(StdMutex::new(Vec::new()));
        let legs = Arc::new(StdMutex::new(Vec::new()));
        let remembered = Arc::new(StdMutex::new(Vec::new()));
        let camera = Arc::new(StdMutex::new(Vec::new()));
        let camera_busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let requests = Arc::new(StdMutex::new(Vec::new()));
        let overlays = Arc::new(StdMutex::new(Vec::new()));
        let hooks = CloudHooks {
            stop: Arc::new(|| Box::pin(async { Ok(()) })),
            emit: {
                let emitted = emitted.clone();
                Arc::new(move |status| emitted.lock().unwrap().push(status))
            },
            legs: {
                let legs = legs.clone();
                Arc::new(move |session: &str, runtime| {
                    legs.lock().unwrap().push((session.to_string(), runtime))
                })
            },
            remember: {
                let remembered = remembered.clone();
                Arc::new(move |value| remembered.lock().unwrap().push(value))
            },
            camera: {
                let camera = camera.clone();
                let busy = camera_busy.clone();
                Arc::new(move |handover| {
                    let camera = camera.clone();
                    let busy = busy.clone();
                    Box::pin(async move {
                        if handover == crate::cloud_talk::CameraHandover::Lend
                            && busy.load(Ordering::SeqCst)
                        {
                            return Err(
                                crate::preview_camera::CAMERA_LEND_REFUSED_BY_SOURCE_TAKE_MESSAGE
                                    .to_string(),
                            );
                        }
                        camera.lock().unwrap().push(handover);
                        Ok(())
                    })
                })
            },
            request: {
                let requests = requests.clone();
                Arc::new(move |request| requests.lock().unwrap().push(request))
            },
            overlay: {
                let overlays = overlays.clone();
                Arc::new(move |overlay| overlays.lock().unwrap().push(overlay))
            },
        };
        let slot = new_cloud_show_slot_remembering(
            CloudSettings::default(),
            remembered_show.map(str::to_string),
        );
        if entitled {
            lock(&slot).entitlement = CloudEntitlement {
                plan: Some(EntitlementPlan::Max),
                cloud: Some(AiCapabilitiesCloud {
                    enabled: true,
                    seconds_per_month: 360_000,
                    seconds_used: 1000,
                    ..AiCapabilitiesCloud::default()
                }),
            };
        }
        Harness {
            context: CloudShowContext {
                slot,
                hooks,
                web: Arc::new(FakeWeb::default()),
                connector: Arc::new(FakeConnector::default()),
            },
            emitted,
            legs,
            remembered,
            camera,
            camera_busy,
            requests,
            overlays,
        }
    }

    /// A talk-show create answer: the solo one plus the room, invite, limits.
    fn created_talk() -> CreateShowResponse {
        let mut answer = created();
        answer.show.kind = "talk".to_string();
        answer.room = Some(crate::cloud_talk::ShowRoomAnswer {
            url: "ws://127.0.0.1:7880".to_string(),
            host_token: HOST_TOKEN.to_string(),
            name: "sh_abc".to_string(),
        });
        answer.invite = Some(crate::cloud_talk::ShowInvite {
            slug: "k7m2k7m2k7m2k7m2".to_string(),
            url: "https://videorc.com/guest/k7m2k7m2k7m2k7m2".to_string(),
            expires_at: Some("2026-11-15T00:00:00Z".to_string()),
        });
        answer.limits = Some(crate::cloud_talk::TalkLimits {
            guests_on_stage: 5,
            room_size: 10,
            recording_retention_days: 30,
        });
        answer
    }

    fn room_open_params() -> crate::cloud_talk::RoomOpenParams {
        crate::cloud_talk::RoomOpenParams {
            outputs: vec![CloudTestOutput {
                orientation: StreamOutputOrientation::Horizontal,
                width: 1920,
                height: 1080,
                fps: 30,
                video_kbps: 6000,
            }],
            title: Some("Tuesday talk".to_string()),
            platforms: None,
        }
    }

    fn talk_entitlement() -> CloudEntitlement {
        CloudEntitlement {
            plan: Some(EntitlementPlan::Max),
            cloud: Some(AiCapabilitiesCloud {
                enabled: true,
                seconds_per_month: 360_000,
                seconds_used: 1000,
                talk_shows: true,
                guests_on_stage: Some(5),
                room_size: Some(10),
                recording_retention_days: Some(30),
                ..AiCapabilitiesCloud::default()
            }),
        }
    }

    fn welcome_talk(stage_set: bool) -> Value {
        json!({ "t": "welcome", "state": {
            "phase": "starting", "liveSeconds": 0, "feeds": [], "legs": [],
            "room": { "connected": true, "participants": [
                { "identity": "host:sh_abc", "name": "Orc", "role": "host", "onStage": true,
                  "video": true, "audio": true, "muted": false, "screen": false,
                  "quality": "excellent", "sinceMs": 10 }
            ], "layout": "solo", "hostAway": false, "returnEnabled": false, "stageSet": stage_set },
            "recording": { "active": false, "seconds": 0, "bytes": 0, "orientations": [], "problem": "no-target" }
        } })
    }

    /// Plan 224 C-G1: Open the room creates a talk show, lends the camera
    /// before anything reaches the web, holds the room in a secret-free
    /// status, and hands the token out through `room_token` only. Close the
    /// room ends the show and returns the camera, once.
    #[tokio::test(start_paused = true)]
    async fn open_the_room_lends_the_camera_and_the_status_carries_no_token() {
        let harness = harness(true);
        lock(&harness.context.slot).entitlement = talk_entitlement();
        *harness.context.web.create.lock().unwrap() = Some(Ok(created_talk()));
        let context = harness.context.clone();
        let open = tokio::spawn(async move {
            context
                .open_room(Some("bearer".to_string()), room_open_params(), false)
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let hello = server.next_frame().await;
        assert_eq!(hello["t"], "hello");
        server.send(welcome_talk(false));
        let status = open.await.unwrap().expect("the room opens");
        let room = status.room.as_ref().expect("a room in the status");
        assert_eq!(room.phase, crate::cloud_talk::CloudRoomPhase::Open);
        assert_eq!(
            room.invite_url.as_deref(),
            Some("https://www.videorc.app/guest/k7m2k7m2k7m2k7m2")
        );
        assert!(!room.door_open, "the door is closed by default (D4)");
        assert_eq!(room.limits.map(|limits| limits.guests_on_stage), Some(5));
        assert_eq!(room.participants.len(), 1);
        // The stage opens as the runner's default, the host alone on Solo
        // (D8): the first Bring on edits this and so names the host.
        assert_eq!(room.stage.layout, crate::cloud_talk::CloudStageLayout::Solo);
        assert_eq!(room.stage.on_stage, vec!["host:sh_abc".to_string()]);
        assert!(!room.live && room.live_since.is_none());
        assert_eq!(
            status.recording.as_ref().map(|r| r.problem.as_deref()),
            Some(Some("no-target"))
        );
        assert_eq!(
            status.show.as_ref().map(|show| show.kind.as_deref()),
            Some(Some("talk"))
        );
        assert!(
            !status.show.as_ref().unwrap().resumable,
            "a held room is never the Resume notice's show"
        );
        assert_eq!(
            harness.camera.lock().unwrap().as_slice(),
            &[crate::cloud_talk::CameraHandover::Lend]
        );
        assert_eq!(
            harness.context.web.create_kinds.lock().unwrap().as_slice(),
            &["talk".to_string()]
        );
        // The create carried the room block the web parses.
        let request = CreateShowRequest {
            device: None,
            kind: "talk".to_string(),
            outputs: Vec::new(),
            hold_max_seconds: 1800,
            client: client_info(),
            preferred_region: None,
            room: Some(crate::cloud_talk::CreateShowRoom {
                return_width: 1280,
                return_height: 720,
                title: Some("Tuesday talk".to_string()),
                platforms: Vec::new(),
            }),
        };
        let wire = serde_json::to_value(&request).unwrap();
        assert_eq!(wire["room"]["returnWidth"], 1280);
        assert!(wire["room"].get("platforms").is_none());
        // Secret-free: the status, every emitted status and their Debug.
        for status in std::iter::once(&status).chain(harness.emitted.lock().unwrap().iter()) {
            let printed = serde_json::to_string(status).unwrap();
            assert!(!printed.contains(HOST_TOKEN), "{printed}");
            assert!(!printed.contains(TOKEN), "{printed}");
            assert!(!format!("{status:?}").contains(HOST_TOKEN));
        }
        assert!(!format!("{:?}", lock(&harness.context.slot).talk).contains(HOST_TOKEN));
        // The token goes out through the one RPC, and the fake's refreshed one.
        let answer = harness
            .context
            .room_token(Some("bearer".to_string()))
            .await
            .unwrap();
        assert_eq!(answer.identity, "host:sh_abc");
        assert_eq!(answer.show_id, "sh_abc");
        assert_eq!(answer.host_token, "lk.hostSECRETtoken.refreshed");
        assert!(!format!("{answer:?}").contains("hostSECRET"));
        // Record and Go Live refuse a local session while the room is open.
        assert!(lock(&harness.context.slot).talk_show_open());
        // Close the room: show.end, the web's end, the camera back once.
        let context = harness.context.clone();
        let close =
            tokio::spawn(async move { context.close_room(Some("bearer".to_string())).await });
        let frame = server.next_frame().await;
        assert_eq!(frame["kind"], "show.end");
        server.send(json!({ "t": "ack", "id": frame["id"], "ok": true }));
        let status = close.await.unwrap().unwrap();
        assert!(status.room.is_none());
        assert_eq!(status.phase, CloudPhase::Off);
        assert_eq!(
            harness.camera.lock().unwrap().as_slice(),
            &[
                crate::cloud_talk::CameraHandover::Lend,
                crate::cloud_talk::CameraHandover::Return
            ]
        );
        assert_eq!(
            harness.context.web.end_calls.lock().unwrap().as_slice(),
            &["sh_abc".to_string()]
        );
        assert!(!lock(&harness.context.slot).talk_show_open());
    }

    /// Plan 222 review L4 meets plan 224: the launch check runs again after
    /// every successful entitlement refresh until the web answers, so its
    /// answer may land after a room opened. It lists the room's own show;
    /// the check is answered, and the room keeps its show, its socket and
    /// its generation.
    #[tokio::test(start_paused = true)]
    async fn a_late_launch_check_never_replaces_the_show_whose_room_is_open() {
        let harness = harness(true);
        lock(&harness.context.slot).entitlement = talk_entitlement();
        *harness.context.web.create.lock().unwrap() = Some(Ok(created_talk()));
        let context = harness.context.clone();
        let open = tokio::spawn(async move {
            context
                .open_room(Some("bearer".to_string()), room_open_params(), false)
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome_talk(false));
        open.await.unwrap().expect("the room opens");
        assert!(launch_check_due(&lock(&harness.context.slot), true));
        let (generation, control_tx) = {
            let runtime = lock(&harness.context.slot);
            (runtime.generation, runtime.control_tx.clone().unwrap())
        };
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(held_current(&created_talk())));
        let status = harness.context.detect_current_show("bearer").await.unwrap();
        assert!(status.room.is_some(), "the room is still open");
        assert!(!launch_check_due(&lock(&harness.context.slot), true));
        let runtime = lock(&harness.context.slot);
        assert_eq!(runtime.generation, generation);
        assert!(
            runtime
                .control_tx
                .as_ref()
                .unwrap()
                .same_channel(&control_tx)
        );
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 1);
    }

    /// The review of 2026-11-09, H2: the room opened with an empty stage, so
    /// the renderer's first Bring on (the open stage plus the guest) sent a
    /// `stage.set` without the host, and the runner took the host's camera
    /// and mic out of the program. The stage now opens as the runner's own
    /// default, the host alone, so the first `stage.set` names the host;
    /// and until this desktop sends a stage of its own (a resume), it shows
    /// the people the runner flags on stage, so the next Bring on keeps them.
    #[tokio::test(start_paused = true)]
    async fn the_first_bring_on_names_the_host_and_a_resumed_stage_keeps_the_runners_people() {
        let harness = harness(true);
        lock(&harness.context.slot).entitlement = talk_entitlement();
        *harness.context.web.create.lock().unwrap() = Some(Ok(created_talk()));
        let context = harness.context.clone();
        let open = tokio::spawn(async move {
            context
                .open_room(Some("bearer".to_string()), room_open_params(), false)
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome_talk(false));
        let status = open.await.unwrap().expect("the room opens");
        let stage = status.room.as_ref().unwrap().stage.clone();
        assert_eq!(stage.on_stage, vec!["host:sh_abc".to_string()]);
        // Bring Ada on as the renderer does: the open stage plus her.
        let mut next = stage.clone();
        next.layout = crate::cloud_talk::CloudStageLayout::SideBySide;
        next.on_stage.push("g_ada".to_string());
        let context = harness.context.clone();
        let set = tokio::spawn(async move { context.set_stage(next).await });
        let frame = server.next_frame().await;
        assert_eq!(frame["kind"], "stage.set");
        assert_eq!(
            frame["onStage"],
            json!(["host:sh_abc", "g_ada"]),
            "the first stage.set after Bring on names the host"
        );
        server.send(json!({ "t": "ack", "id": frame["id"], "ok": true }));
        set.await.unwrap().unwrap();

        // A desktop that never sent a stage (as after a resume) shows the
        // runner's: its layout and who it flags on stage, the host first,
        // never the runner, never a backstage guest.
        lock(&harness.context.slot)
            .talk
            .as_mut()
            .unwrap()
            .stage_sent = false;
        let participant = |identity: &str, on_stage: bool| {
            json!({ "identity": identity, "name": identity, "role": "guest", "onStage": on_stage,
                    "video": true, "audio": true, "muted": false, "screen": false,
                    "quality": "good", "sinceMs": 10 })
        };
        server.send(json!({ "t": "state", "state": {
            "phase": "live", "liveSeconds": 60, "feeds": [], "legs": [],
            "room": { "connected": true, "participants": [
                participant("g_ada", true),
                participant("g_bo", false),
                participant("runner:sh_abc", true),
                participant("host:sh_abc", true)
            ], "layout": "spotlight", "hostAway": false, "returnEnabled": true, "stageSet": true,
               "stage": { "layout": "spotlight", "onStage": ["host:sh_abc", "g_ada"],
                          "spotlight": "g_ada", "screen": "g_ada", "hostShape": "circle" } }
        } }));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let stage = lock(&harness.context.slot).status().room.unwrap().stage;
        assert_eq!(stage.layout, crate::cloud_talk::CloudStageLayout::Spotlight);
        assert_eq!(
            stage.on_stage,
            vec!["host:sh_abc".to_string(), "g_ada".to_string()]
        );
        assert_eq!(stage.spotlight.as_deref(), Some("g_ada"));
        assert_eq!(stage.screen.as_deref(), Some("g_ada"));
        assert_eq!(
            stage.host_shape,
            Some(crate::cloud_talk::CloudHostShape::Circle)
        );
        // Bring Bo on from there: Ada and the host stay.
        let mut next = stage;
        next.on_stage.push("g_bo".to_string());
        let context = harness.context.clone();
        let set = tokio::spawn(async move { context.set_stage(next).await });
        let frame = server.next_frame().await;
        assert_eq!(frame["onStage"], json!(["host:sh_abc", "g_ada", "g_bo"]));
        assert_eq!(frame["spotlight"], "g_ada");
        assert_eq!(frame["screen"], "g_ada");
        server.send(json!({ "t": "ack", "id": frame["id"], "ok": true }));
        set.await.unwrap().unwrap();
        // From then on the desktop's own stage is the one shown.
        server.send(json!({ "t": "state", "state": {
            "phase": "live", "liveSeconds": 61, "feeds": [], "legs": [],
            "room": { "connected": true, "participants": [participant("host:sh_abc", true)],
                      "layout": "solo", "hostAway": false, "returnEnabled": true, "stageSet": true }
        } }));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let stage = lock(&harness.context.slot).status().room.unwrap().stage;
        assert_eq!(stage.on_stage.len(), 3);
        assert_eq!(stage.layout, crate::cloud_talk::CloudStageLayout::Spotlight);
    }

    /// `GET current` for a held talk show, as a relaunched desktop sees it.
    fn held_talk_current() -> CurrentShowResponse {
        let created = created_talk();
        CurrentShowResponse {
            on_air: None,
            show: Some(created.show.clone()),
            control: Some(created.control.clone()),
            ingest: None,
        }
    }

    /// The review of 2026-11-09, M1 (and L9's talk resume): a relaunch whose
    /// launch check could not reach the node holds the talk show with no
    /// control socket, and Resume used to open the room on that silence
    /// (every stage, Go Live and Record refused "not connected"). Resume now
    /// connects the socket itself; a node it cannot reach gives the camera
    /// back and keeps the show resumable; a show the web ended is forgotten.
    #[tokio::test(start_paused = true)]
    async fn a_talk_resume_without_a_control_socket_connects_one_or_gives_the_camera_back() {
        let harness = harness(true);
        lock(&harness.context.slot).entitlement = talk_entitlement();
        let push_current = |answer: std::result::Result<CurrentShowResponse, CloudApiError>| {
            harness
                .context
                .web
                .current
                .lock()
                .unwrap()
                .push_back(answer);
        };
        let refuse_next_connect = || {
            harness
                .context
                .connector
                .refuse_next
                .lock()
                .unwrap()
                .push_back(None);
        };
        // The launch check finds the talk show and cannot reach its node.
        push_current(Ok(held_talk_current()));
        refuse_next_connect();
        let status = harness.context.detect_current_show("bearer").await.unwrap();
        assert!(!status.connected);
        assert!(lock(&harness.context.slot).control_tx.is_none());

        // Resume while the node is still unreachable and the web keeps the
        // show: the resume fails, the camera comes back, nothing is open.
        push_current(Ok(held_talk_current()));
        refuse_next_connect();
        harness
            .context
            .web
            .lost
            .lock()
            .unwrap()
            .push_back(Ok(lost_answer("live", None)));
        let error = harness
            .context
            .resume_room(Some("bearer".to_string()))
            .await
            .expect_err("an unreachable node fails the resume");
        assert!(
            error.to_string().contains("could not be reached"),
            "{error}"
        );
        assert_eq!(
            harness.camera.lock().unwrap().as_slice(),
            &[
                crate::cloud_talk::CameraHandover::Lend,
                crate::cloud_talk::CameraHandover::Return
            ]
        );
        assert!(lock(&harness.context.slot).talk.is_none());
        assert_eq!(
            lock(&harness.context.slot).resumable_show_id().as_deref(),
            Some("sh_abc"),
            "the show stays resumable"
        );

        // Resume once the node answers: the socket connects inside the
        // resume, the room opens on the runner's legs, and the stage reaches
        // the runner on that socket.
        push_current(Ok(held_talk_current()));
        let context = harness.context.clone();
        let resume =
            tokio::spawn(async move { context.resume_room(Some("bearer".to_string())).await });
        let mut server = harness.context.connector.accept().await;
        let hello = server.next_frame().await;
        assert_eq!(hello["t"], "hello");
        let mut welcome = welcome_talk(true);
        welcome["state"]["phase"] = json!("live");
        welcome["state"]["legs"] = json!([
            { "id": "youtube-main", "platform": "youtube", "label": "YouTube", "orientation": "horizontal", "state": "live" }
        ]);
        server.send(welcome);
        let status = resume.await.unwrap().expect("the resume opens the room");
        assert!(status.connected);
        let room = status.room.as_ref().expect("the room is open");
        assert_eq!(room.phase, crate::cloud_talk::CloudRoomPhase::Open);
        assert!(room.live, "on air from the runner's legs");
        assert!(room.live_since.is_none(), "the runner's clock, not ours");
        assert_eq!(
            harness.context.web.room_tokens.load(Ordering::SeqCst),
            0,
            "the resume keeps no host token: the renderer asks for its own (L4)"
        );
        assert_eq!(
            harness.camera.lock().unwrap().last(),
            Some(&crate::cloud_talk::CameraHandover::Lend)
        );
        let context = harness.context.clone();
        let mut stage = room.stage.clone();
        stage.layout = crate::cloud_talk::CloudStageLayout::SideBySide;
        stage.on_stage.push("g_ada".to_string());
        let set = tokio::spawn(async move { context.set_stage(stage).await });
        let frame = server.next_frame().await;
        assert_eq!(frame["kind"], "stage.set");
        assert_eq!(frame["onStage"], json!(["host:sh_abc", "g_ada"]));
        server.send(ack(&frame["id"]));
        set.await
            .unwrap()
            .expect("the stage lands on the resumed socket");
        // A resume of an open room changes nothing and connects nothing new.
        let connects = harness.context.connector.connects.load(Ordering::SeqCst);
        harness
            .context
            .resume_room(Some("bearer".to_string()))
            .await
            .unwrap();
        assert_eq!(
            harness.context.connector.connects.load(Ordering::SeqCst),
            connects
        );
    }

    /// M1: a held talk show the web ended while the desktop was away is
    /// forgotten by the resume's own connect, and the camera comes back.
    #[tokio::test(start_paused = true)]
    async fn a_talk_resume_of_a_show_the_web_ended_forgets_it() {
        let harness = harness(true);
        lock(&harness.context.slot).entitlement = talk_entitlement();
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(held_talk_current()));
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .push_back(None);
        harness.context.detect_current_show("bearer").await.unwrap();
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse {
                on_air: None,
                show: None,
                control: None,
                ingest: None,
            }));
        let error = harness
            .context
            .resume_room(Some("bearer".to_string()))
            .await
            .expect_err("the show is gone");
        assert!(error.to_string().contains("already ended"), "{error}");
        assert!(lock(&harness.context.slot).show.is_none());
        assert!(lock(&harness.context.slot).talk.is_none());
        assert_eq!(
            harness.camera.lock().unwrap().as_slice(),
            &[
                crate::cloud_talk::CameraHandover::Lend,
                crate::cloud_talk::CameraHandover::Return
            ]
        );
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 1);
    }

    /// Review M2: the runner's `state.room.shown` (what the program draws)
    /// parses, rides the room status to the Show stage, and is absent, never
    /// null, from an older runner.
    #[tokio::test(start_paused = true)]
    async fn the_runners_shown_stage_rides_the_room_status() {
        let older: crate::cloud_talk::RunnerRoomState =
            serde_json::from_value(json!({ "connected": true, "layout": "solo" })).unwrap();
        assert!(older.shown.is_none());
        assert!(serde_json::to_value(&older).unwrap().get("shown").is_none());

        let harness = harness(true);
        lock(&harness.context.slot).entitlement = talk_entitlement();
        *harness.context.web.create.lock().unwrap() = Some(Ok(created_talk()));
        let context = harness.context.clone();
        let open = tokio::spawn(async move {
            context
                .open_room(Some("bearer".to_string()), room_open_params(), false)
                .await
        });
        let server = harness.context.connector.accept().await;
        server.send(welcome_talk(false));
        let status = open.await.unwrap().expect("the room opens");
        assert!(status.room.as_ref().unwrap().shown.is_none());
        server.send(json!({ "t": "state", "state": {
            "phase": "live", "liveSeconds": 5, "feeds": [], "legs": [],
            "room": { "connected": true, "participants": [], "layout": "screen-people",
                      "hostAway": false, "stageSet": true,
                      "shown": { "onStage": ["host:sh_abc"], "screen": "g_ada" } }
        } }));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let room = lock(&harness.context.slot).status().room.unwrap();
        assert_eq!(
            room.shown,
            Some(crate::cloud_talk::CloudRoomShown {
                on_stage: vec!["host:sh_abc".to_string()],
                screen: Some("g_ada".to_string()),
                ..Default::default()
            })
        );
        let wire = serde_json::to_value(&room).unwrap();
        assert_eq!(
            wire["shown"],
            json!({ "onStage": ["host:sh_abc"], "screen": "g_ada" })
        );
    }

    /// The runner's on-stage people: the host first and always, no runner,
    /// no duplicate, no more than the runner takes.
    #[test]
    fn the_runners_on_stage_people_always_lead_with_the_host() {
        let person = |identity: &str, on_stage: bool| crate::cloud_talk::RunnerParticipant {
            identity: identity.to_string(),
            on_stage,
            ..Default::default()
        };
        assert_eq!(
            crate::cloud_talk::runner_on_stage("host:sh_abc", &[]),
            vec!["host:sh_abc".to_string()]
        );
        let people = vec![
            person("g_ada", true),
            person("host:sh_abc", false),
            person("runner:sh_abc", true),
            person("g_ada", true),
            person("", true),
            person("g_bo", false),
        ];
        assert_eq!(
            crate::cloud_talk::runner_on_stage("host:sh_abc", &people),
            vec!["host:sh_abc".to_string(), "g_ada".to_string()]
        );
        let crowd: Vec<_> = (0..12).map(|n| person(&format!("g_{n}"), true)).collect();
        assert_eq!(
            crate::cloud_talk::runner_on_stage("host:sh_abc", &crowd).len(),
            crate::cloud_talk::MAX_ON_STAGE
        );
    }

    /// Review L1: one lock sentence for talk shows, D15 B's, whether this
    /// computer refuses (no talk shows in the allowance) or the web's 403
    /// does; the web's refusal gives the camera back.
    #[tokio::test(start_paused = true)]
    async fn a_room_refused_for_the_plan_says_d15_bs_one_sentence() {
        assert_eq!(
            crate::cloud_talk::TALK_SHOWS_LOCK_MESSAGE,
            "Talk shows with guests come with Videorc Premium."
        );
        let harness = harness(true);
        let error = harness
            .context
            .open_room(Some("bearer".to_string()), room_open_params(), false)
            .await
            .expect_err("no talk shows in the allowance");
        assert_eq!(
            error.to_string(),
            crate::cloud_talk::TALK_SHOWS_LOCK_MESSAGE
        );
        lock(&harness.context.slot).entitlement = talk_entitlement();
        *harness.context.web.create.lock().unwrap() = Some(Err(CloudApiError::NotEntitled));
        let error = harness
            .context
            .open_room(Some("bearer".to_string()), room_open_params(), false)
            .await
            .expect_err("the web refuses the plan");
        assert_eq!(
            error
                .downcast_ref::<crate::cloud_talk::RoomOpenRefusal>()
                .map(|refusal| refusal.code()),
            Some("cloud-not-entitled")
        );
        assert_eq!(
            error.to_string(),
            crate::cloud_talk::TALK_SHOWS_LOCK_MESSAGE
        );
        assert_eq!(
            harness.camera.lock().unwrap().as_slice(),
            &[
                crate::cloud_talk::CameraHandover::Lend,
                crate::cloud_talk::CameraHandover::Return
            ]
        );
    }

    /// Plan 267 G2 (review): a room opens with the switch already offered
    /// when the create answer says the web takes guest channels, and an
    /// older web's answer (no `features`) opens it with nothing offered.
    #[tokio::test(start_paused = true)]
    async fn a_room_opens_with_guest_channels_offered_when_the_web_says_so() {
        for (offered, features) in [(true, true), (false, false)] {
            let harness = harness(true);
            lock(&harness.context.slot).entitlement = talk_entitlement();
            let mut created = created_talk();
            created.features = crate::cloud_talk::RoomFeatures {
                guest_channels: features,
            };
            *harness.context.web.create.lock().unwrap() = Some(Ok(created));
            let context = harness.context.clone();
            let open = tokio::spawn(async move {
                context
                    .open_room(Some("bearer".to_string()), room_open_params(), false)
                    .await
            });
            let mut server = harness.context.connector.accept().await;
            let _hello = server.next_frame().await;
            server.send(welcome_talk(false));
            let status = open.await.unwrap().unwrap();
            let room = status.room.expect("an open room");
            assert_eq!(room.guest_channels_available, offered);
            assert!(!room.guest_channels, "the switch starts off (D3)");
        }
        // A PATCH answer (the door) keeps the offer in step with the web.
        let harness = harness(true);
        let _control =
            crate::cloud_talk::open_talk_show_for_tests(&harness.context.slot, "sh_door", true);
        let status = harness
            .context
            .set_door(Some("bearer".to_string()), true)
            .await
            .unwrap();
        assert!(status.room.unwrap().guest_channels_available);
    }

    /// Plan 267 G2: the host's switch is its own PATCH (an older web that
    /// refuses the field leaves the door alone), and the answer lands in the
    /// room's status with the web's offer.
    #[tokio::test]
    async fn guest_channels_are_their_own_patch_and_reach_the_room_status() {
        let harness = harness(true);
        let _control =
            crate::cloud_talk::open_talk_show_for_tests(&harness.context.slot, "sh_gc", true);
        let before = lock(&harness.context.slot).status();
        let room = before.room.expect("a room");
        assert!(!room.guest_channels && !room.guest_channels_available);
        let status = harness
            .context
            .set_guest_channels(Some("bearer".to_string()), true)
            .await
            .expect("the fake web takes it");
        let room = status.room.expect("a room");
        assert!(room.guest_channels);
        assert!(room.guest_channels_available);
        let patches = harness.context.web.room_patches.lock().unwrap().clone();
        assert_eq!(
            serde_json::to_value(patches.last().unwrap()).unwrap(),
            json!({ "guestChannels": true })
        );
        // No bearer: refused before anything reaches the web.
        assert!(
            harness
                .context
                .set_guest_channels(None, false)
                .await
                .is_err()
        );
        assert_eq!(harness.context.web.room_patches.lock().unwrap().len(), 1);
    }

    /// Plan 224 D6: a take that records the camera refuses the lend, and
    /// nothing reaches the web.
    #[tokio::test(start_paused = true)]
    async fn open_the_room_is_refused_while_a_take_records_the_camera() {
        let harness = harness(true);
        lock(&harness.context.slot).entitlement = talk_entitlement();
        harness.camera_busy.store(true, Ordering::SeqCst);
        let error = harness
            .context
            .open_room(Some("bearer".to_string()), room_open_params(), false)
            .await
            .expect_err("refused");
        let refusal = error
            .downcast_ref::<crate::cloud_talk::RoomOpenRefusal>()
            .expect("a room refusal");
        assert_eq!(refusal.code(), "cloud-room-camera-busy");
        assert_eq!(
            harness.context.web.create_calls.load(Ordering::SeqCst),
            0,
            "nothing reached the web"
        );
        assert!(lock(&harness.context.slot).talk.is_none());
        // A running session refuses too, before the camera.
        harness.camera_busy.store(false, Ordering::SeqCst);
        let error = harness
            .context
            .open_room(Some("bearer".to_string()), room_open_params(), true)
            .await
            .expect_err("refused");
        assert_eq!(
            error
                .downcast_ref::<crate::cloud_talk::RoomOpenRefusal>()
                .map(|r| r.code()),
            Some("cloud-room-session-active")
        );
        assert!(harness.camera.lock().unwrap().is_empty());
    }

    /// Plan 224 C-G1: the stage, the guests' moves and the runner's restart.
    /// A removed guest leaves the stage at once; a runner that comes back
    /// without the stage gets it again; Go Live hands destinations over
    /// with no local leg; End livestream reports the runner's refusal.
    #[tokio::test(start_paused = true)]
    async fn the_stage_follows_the_host_and_the_room_survives_a_runner_restart() {
        let harness = harness(true);
        lock(&harness.context.slot).entitlement = talk_entitlement();
        *harness.context.web.create.lock().unwrap() = Some(Ok(created_talk()));
        harness
            .context
            .web
            .guests
            .lock()
            .unwrap()
            .push_back(crate::cloud_talk::GuestsAnswer {
                cursor: "2026-11-08T12:05:00Z".to_string(),
                declined_count: 0,
                guests: vec![crate::cloud_talk::CloudRoomGuest {
                    guest_id: "g_bo".to_string(),
                    name: "Bo".to_string(),
                    joined_at: "2026-11-08T12:03:00Z".to_string(),
                    muted: false,
                    screen_share_allowed: false,
                }],
                requests: vec![crate::cloud_talk::CloudRoomRequest {
                    request_id: "gr_ada".to_string(),
                    name: "Ada".to_string(),
                    asked_at: "2026-11-08T12:05:00Z".to_string(),
                    device: crate::cloud_talk::CloudGuestDevice::Phone,
                }],
            });
        let context = harness.context.clone();
        let open = tokio::spawn(async move {
            context
                .open_room(Some("bearer".to_string()), room_open_params(), false)
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome_talk(false));
        open.await.unwrap().unwrap();
        // The guests poll found Ada asking and Bo in: one request event.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            harness
                .requests
                .lock()
                .unwrap()
                .iter()
                .map(|r| r.request_id.clone())
                .collect::<Vec<_>>(),
            vec!["gr_ada".to_string()]
        );
        let status = lock(&harness.context.slot).status();
        let room = status.room.unwrap();
        assert_eq!(room.requests.len(), 1);
        assert_eq!(room.guests.len(), 1);
        // Plan 251: a runner draws one screen. Two are refused before the
        // socket, never narrowed to one without a word.
        let refused = harness
            .context
            .set_stage(
                serde_json::from_value(json!({
                    "layout": "screen-people",
                    "onStage": ["host:sh_abc", "g_bo"],
                    "screen": "host:sh_abc",
                    "screens": ["host:sh_abc", "g_bo"]
                }))
                .unwrap(),
            )
            .await
            .unwrap_err();
        assert_eq!(
            refused.to_string(),
            crate::cloud_talk::TWO_SCREENS_UNAVAILABLE_MESSAGE
        );
        // Bring Bo on: one stage.set with the whole stage.
        let context = harness.context.clone();
        let set = tokio::spawn(async move {
            context
                .set_stage(crate::cloud_talk::CloudStage {
                    layout: crate::cloud_talk::CloudStageLayout::SideBySide,
                    on_stage: vec!["host:sh_abc".to_string(), "g_bo".to_string()],
                    spotlight: None,
                    screen: None,
                    screens: Vec::new(),
                    host_shape: Some(crate::cloud_talk::CloudHostShape::Circle),
                })
                .await
        });
        let frame = server.next_frame().await;
        assert_eq!(frame["kind"], "stage.set");
        assert_eq!(frame["layout"], "side-by-side");
        assert_eq!(frame["onStage"], json!(["host:sh_abc", "g_bo"]));
        assert_eq!(frame["hostShape"], "circle");
        server.send(json!({ "t": "ack", "id": frame["id"], "ok": true }));
        let status = set.await.unwrap().unwrap();
        assert_eq!(status.room.unwrap().stage.on_stage.len(), 2);
        // Let Ada in: the web decides; the request leaves the list.
        let status = harness
            .context
            .decide_guest(
                Some("bearer".to_string()),
                crate::cloud_talk::GuestDecideParams {
                    request_id: "gr_ada".to_string(),
                    decision: crate::cloud_talk::GuestDecision::LetIn,
                },
            )
            .await
            .unwrap();
        assert!(status.room.unwrap().requests.is_empty());
        assert_eq!(
            harness.context.web.decisions.lock().unwrap().as_slice(),
            &[(
                "gr_ada".to_string(),
                crate::cloud_talk::GuestDecision::LetIn
            )]
        );
        // Remove Bo: the web removes, and the stage goes again without him.
        let context = harness.context.clone();
        let remove = tokio::spawn(async move {
            context
                .act_on_guest(
                    Some("bearer".to_string()),
                    crate::cloud_talk::GuestActParams {
                        guest_id: "g_bo".to_string(),
                        action: crate::cloud_talk::GuestAction::Remove,
                        name: None,
                    },
                )
                .await
        });
        let frame = server.next_frame().await;
        assert_eq!(frame["kind"], "stage.set");
        assert_eq!(frame["onStage"], json!(["host:sh_abc"]));
        server.send(json!({ "t": "ack", "id": frame["id"], "ok": true }));
        let status = remove.await.unwrap().unwrap();
        let room = status.room.unwrap();
        assert!(room.guests.is_empty());
        assert_eq!(room.stage.on_stage, vec!["host:sh_abc".to_string()]);
        // Go Live: destinations.set, no local leg, the room is live.
        let context = harness.context.clone();
        let go_live = tokio::spawn(async move {
            context
                .talk_go_live(
                    Some("bearer".to_string()),
                    destinations(),
                    vec!["youtube".to_string(), "twitch".to_string()],
                )
                .await
        });
        let frame = server.next_frame().await;
        assert_eq!(frame["kind"], "destinations.set");
        assert_eq!(frame["destinations"].as_array().unwrap().len(), 2);
        server.send(json!({ "t": "ack", "id": frame["id"], "ok": true }));
        let status = go_live.await.unwrap().unwrap();
        assert!(status.room.as_ref().unwrap().live);
        assert!(
            status.session_id.is_none(),
            "no local session feeds a talk show"
        );
        assert_eq!(
            harness
                .context
                .web
                .room_patches
                .lock()
                .unwrap()
                .last()
                .and_then(|patch| patch.platforms.clone()),
            Some(vec!["youtube".to_string(), "twitch".to_string()])
        );
        assert!(status.room.as_ref().unwrap().live_since.is_some());
        // End livestream (D17): `legs.end` with no payload, acked; the
        // desktop reads off air, the room stays open, the destinations are
        // forgotten so the next Go Live hands fresh ones over.
        let context = harness.context.clone();
        let end = tokio::spawn(async move { context.legs_end_of(None).await });
        let frame = server.next_frame().await;
        assert_eq!(frame["kind"], "legs.end");
        assert_eq!(frame.as_object().unwrap().len(), 3, "no payload: {frame}");
        server.send(json!({ "t": "ack", "id": frame["id"], "ok": true }));
        let status = end.await.unwrap().expect("legs.end is acked").status;
        let room = status.room.as_ref().unwrap();
        assert!(!room.live, "off air once the legs end");
        assert!(room.live_since.is_none());
        assert!(room.message.is_none());
        assert_eq!(room.phase, crate::cloud_talk::CloudRoomPhase::Open);
        assert!(
            lock(&harness.context.slot)
                .show
                .as_ref()
                .unwrap()
                .destinations
                .is_empty()
        );
        // The runner's phase stays `live` with no legs (the wire notes):
        // on air is the legs, never the phase.
        server.send(json!({ "t": "state", "state": {
            "phase": "live", "liveSeconds": 25, "feeds": [], "legs": [], "destinationsSet": true,
            "room": { "connected": true, "participants": [], "layout": "side-by-side", "hostAway": false, "stageSet": true }
        } }));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Live);
        assert!(
            !status.room.as_ref().unwrap().live,
            "phase live with no legs is not on air"
        );
        // Go Live again: a fresh destinations.set, on air with a fresh clock.
        let context = harness.context.clone();
        let again = tokio::spawn(async move {
            context
                .talk_go_live(
                    Some("bearer".to_string()),
                    destinations(),
                    vec!["youtube".to_string()],
                )
                .await
        });
        let frame = server.next_frame().await;
        assert_eq!(frame["kind"], "destinations.set");
        assert_eq!(frame["destinations"].as_array().unwrap().len(), 2);
        server.send(json!({ "t": "ack", "id": frame["id"], "ok": true }));
        let status = again.await.unwrap().unwrap();
        assert!(status.room.as_ref().unwrap().live);
        assert!(status.room.as_ref().unwrap().live_since.is_some());
        // A refusal names the runner's problem and changes nothing.
        let context = harness.context.clone();
        let end = tokio::spawn(async move { context.legs_end_of(None).await });
        let frame = server.next_frame().await;
        assert_eq!(frame["kind"], "legs.end");
        server.send(
            json!({ "t": "ack", "id": frame["id"], "ok": false, "error": "the fan-out is busy" }),
        );
        let error = end.await.unwrap().expect_err("refused");
        let expected =
            "Couldn't end the livestream: the fan-out is busy. Try again, or close the room.";
        assert_eq!(error.to_string(), expected);
        let status = lock(&harness.context.slot).status();
        assert!(status.room.as_ref().unwrap().live);
        assert_eq!(
            status.room.as_ref().unwrap().message.as_deref(),
            Some(expected)
        );
        // The runner restarts and comes back without the stage: it goes again.
        server.send(json!({ "t": "state", "state": {
            "phase": "live", "liveSeconds": 30, "feeds": [], "legs": [
                { "id": "youtube-main", "platform": "youtube", "label": "YouTube", "orientation": "horizontal", "state": "live" },
                { "id": "twitch-main", "platform": "twitch", "label": "Twitch", "orientation": "horizontal", "state": "live" }
            ],
            "destinationsSet": true, "restarts": 1,
            "room": { "connected": true, "participants": [], "layout": "solo", "hostAway": false, "stageSet": false }
        } }));
        let frame = server.next_frame().await;
        assert_eq!(
            frame["kind"], "stage.set",
            "the stage goes again after a restart"
        );
        assert_eq!(frame["onStage"], json!(["host:sh_abc"]));
        server.send(json!({ "t": "ack", "id": frame["id"], "ok": true }));
        // The runner ends the show: the room goes with it, the camera comes back.
        server.send(json!({ "t": "state", "state": { "phase": "ended", "endReason": "host-ended", "liveSeconds": 40, "feeds": [], "legs": [] } }));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let status = lock(&harness.context.slot).status();
        assert!(status.room.is_none());
        assert_eq!(status.phase, CloudPhase::Off);
        assert_eq!(
            harness.camera.lock().unwrap().as_slice(),
            &[
                crate::cloud_talk::CameraHandover::Lend,
                crate::cloud_talk::CameraHandover::Return
            ]
        );
        // Nothing the socket carried leaked the host token.
        for frame in harness.context.connector.sent.lock().unwrap().iter() {
            assert!(!frame.to_string().contains(HOST_TOKEN));
        }
    }

    fn welcome(phase: &str) -> Value {
        json!({ "t": "welcome", "state": { "phase": phase, "liveSeconds": 0, "feeds": [], "legs": [] } })
    }

    fn ack(id: &Value) -> Value {
        json!({ "t": "ack", "id": id, "ok": true })
    }

    /// The runner's legs for `destinations()`, both live.
    fn live_legs() -> Value {
        json!([
            { "id": "youtube-main", "platform": "youtube", "label": "YouTube", "orientation": "horizontal", "state": "live" },
            { "id": "twitch-main", "platform": "twitch", "label": "Twitch", "orientation": "horizontal", "state": "live" }
        ])
    }

    /// A reconnect to the same runner: it still holds its legs.
    fn welcome_with_legs(phase: &str) -> Value {
        json!({ "t": "welcome", "state": { "phase": phase, "liveSeconds": 0, "feeds": [], "legs": live_legs() } })
    }

    /// Go Live through the cloud up to the runner live with both legs, and
    /// the node's end of the socket.
    async fn live_show(harness: &Harness) -> FakeServer {
        live_show_with_hold_image(harness, None).await
    }

    async fn live_show_with_hold_image(harness: &Harness, png: Option<&str>) -> FakeServer {
        let png = png.map(str::to_string);
        let sent_png = png.clone();
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        let context = harness.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-1",
                    Some("bearer".to_string()),
                    vec![ShowOutputSpec {
                        orientation: StreamOutputOrientation::Horizontal,
                        width: 1920,
                        height: 1080,
                        fps: 60,
                        video_kbps: 6000,
                        audio_kbps: 160,
                    }],
                    destinations(),
                    sent_png,
                )
                .await
        });
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(welcome("starting"));
        let set = server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        assert_eq!(set["replace"], true, "the hand-over replaces (M3)");
        server.send(ack(&set["id"]));
        if png.is_some() {
            let image = server.next_frame().await;
            assert_eq!(image["kind"], "hold.image.set");
            server.send(ack(&image["id"]));
        }
        assert!(matches!(
            prepare.await.unwrap().unwrap(),
            PrepareOutcome::Cloud(_)
        ));
        server.send(json!({ "t": "state", "state": {
            "phase": "live", "liveSeconds": 3, "feeds": [], "legs": live_legs()
        }}));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;
        server
    }

    /// Polls in 1 ms steps of paused time, so backoff timers run as needed.
    async fn wait_until(mut done: impl FnMut() -> bool) {
        for _ in 0..30_000 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        panic!("the condition never held in 30 s of paused time");
    }

    /// `wait_until` with its own budget of paused seconds.
    async fn wait_until_within(seconds: u64, mut done: impl FnMut() -> bool) {
        for _ in 0..(seconds * 1000) {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        panic!("the condition never held in {seconds} s of paused time");
    }

    async fn wait_for_phase(slot: &CloudShowSlot, phase: CloudPhase) {
        for _ in 0..10_000 {
            if lock(slot).phase() == phase {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        panic!("phase never became {phase:?}, is {:?}", lock(slot).phase());
    }

    #[test]
    fn settings_default_to_on_with_a_30_minute_hold_and_validate_the_choices() {
        let settings = CloudSettings::default();
        assert_eq!(settings.enabled, None);
        assert!(settings.switch_on());
        assert_eq!(settings.hold_max_seconds, 1800);
        assert_eq!(HOLD_MAX_CHOICES, [300, 900, 1800, 3600]);
        // A stored value outside the choices reads as the default.
        let odd = CloudSettings {
            hold_max_seconds: 1234,
            ..CloudSettings::default()
        }
        .normalized();
        assert_eq!(odd.hold_max_seconds, 1800);
        let mut settings = CloudSettings::default();
        assert!(
            settings
                .apply(&CloudSettingsPatch {
                    hold_max_seconds: Some(1000),
                    ..CloudSettingsPatch::default()
                })
                .is_err()
        );
        settings
            .apply(&CloudSettingsPatch {
                enabled: Some(false),
                hold_max_seconds: Some(900),
                hold_image_screen_id: Some(Some(" screen-1 ".to_string())),
            })
            .unwrap();
        assert_eq!(settings.enabled, Some(false));
        assert!(!settings.switch_on());
        assert_eq!(settings.hold_max_seconds, 900);
        assert_eq!(settings.hold_image_screen_id.as_deref(), Some("screen-1"));
        // `null` clears the image; an absent key leaves it.
        let patch: CloudSettingsPatch =
            serde_json::from_str(r#"{"holdImageScreenId":null}"#).unwrap();
        assert_eq!(patch.hold_image_screen_id, Some(None));
        settings.apply(&patch).unwrap();
        assert_eq!(settings.hold_image_screen_id, None);
        let patch: CloudSettingsPatch = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert_eq!(patch.hold_image_screen_id, None);
        // Persisted JSON never carries a null (the serde-null trap).
        let value = serde_json::to_value(CloudSettings::default()).unwrap();
        assert_eq!(value, json!({ "holdMaxSeconds": 1800 }));
    }

    fn high_risk_fixture(pointer: &str) -> Value {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../protocol-fixtures/high-risk-contracts.json"
        ))
        .expect("the shared protocol fixture is valid JSON");
        fixture
            .pointer(pointer)
            .unwrap_or_else(|| panic!("the shared protocol fixture is missing {pointer}"))
            .clone()
    }

    // The `cloud.state` event and every `cloud.*` answer: the TypeScript
    // strict schema validates the same JSON (protocol-contract-fixtures.test.ts),
    // so a renamed field or a `null` where the schema says absent fails here
    // first (the serde-null trap).
    #[test]
    fn shared_high_risk_contract_fixture_matches_the_cloud_status() {
        for pointer in [
            "/cloud/statusHold",
            "/cloud/statusOff",
            "/cloud/statusFallback",
            "/cloud/statusTest",
            "/cloud/statusTalk",
            "/cloud/statusOnAirElsewhere",
            "/cloud/statusWaiting",
            "/cloud/statusLiveInterval",
        ] {
            let wire = high_risk_fixture(pointer);
            let status: CloudStatus = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(status).unwrap(), wire, "{pointer}");
        }
        // Plan 260 S1.8b: the room's presentation event, as the renderer
        // validates it (`cloud.room.presentation`).
        let presentation = high_risk_fixture("/cloud/roomPresentationEvent");
        let event: crate::cloud_talk::CloudRoomPresentationEvent =
            serde_json::from_value(presentation.clone()).unwrap();
        assert_eq!(serde_json::to_value(&event).unwrap(), presentation);
        assert_eq!(
            event.graphics.unwrap().state,
            crate::cloud_talk::RoomPresentationState::Waiting
        );
        // The avatar and scene content the Studio hands the backend's room.
        let avatar = high_risk_fixture("/cloud/roomAvatarSetParams");
        let params: crate::cloud_talk::CloudRoomAvatarSetParams =
            serde_json::from_value(avatar.clone()).unwrap();
        assert_eq!(serde_json::to_value(&params).unwrap(), avatar);
        let scene = high_risk_fixture("/cloud/roomSceneCommitParams");
        let params: crate::cloud_talk::CloudRoomSceneCommitParams =
            serde_json::from_value(scene.clone()).unwrap();
        assert_eq!(serde_json::to_value(&params).unwrap(), scene);
        assert_eq!(params.assets[0].mime, "image/webp");
        // `cloud.room.microphone.set`: the room microphone bridge's settings.
        let microphone = high_risk_fixture("/cloud/roomMicrophoneSetParams");
        let params: crate::cloud_talk::CloudRoomMediaSetParams =
            serde_json::from_value(microphone.clone()).unwrap();
        assert_eq!(serde_json::to_value(&params).unwrap(), microphone);
        assert!(
            params
                .microphone
                .as_ref()
                .is_some_and(|settings| settings.valid())
        );
        // `cloud.room.camera.set`: the same type, the camera's kind.
        let camera = high_risk_fixture("/cloud/roomCameraSetParams");
        let params: crate::cloud_talk::CloudRoomMediaSetParams =
            serde_json::from_value(camera.clone()).unwrap();
        assert_eq!(serde_json::to_value(&params).unwrap(), camera);
        assert!(params.microphone.is_none());
        assert!(
            params
                .camera
                .as_ref()
                .is_some_and(|settings| settings.valid())
        );
        // The room's other people and the monitor (S1.8d).
        let people = high_risk_fixture("/cloud/roomPresentationPeopleEvent");
        let parsed: crate::cloud_talk::CloudRoomPresentationEvent =
            serde_json::from_value(people.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), people);
        let media = parsed.media.unwrap();
        assert_eq!(media.people[0].identity, "g_ada");
        assert!(media.monitor.is_some_and(|monitor| monitor.video));
        // `cloud.room.aux.set` and the aux track's status.
        let aux: crate::cloud_talk::CloudRoomAuxSetParams =
            serde_json::from_value(high_risk_fixture("/cloud/roomAuxSetParams")).unwrap();
        assert!(aux.valid() && aux.sounds && aux.system.enabled);
        let event = high_risk_fixture("/cloud/roomPresentationAuxEvent");
        let parsed: crate::cloud_talk::CloudRoomPresentationEvent =
            serde_json::from_value(event.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), event);
        assert_eq!(
            parsed.media.unwrap().aux.unwrap().state,
            crate::cloud_talk::RoomAuxState::Published
        );
        // `cloud.room.routing.set`: the program's speech and auxiliary audio.
        let routing = high_risk_fixture("/cloud/roomRoutingSetParams");
        let settings: crate::cloud_talk::ProgramAudioSettings =
            serde_json::from_value(routing.clone()).unwrap();
        assert!(settings.valid());
        assert!((settings.speech_gain - 0.5).abs() < 1e-9);
        assert!(settings.auxiliary_muted);
        // `cloud.room.screen.set`: the scene's screen by its native id.
        let screen = high_risk_fixture("/cloud/roomScreenSetParams");
        let params: crate::cloud_talk::CloudRoomMediaSetParams =
            serde_json::from_value(screen.clone()).unwrap();
        assert_eq!(serde_json::to_value(&params).unwrap(), screen);
        assert!(
            params
                .screen
                .as_ref()
                .is_some_and(|settings| settings.valid())
        );
        // The host's media on `cloud.room.presentation`, the screen's privacy
        // as the renderer's room reported it.
        let media = high_risk_fixture("/cloud/roomPresentationMediaEvent");
        let event: crate::cloud_talk::CloudRoomPresentationEvent =
            serde_json::from_value(media.clone()).unwrap();
        assert_eq!(serde_json::to_value(&event).unwrap(), media);
        let screen = event.media.unwrap().screen.unwrap();
        assert_eq!(
            screen.status,
            crate::cloud_talk::RoomScreenPrivacyState::Observed
        );
        assert_eq!(screen.observations.len(), 1);
        // `cloud.room.avatar.motion` carries one motion message as it is.
        let motion = high_risk_fixture("/cloud/roomAvatarMotionParams");
        assert!(motion["message"].is_object());
        assert!(serde_json::to_vec(&motion["message"]).unwrap().len() <= 16 * 1024);
        let patch: CloudSettingsPatch =
            serde_json::from_value(high_risk_fixture("/cloud/settingsPatch")).unwrap();
        assert_eq!(patch.enabled, Some(false));
        assert_eq!(patch.hold_max_seconds, Some(900));
        assert_eq!(patch.hold_image_screen_id, Some(None));
        // What the runtime emits for an untouched slot is the statusOff shape.
        assert_eq!(
            serde_json::to_value(CloudShowRuntime::default().status()).unwrap(),
            high_risk_fixture("/cloud/statusOff")
        );
        // C6b: the renderer's `cloud.selftest.run` params parse into the outputs
        // the show is created with (the audio rate is the feed's, added later).
        let params: CloudTestParams =
            serde_json::from_value(high_risk_fixture("/cloud/testRunParams")).unwrap();
        assert_eq!(params.outputs.len(), 1);
        assert_eq!(params.outputs[0].video_kbps, 6000);
        assert_eq!(params.ffmpeg_path, None);
    }

    #[test]
    fn cloud_device_names_are_plain_and_air_ids_stay_private() {
        assert_eq!(
            sanitize_device_name("  My\0Mac\u{0085}://studio  "),
            "MyMac studio"
        );
        assert_eq!(sanitize_device_name(&"é".repeat(50)).chars().count(), 40);
        assert_eq!(sanitize_device_name("\n"), "This computer");
        let mut runtime = CloudShowRuntime::default();
        let wire = json!({"onAir":{"deviceId":runtime.device.id,"name":"Mac", "kind":"computer","source":"feed","waiting":false,"since":"now"},"legs":[{"id":"yt","platform":"youtube","label":"YouTube","orientation":"horizontal","state":"live","broadcastId":"abc_123"}]});
        runtime.runner = Some(serde_json::from_value(wire).unwrap());
        assert_eq!(
            runtime.runner.as_ref().unwrap().legs[0]
                .broadcast_id
                .as_deref(),
            Some("abc_123")
        );
        let value = serde_json::to_value(runtime.status()).unwrap();
        assert_eq!(value["onAir"]["thisDevice"], true);
        assert!(value["onAir"].get("deviceId").is_none());
        assert!(!format!("{:?}", runtime.device).contains(&runtime.device.id));
    }

    #[test]
    fn go_live_decision_follows_the_switch_the_entitlement_and_the_hours() {
        let mut runtime = CloudShowRuntime::default();
        // Default on, but no cloud block (Basic, an older web): direct and
        // silent, because nobody expected the cloud.
        assert_eq!(
            decide_go_live(&runtime, true),
            GoLiveDecision::DirectByChoice
        );
        // A Premium account during the rollout: the block says not enabled.
        runtime.entitlement.cloud = Some(AiCapabilitiesCloud {
            enabled: false,
            seconds_per_month: 36_000,
            ..AiCapabilitiesCloud::default()
        });
        assert_eq!(
            decide_go_live(&runtime, true),
            GoLiveDecision::DirectByChoice
        );
        runtime.entitlement.cloud = Some(AiCapabilitiesCloud {
            enabled: true,
            seconds_per_month: 36_000,
            seconds_used: 35_800,
            ..AiCapabilitiesCloud::default()
        });
        // 200 s left is under the 5-minute floor (D18).
        assert_eq!(
            decide_go_live(&runtime, true),
            GoLiveDecision::DirectWithReason(CloudFallbackReason::CloudHoursUsedUp)
        );
        runtime.entitlement.cloud.as_mut().unwrap().seconds_used = 35_700;
        assert_eq!(decide_go_live(&runtime, true), GoLiveDecision::Cloud);
        // Signed out: nothing vouches for the account, and nothing is said.
        assert_eq!(
            decide_go_live(&runtime, false),
            GoLiveDecision::DirectByChoice
        );
        // The user's switch wins silently.
        runtime.settings.enabled = Some(false);
        assert_eq!(
            decide_go_live(&runtime, true),
            GoLiveDecision::DirectByChoice
        );
        assert!(!runtime.cloud_mode_on());
    }

    #[tokio::test]
    async fn direct_streaming_never_prepares_cloud_certificates() {
        for (entitled, signed_in, enabled) in [
            (false, false, true),
            (false, true, true),
            (true, true, false),
        ] {
            let harness = harness(entitled);
            lock(&harness.context.slot).settings.enabled = Some(enabled);
            let outcome = harness
                .context
                .prepare_session_with_feed_setup(
                    "direct",
                    signed_in.then(|| "bearer".into()),
                    test_outputs(),
                    destinations(),
                    async { anyhow::bail!("a cloud CA path containing [brackets] is invalid") },
                )
                .await
                .unwrap();
            assert!(matches!(outcome, PrepareOutcome::Direct));
            assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
        }
        let harness = harness(true);
        let error = harness
            .context
            .prepare_session_with_feed_setup(
                "cloud",
                Some("bearer".into()),
                test_outputs(),
                destinations(),
                async { anyhow::bail!("invalid cloud CA path") },
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("invalid cloud CA path"));
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_relaunch_looks_for_a_live_show_whenever_the_account_could_own_one() {
        let mut runtime = CloudShowRuntime::default();
        // Basic, or signed out: no request at all.
        assert!(!runtime.may_own_a_show());
        // The rollback switch off: the block says not enabled, the plan stays.
        runtime.entitlement = CloudEntitlement {
            plan: Some(EntitlementPlan::Max),
            cloud: Some(AiCapabilitiesCloud {
                enabled: false,
                ..AiCapabilitiesCloud::default()
            }),
        };
        assert!(runtime.may_own_a_show());
        runtime.entitlement.cloud.as_mut().unwrap().enabled = true;
        assert!(runtime.may_own_a_show());
    }

    #[test]
    fn web_failures_map_onto_the_one_toast_reason() {
        let classify =
            |status, code| classify_cloud_failure(status, code, "m".to_string(), None, None);
        assert_eq!(classify(401, "x"), CloudApiError::Unauthorized);
        assert_eq!(
            classify(403, "cloud-not-entitled"),
            CloudApiError::NotEntitled
        );
        assert_eq!(
            classify(409, "cloud-show-live"),
            CloudApiError::ShowLive(None)
        );
        assert_eq!(
            classify(429, "cloud-hours-used-up"),
            CloudApiError::HoursUsedUp { reset_at: None }
        );
        assert_eq!(classify(503, "cloud-disabled"), CloudApiError::Disabled);
        assert_eq!(classify(503, "cloud-full"), CloudApiError::Full);
        assert_eq!(
            classify(503, "cloud-node-unreachable"),
            CloudApiError::NodeUnreachable
        );
        assert_eq!(
            classify(403, "cloud-not-entitled").fallback_reason(),
            Some(CloudFallbackReason::NotEntitled)
        );
        assert_eq!(
            classify(429, "cloud-hours-used-up").fallback_reason(),
            Some(CloudFallbackReason::CloudHoursUsedUp)
        );
        assert_eq!(
            classify(503, "cloud-disabled").fallback_reason(),
            Some(CloudFallbackReason::CloudDisabled)
        );
        assert_eq!(
            classify(503, "cloud-full").fallback_reason(),
            Some(CloudFallbackReason::CloudFull)
        );
        assert_eq!(
            classify(503, "cloud-node-unreachable").fallback_reason(),
            Some(CloudFallbackReason::CloudNodeUnreachable)
        );
        assert_eq!(
            classify(502, "bad-gateway").fallback_reason(),
            Some(CloudFallbackReason::CloudNodeUnreachable)
        );
        // The web's code for a node that answered but refused the show
        // (lane 3 R2): still a 5xx, so the desktop streams directly.
        assert_eq!(
            classify(502, "cloud-node-rejected").fallback_reason(),
            Some(CloudFallbackReason::CloudNodeUnreachable)
        );
        // An odd frame size the web refuses before any node is asked is the
        // desktop's bug: an error to show, never a silent fallback.
        assert_eq!(classify(400, "invalid-cloud-show").fallback_reason(), None);
        // The web's create rate limit (C-W6): stream directly and say why,
        // never fail the start.
        assert_eq!(
            classify_cloud_failure(
                429,
                "cloud-show-limit",
                "m".to_string(),
                None,
                Some("2026-10-21T11:00:00Z".to_string())
            ),
            CloudApiError::ShowLimit {
                reset_at: Some("2026-10-21T11:00:00Z".to_string())
            }
        );
        assert_eq!(
            classify(429, "cloud-show-limit").fallback_reason(),
            Some(CloudFallbackReason::CloudShowLimit)
        );
        // Sign in and "a show is live" are errors to show, never a fallback.
        assert_eq!(classify(401, "x").fallback_reason(), None);
        assert_eq!(classify(409, "cloud-show-live").fallback_reason(), None);
        assert_eq!(classify(400, "bad-request").fallback_reason(), None);
        for reason in [
            CloudFallbackReason::CloudDisabled,
            CloudFallbackReason::CloudFull,
            CloudFallbackReason::CloudHoursUsedUp,
            CloudFallbackReason::CloudNodeUnreachable,
            CloudFallbackReason::CloudShowLimit,
            CloudFallbackReason::NotEntitled,
            CloudFallbackReason::CloudQuality,
            CloudFallbackReason::CloudUnchecked,
        ] {
            let wire = serde_json::to_value(reason).unwrap();
            assert!(
                matches!(
                    wire.as_str(),
                    Some(
                        "cloud-disabled"
                            | "cloud-full"
                            | "cloud-hours-used-up"
                            | "cloud-node-unreachable"
                            | "cloud-show-limit"
                            | "not-entitled"
                            | "cloud-quality"
                            | "cloud-unchecked"
                    )
                ),
                "{wire}"
            );
        }
    }

    #[test]
    fn runner_legs_map_into_the_leg_model_and_unknown_values_stay_safe() {
        let leg: RunnerLeg = serde_json::from_value(json!({
            "id": "youtube-main", "platform": "youtube", "label": "YouTube",
            "orientation": "horizontal", "state": "reconnecting", "since": "2026-10-16T10:00:00Z",
            "error": "EOF from ingest"
        }))
        .unwrap();
        let runtime = runner_leg_to_runtime(&leg);
        assert_eq!(runtime.target_id, "youtube-main");
        assert_eq!(runtime.platform, StreamPlatform::Youtube);
        assert_eq!(runtime.state, StreamTargetState::Reconnecting);
        assert_eq!(runtime.message.as_deref(), Some("EOF from ingest"));
        assert_eq!(runtime.redacted_url, None);
        for (wire, expected) in [
            ("connecting", StreamTargetState::Connecting),
            ("live", StreamTargetState::Live),
            ("failed", StreamTargetState::Failed),
            ("ended", StreamTargetState::Stopped),
            ("something-new", StreamTargetState::Warning),
        ] {
            let leg = RunnerLeg {
                broadcast_id: None,
                state: wire.to_string(),
                ..RunnerLeg::default()
            };
            assert_eq!(runner_leg_to_runtime(&leg).state, expected, "{wire}");
        }
        let unknown_platform = RunnerLeg {
            broadcast_id: None,
            platform: "mastodon-live".to_string(),
            ..RunnerLeg::default()
        };
        assert_eq!(
            runner_leg_to_runtime(&unknown_platform).platform,
            StreamPlatform::Custom
        );
        // A runner one release ahead: unknown frames and phases never break.
        let frame: RunnerFrame = serde_json::from_str(r#"{"t":"metrics","cpu":0.4}"#).unwrap();
        assert!(matches!(frame, RunnerFrame::Unknown));
        let state: RunnerState =
            serde_json::from_str(r#"{"phase":"warming","newField":1}"#).unwrap();
        assert_eq!(state.phase, "warming");
    }

    // Lane 5 S5: the control socket carries the token and every key, so a
    // release build refuses a node without TLS. Dev builds keep `ws://` for
    // the local agent the smokes run.
    #[test]
    fn a_release_build_speaks_to_a_node_over_tls_only() {
        let wss = "wss://eu-hel-1.live.videorc.com:9443/v1/shows/sh_abc/control";
        assert_eq!(control_url_problem(wss, false), None);
        assert_eq!(control_url_problem(wss, true), None);
        for refused in [
            "ws://eu-hel-1.live.videorc.com:9443/v1/shows/sh_abc/control",
            "ws://127.0.0.1:9443/v1/shows/sh_abc/control",
            "https://eu-hel-1.live.videorc.com/v1/shows/sh_abc/control",
            "not a url",
        ] {
            assert!(control_url_problem(refused, false).is_some(), "{refused}");
        }
        assert_eq!(
            control_url_problem("ws://127.0.0.1:9443/v1/shows/sh_abc/control", true),
            None
        );
        assert!(control_url_problem("http://127.0.0.1:9443/x", true).is_some());
        assert!(
            !control_url_problem("ws://x/y", false)
                .unwrap()
                .contains("ws://")
        );
    }

    // The web's create rate limit (C-W6): the 13th Go Live in an hour streams
    // directly and says why. Nothing connects and nothing is ended.
    #[tokio::test(start_paused = true)]
    async fn a_go_live_past_the_hours_show_limit_streams_directly_with_its_reason() {
        let harness = harness(true);
        *harness.context.web.create.lock().unwrap() = Some(Err(CloudApiError::ShowLimit {
            reset_at: Some("2026-10-22T01:00:00Z".to_string()),
        }));
        let outcome = harness
            .context
            .prepare_session(
                "session-13",
                Some("bearer".to_string()),
                Vec::new(),
                destinations(),
                None,
            )
            .await
            .expect("the limit is a fallback, never a failed start");
        assert!(matches!(outcome, PrepareOutcome::Direct));
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
        let status = lock(&harness.context.slot).status();
        let fallback = status.fallback.expect("the reason is kept for the toast");
        assert_eq!(fallback.reason, CloudFallbackReason::CloudShowLimit);
        assert_eq!(fallback.session_id, "session-13");
        assert_eq!(status.phase, CloudPhase::Off);
        assert_eq!(status.show, None);
        // The next Go Live asks the web again: the limit is the web's to lift.
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        let context = harness.context.clone();
        let next = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-14",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(welcome("starting"));
        let set = server.next_frame().await;
        server.send(ack(&set["id"]));
        assert!(matches!(
            next.await.unwrap().unwrap(),
            PrepareOutcome::Cloud(_)
        ));
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 2);
    }

    // The ingest is checked before the socket opens: a node this computer
    // can't feed securely never receives a key, so direct is safe.
    #[tokio::test(start_paused = true)]
    async fn an_ingest_this_computer_cannot_feed_streams_directly_before_any_key_leaves() {
        let harness = harness(true);
        let mut bad = created();
        bad.ingest[0].server_url = "not a url".to_string();
        *harness.context.web.create.lock().unwrap() = Some(Ok(bad));
        let outcome = harness
            .context
            .prepare_session(
                "session-1",
                Some("bearer".to_string()),
                Vec::new(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Direct));
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
        assert!(harness.context.connector.sent.lock().unwrap().is_empty());
        assert_eq!(
            *harness.context.web.end_calls.lock().unwrap(),
            vec!["sh_abc".to_string()]
        );
        let status = lock(&harness.context.slot).status();
        assert_eq!(
            status.fallback.map(|fallback| fallback.reason),
            Some(CloudFallbackReason::CloudNodeUnreachable)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_goes_live_through_the_cloud_holds_reconnects_and_ends() {
        let harness = harness(true);
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        let context = harness.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-1",
                    Some("bearer".to_string()),
                    vec![ShowOutputSpec {
                        orientation: StreamOutputOrientation::Horizontal,
                        width: 1920,
                        height: 1080,
                        fps: 60,
                        video_kbps: 6000,
                        audio_kbps: 160,
                    }],
                    destinations(),
                    Some("iVBORw0KGgo=".to_string()),
                )
                .await
        });

        // 1. hello carries the show token; welcome puts the show in Connecting.
        let mut server = harness.context.connector.accept().await;
        let hello = server.next_frame().await;
        assert_eq!(hello["t"], "hello");
        assert_eq!(hello["token"], TOKEN);
        assert_eq!(hello["client"]["app"], "desktop");
        server.send(welcome("starting"));

        // 2. The hand-over: destinations.set with the plain urls, then the
        //    hold image; the start returns only after the ack.
        let set = server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        assert_eq!(set["destinations"][0]["id"], "youtube-main");
        assert_eq!(set["destinations"][0]["platform"], "youtube");
        assert_eq!(
            set["destinations"][0]["url"],
            format!("rtmps://a.rtmp.youtube.com/live2/{YOUTUBE_KEY}")
        );
        assert_eq!(set["destinations"][1]["id"], "twitch-main");
        // Plan 222 review M3: the hand-over replaces the runner's legs.
        assert_eq!(set["replace"], true);
        server.send(ack(&set["id"]));
        let hold_image = server.next_frame().await;
        assert_eq!(hold_image["kind"], "hold.image.set");
        assert_eq!(hold_image["pngBase64"], "iVBORw0KGgo=");
        server.send(ack(&hold_image["id"]));
        let outcome = prepare.await.unwrap().unwrap();
        let PrepareOutcome::Cloud(handover) = outcome else {
            panic!("expected a cloud hand-over");
        };
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(handover.ingest[0].stream_key, INGEST_KEY);
        assert_eq!(
            handover.ingest[0].server_url,
            "rtmps://eu-hel-1.live.videorc.com:1936/live"
        );
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 1);
        // The show is remembered across a relaunch from now on (lane 3 F2).
        assert_eq!(
            *harness.remembered.lock().unwrap(),
            vec![Some("sh_abc".to_string())]
        );
        {
            let status = lock(&harness.context.slot).status();
            assert_eq!(status.phase, CloudPhase::Connecting);
            assert_eq!(status.session_id.as_deref(), Some("session-1"));
            assert_eq!(status.show.as_ref().unwrap().id, "sh_abc");
            assert!(!status.show.as_ref().unwrap().resumable);
            assert!(status.connected);
            // The create answer's allowance replaced the cached one.
            assert_eq!(status.allowance.as_ref().unwrap().seconds_used, 1_200);
        }

        // 3. The runner goes live: Live, and the legs reach the session's model.
        server.send(json!({ "t": "state", "state": {
            "phase": "live", "liveSeconds": 3,
            "feeds": [{ "orientation": "horizontal", "connected": true, "kbps": 5900 }],
            "legs": [
                { "id": "youtube-main", "platform": "youtube", "label": "YouTube", "orientation": "horizontal", "state": "live" },
                { "id": "twitch-main", "platform": "twitch", "label": "Twitch", "orientation": "horizontal", "state": "connecting" }
            ]
        }}));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;
        {
            let legs = harness.legs.lock().unwrap();
            let (session, runtime) = legs.last().expect("legs reached the session");
            assert_eq!(session, "session-1");
            assert_eq!(runtime[0].target_id, "youtube-main");
            assert_eq!(runtime[0].state, StreamTargetState::Live);
            assert_eq!(runtime[1].state, StreamTargetState::Connecting);
        }
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.feeds[0].kbps, Some(5900));
        assert_eq!(status.live_seconds, Some(3));

        // 4. The desktop pings every 5 s.
        tokio::time::advance(Duration::from_millis(5_100)).await;
        let ping = server.next_frame().await;
        assert_eq!(ping["t"], "ping");
        server.send(json!({ "t": "pong" }));

        // 5. The feed drops: the runner holds, its legs stay up. The desktop
        //    shows Hold.
        server.send(json!({ "t": "state", "state": {
            "phase": "hold", "liveSeconds": 40,
            "hold": { "active": true, "since": "2026-10-16T10:01:00Z", "reason": "feed-lost", "remainingSeconds": 1790 },
            "feeds": [{ "orientation": "horizontal", "connected": false }], "legs": live_legs()
        }}));
        wait_for_phase(&harness.context.slot, CloudPhase::Hold).await;
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.hold.as_ref().unwrap().remaining_seconds, Some(1790));
        assert_eq!(
            status.hold.as_ref().unwrap().reason.as_deref(),
            Some("feed-lost")
        );

        // 6. The socket drops: Connecting, never Failed, and no direct legs.
        //    The reconnect says hello again and the show carries on.
        server.drop_socket();
        wait_for_phase(&harness.context.slot, CloudPhase::Connecting).await;
        assert!(
            !lock(&harness.context.slot)
                .status()
                .direct_fallback_available
        );
        tokio::time::advance(Duration::from_millis(1_100)).await;
        let mut server = harness.context.connector.accept().await;
        let hello = server.next_frame().await;
        assert_eq!(hello["t"], "hello");
        server.send(welcome_with_legs("live"));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 2);
        // The same runner: nothing is handed over again.
        assert_eq!(lock(&harness.context.slot).status().restart, None);
        // The web was never asked: one dropped socket is not a lost show.
        assert_eq!(harness.context.web.current_calls.load(Ordering::SeqCst), 0);

        // 7. Stop: show.end on the socket, POST end on the web, then Off.
        let context = harness.context.clone();
        let stop = tokio::spawn(async move {
            context
                .on_session_stopped("session-1", Some("bearer".to_string()))
                .await
        });
        let end = server.next_frame().await;
        assert_eq!(end["kind"], "show.end");
        server.send(ack(&end["id"]));
        stop.await.unwrap();
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Off);
        assert_eq!(status.show, None);
        assert_eq!(status.end_reason.as_deref(), Some("ended-by-host"));
        assert_eq!(
            *harness.context.web.end_calls.lock().unwrap(),
            vec!["sh_abc".to_string()]
        );
        // Ended here: nothing is left to remember.
        assert_eq!(
            *harness.remembered.lock().unwrap(),
            vec![Some("sh_abc".to_string()), None]
        );
        let phases: Vec<CloudPhase> = harness
            .emitted
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.phase)
            .collect();
        assert!(phases.contains(&CloudPhase::Connecting));
        assert!(phases.contains(&CloudPhase::Live));
        assert!(phases.contains(&CloudPhase::Hold));
        assert!(phases.contains(&CloudPhase::Ending));
        assert_eq!(phases.last(), Some(&CloudPhase::Off));
    }

    // Plan 184 "When things break": the runner crashes, the agent restarts it,
    // and it resumes in hold without destinations (they live in memory only).
    // The desktop sends them again on the new socket, the rows show
    // Reconnecting, and the host reads "Videorc Cloud restarted your show".
    #[tokio::test(start_paused = true)]
    async fn a_restarted_runner_gets_the_destinations_again_and_the_host_is_told() {
        let harness = harness(true);
        let server = live_show(&harness).await;
        server.drop_socket();
        wait_for_phase(&harness.context.slot, CloudPhase::Connecting).await;
        tokio::time::advance(Duration::from_millis(1_100)).await;

        // The restarted runner: hold, no legs.
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(json!({ "t": "welcome", "state": {
            "phase": "hold", "liveSeconds": 38,
            "hold": { "active": true, "reason": "feed-lost" }, "feeds": [], "legs": []
        }}));
        let set = server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        // The re-send is the upsert, never `replace` (M3).
        assert!(set.get("replace").is_none(), "{set}");
        assert_eq!(set["destinations"][0]["id"], "youtube-main");
        assert_eq!(
            set["destinations"][0]["url"],
            format!("rtmps://a.rtmp.youtube.com/live2/{YOUTUBE_KEY}")
        );
        assert_eq!(set["destinations"][1]["id"], "twitch-main");
        server.send(ack(&set["id"]));
        {
            let status = lock(&harness.context.slot).status();
            let restart = status.restart.expect("the restart is reported");
            assert!(restart.destinations_resent);
            // The show carries on: never Failed, never direct.
            assert_eq!(status.phase, CloudPhase::Hold);
            assert!(!status.direct_fallback_available);
            // The old rows no longer read live.
            let legs = harness.legs.lock().unwrap();
            let (session, rows) = legs.last().unwrap();
            assert_eq!(session, "session-1");
            assert_eq!(rows.len(), 2);
            assert!(
                rows.iter()
                    .all(|row| row.state == StreamTargetState::Reconnecting)
            );
            assert_eq!(rows[0].target_id, "youtube-main");
            assert_eq!(rows[0].platform, StreamPlatform::Youtube);
        }
        // Once per socket: another empty state sends nothing more.
        server.send(json!({ "t": "state", "state": {
            "phase": "hold", "liveSeconds": 39, "feeds": [], "legs": []
        }}));
        tokio::time::advance(Duration::from_millis(5_100)).await;
        assert_eq!(server.next_frame().await["t"], "ping");

        // The legs come back: their own states reach the session again.
        server.send(json!({ "t": "state", "state": {
            "phase": "live", "liveSeconds": 42, "feeds": [], "legs": live_legs()
        }}));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;
        let rows = harness.legs.lock().unwrap().last().unwrap().1.clone();
        assert!(rows.iter().all(|row| row.state == StreamTargetState::Live));
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 1);
        // The restart frame went to the node only, never to the renderer.
        let emitted = serde_json::to_string(&*harness.emitted.lock().unwrap()).unwrap();
        assert!(!emitted.contains(YOUTUBE_KEY) && !emitted.contains(TWITCH_KEY));
    }

    // C-C3: the agent hands a restarted runner its destinations itself; the
    // desktop only tells the host, and sends nothing.
    #[tokio::test(start_paused = true)]
    async fn a_runner_the_node_restarted_with_its_destinations_is_only_reported() {
        let harness = harness(true);
        let server = live_show(&harness).await;
        server.send(json!({ "t": "state", "state": {
            "phase": "live", "liveSeconds": 4, "feeds": [], "legs": live_legs(),
            "destinationsSet": true, "restarts": 0
        }}));
        wait_until(|| {
            lock(&harness.context.slot)
                .runner
                .as_ref()
                .is_some_and(|runner| runner.restarts == Some(0))
        })
        .await;
        server.drop_socket();
        tokio::time::advance(Duration::from_millis(1_100)).await;
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(json!({ "t": "welcome", "state": {
            "phase": "hold", "liveSeconds": 30, "feeds": [], "legs": live_legs(),
            "destinationsSet": true, "restarts": 1
        }}));
        wait_until(|| lock(&harness.context.slot).status().restart.is_some()).await;
        assert!(
            lock(&harness.context.slot)
                .status()
                .restart
                .unwrap()
                .destinations_resent
        );
        tokio::time::advance(Duration::from_millis(5_100)).await;
        assert_eq!(server.next_frame().await["t"], "ping");
    }

    // The hold image lives in the runner's memory too: a restarted runner
    // draws its default card until the desktop sends the user's again.
    #[tokio::test(start_paused = true)]
    async fn a_restarted_runner_gets_the_hold_image_again_after_the_destinations() {
        let harness = harness(true);
        let server = live_show_with_hold_image(&harness, Some("iVBORw0KGgoHOLD")).await;
        server.drop_socket();
        tokio::time::advance(Duration::from_millis(1_100)).await;
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(json!({ "t": "welcome", "state": {
            "phase": "hold", "liveSeconds": 30, "feeds": [], "legs": [],
            "destinationsSet": false, "restarts": 1
        }}));
        let set = server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        let image = server.next_frame().await;
        assert_eq!(image["kind"], "hold.image.set");
        assert_eq!(image["pngBase64"], "iVBORw0KGgoHOLD");
        server.send(ack(&set["id"]));
        server.send(ack(&image["id"]));
        // A runner the node already gave its destinations back still gets the
        // image: the node never had it.
        server.drop_socket();
        tokio::time::advance(Duration::from_millis(1_100)).await;
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(json!({ "t": "welcome", "state": {
            "phase": "live", "liveSeconds": 60, "feeds": [], "legs": live_legs(),
            "destinationsSet": true, "restarts": 2
        }}));
        let image = server.next_frame().await;
        assert_eq!(image["kind"], "hold.image.set");
        assert_eq!(image["pngBase64"], "iVBORw0KGgoHOLD");
        // The runner says it holds no image (the agent could not hand it
        // back): this computer sends its own, once on this socket.
        server.drop_socket();
        tokio::time::advance(Duration::from_millis(1_100)).await;
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(json!({ "t": "welcome", "state": {
            "phase": "live", "liveSeconds": 61, "feeds": [], "legs": live_legs(),
            "destinationsSet": true, "restarts": 2, "holdImageSet": false
        }}));
        let image = server.next_frame().await;
        assert_eq!(image["kind"], "hold.image.set");
        server.send(json!({ "t": "state", "state": {
            "phase": "live", "liveSeconds": 62, "feeds": [], "legs": live_legs(),
            "destinationsSet": true, "restarts": 2, "holdImageSet": false
        }}));
        tokio::time::advance(Duration::from_millis(5_100)).await;
        assert_eq!(server.next_frame().await["t"], "ping");
        // A plain reconnect to the same runner, image held, sends nothing.
        server.drop_socket();
        tokio::time::advance(Duration::from_millis(1_100)).await;
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(json!({ "t": "welcome", "state": {
            "phase": "live", "liveSeconds": 63, "feeds": [], "legs": live_legs(),
            "destinationsSet": true, "restarts": 2, "holdImageSet": true
        }}));
        tokio::time::advance(Duration::from_millis(5_100)).await;
        assert_eq!(server.next_frame().await["t"], "ping");
    }

    #[tokio::test(start_paused = true)]
    async fn a_restarted_runner_that_refuses_the_destinations_is_reported_unrecovered() {
        let harness = harness(true);
        let server = live_show(&harness).await;
        server.drop_socket();
        tokio::time::advance(Duration::from_millis(1_100)).await;
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(welcome("hold"));
        let set = server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        let first_at = lock(&harness.context.slot).status().restart.unwrap().at;
        // The socket drops before the ack: the next socket sends them again,
        // under the same restart.
        server.drop_socket();
        tokio::time::advance(Duration::from_millis(1_100)).await;
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(welcome("hold"));
        let set = server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        let restart = lock(&harness.context.slot).status().restart.unwrap();
        assert_eq!(restart.at, first_at);
        assert!(restart.destinations_resent);
        server.send(json!({ "t": "ack", "id": set["id"], "ok": false, "error": "bad url" }));
        wait_until(|| {
            lock(&harness.context.slot)
                .status()
                .restart
                .is_some_and(|restart| !restart.destinations_resent)
        })
        .await;
        // Still the show, still not a fallback: only the web may say it's gone.
        assert_ne!(lock(&harness.context.slot).phase(), CloudPhase::Failed);
    }

    /// Plan 223 C3: a resumed show never re-sends its destinations, so the
    /// runner's legs are what says it carries the session; the watchdog
    /// signal follows.
    #[test]
    fn a_resumed_show_with_runner_legs_carries_the_session_for_the_watchdog() {
        let mut runtime = CloudShowRuntime {
            show: Some(ActiveShow {
                record: created().show,
                control: created().control,
                ingest: None,
                session_id: Some("session-1".to_string()),
                destinations: Vec::new(),
                handed_over: false,
                hold_image_png_base64: None,
                resuming: false,
            }),
            ..Default::default()
        };
        assert!(
            !runtime.carries_session("session-1"),
            "no runner legs and no hand-over: nothing carries it"
        );
        runtime.runner = Some(
            serde_json::from_value(json!({
                "phase": "live",
                "legs": live_legs(),
                "program": { "audioSilentSeconds": 25, "avSkewMs": 21.5 }
            }))
            .unwrap(),
        );
        assert!(runtime.carries_session("session-1"));
        assert!(!runtime.carries_session("session-2"));
        let signal = runtime.watchdog_signal("session-1").unwrap();
        assert_eq!(signal.audio_silent_seconds, Some(25));
        assert_eq!(signal.av_skew_ms, Some(21.5));
        assert!(!signal.hold_active);
        assert_eq!(
            runtime.status().program.unwrap().audio_silent_seconds,
            Some(25)
        );
    }

    fn cloud_hours(per_month: u64, used: u64) -> AiCapabilitiesCloud {
        AiCapabilitiesCloud {
            enabled: true,
            seconds_per_month: per_month,
            seconds_used: used,
            ..AiCapabilitiesCloud::default()
        }
    }

    fn runner_at(live_seconds: u64) -> RunnerState {
        serde_json::from_value(json!({ "phase": "live", "liveSeconds": live_seconds })).unwrap()
    }

    /// Plan 222 U5 (plan 184 D18): the time past the month's hours is the
    /// web's meter plus the runner's clock since the meter arrived.
    #[test]
    fn allowance_past_counts_the_runner_clock_since_the_allowance_arrived() {
        let hours = cloud_hours(3600, 3000);
        assert_eq!(allowance_past_seconds(Some(&hours), 500, 0), None);
        assert_eq!(allowance_past_seconds(Some(&hours), 600, 0), None);
        assert_eq!(allowance_past_seconds(Some(&hours), 1320, 0), Some(720));
        // The meter already counted the first 1000 s of this show.
        assert_eq!(allowance_past_seconds(Some(&hours), 1320, 1000), None);
        // A clock behind its mark (a restarted runner) adds nothing.
        assert_eq!(allowance_past_seconds(Some(&hours), 10, 1000), None);
        // Over already: the web's secondsUsed includes the overage.
        assert_eq!(
            allowance_past_seconds(Some(&cloud_hours(3600, 4000)), 0, 0),
            Some(400)
        );
        assert_eq!(
            allowance_past_seconds(Some(&cloud_hours(0, 10)), 50, 0),
            None
        );
        assert_eq!(allowance_past_seconds(None, 50, 0), None);
    }

    #[test]
    fn a_show_past_its_hours_reports_how_far_and_a_new_allowance_moves_the_mark() {
        let mut runtime = CloudShowRuntime {
            show: Some(ActiveShow {
                record: created().show,
                control: created().control,
                ingest: None,
                session_id: Some("session-1".to_string()),
                destinations: Vec::new(),
                handed_over: true,
                hold_image_png_base64: None,
                resuming: false,
            }),
            ..Default::default()
        };
        runtime.replace_allowance(Some(cloud_hours(3600, 3000)));
        runtime.set_runner(runner_at(0));
        assert_eq!(runtime.status().allowance_past, None);
        runtime.set_runner(runner_at(1320));
        assert_eq!(
            runtime.status().allowance_past,
            Some(CloudAllowancePast { seconds: 720 })
        );
        // The web metered the same minutes: the new allowance replaces the
        // runner's share, never doubles it.
        runtime.replace_allowance(Some(cloud_hours(3600, 4320)));
        assert_eq!(
            runtime.status().allowance_past,
            Some(CloudAllowancePast { seconds: 720 })
        );
        runtime.set_runner(runner_at(1380));
        assert_eq!(
            runtime.status().allowance_past,
            Some(CloudAllowancePast { seconds: 780 })
        );
        // No show, nothing past; the next show starts a fresh mark.
        runtime.clear_show(None);
        assert_eq!(runtime.status().allowance_past, None);
        assert_eq!(runtime.allowance_live_mark, None);
    }

    /// Plan 222 U1: "Videorc Cloud is on" once per account on this computer.
    #[test]
    fn the_cloud_notice_is_due_once_per_entitled_account() {
        let key = announce_account_key(Some("Streamer"), None).unwrap();
        assert_eq!(key.len(), 24);
        assert!(!key.contains("streamer"));
        assert_eq!(
            announce_account_key(Some(" streamer "), None).as_deref(),
            Some(key.as_str())
        );
        assert_eq!(
            announce_account_key(None, Some("a@b.test")),
            announce_account_key(Some(""), Some("a@b.test"))
        );
        assert_eq!(announce_account_key(None, None), None);

        let mut seen = announced_with(Vec::new(), &key);
        seen = announced_with(seen, &key);
        assert_eq!(seen, vec![key.clone()]);
        for index in 0..40 {
            seen = announced_with(seen, &format!("k{index}"));
        }
        assert_eq!(seen.len(), CLOUD_ANNOUNCED_MAX);
        assert!(!seen.contains(&key), "the oldest drops first");

        let mut runtime = CloudShowRuntime::default();
        assert!(
            !runtime.set_announce_due(true),
            "not entitled: nothing to say"
        );
        assert_eq!(runtime.status().announce, None);
        runtime.entitlement.cloud = Some(cloud_hours(3600, 0));
        assert_eq!(runtime.status().announce, Some(true));
        assert!(runtime.set_announce_due(false));
        assert_eq!(runtime.status().announce, None);
        // Absent on the wire, never `false` (the serde-null trap).
        assert!(
            serde_json::to_value(runtime.status())
                .unwrap()
                .get("announce")
                .is_none()
        );
    }

    #[test]
    fn a_restart_is_a_runner_that_lost_its_destinations_or_says_it_restarted() {
        let show = |handed_over: bool, destinations: Vec<HandoverDestination>| ActiveShow {
            record: created().show,
            control: created().control,
            ingest: None,
            session_id: Some("session-1".to_string()),
            destinations,
            handed_over,
            hold_image_png_base64: None,
            resuming: false,
        };
        let state = |value: Value| -> RunnerState { serde_json::from_value(value).unwrap() };
        let had = state(json!({ "phase": "live", "legs": live_legs() }));
        let handed = show(true, destinations());
        // Before the hand-over's ack the runner has no legs yet: not a restart.
        assert_eq!(
            detect_runner_restart(
                &show(false, destinations()),
                None,
                &state(json!({ "phase": "hold", "legs": [] }))
            ),
            None
        );
        // Legs listed, or the show ended: nothing to do.
        assert_eq!(detect_runner_restart(&handed, Some(&had), &had), None);
        assert_eq!(
            detect_runner_restart(
                &handed,
                Some(&had),
                &state(json!({ "phase": "ended", "legs": [] }))
            ),
            None
        );
        // An older runner: legs gone after the hand-over means send them again.
        assert_eq!(
            detect_runner_restart(
                &handed,
                None,
                &state(json!({ "phase": "hold", "legs": [] }))
            ),
            Some(RunnerRestart::Resend(destinations()))
        );
        // The runner says it has none (C-C3), whatever its legs list.
        assert_eq!(
            detect_runner_restart(
                &handed,
                Some(&had),
                &state(
                    json!({ "phase": "hold", "legs": [], "destinationsSet": false, "restarts": 1 })
                )
            ),
            Some(RunnerRestart::Resend(destinations()))
        );
        // The node gave them back itself: say it restarted, send nothing.
        let before = state(
            json!({ "phase": "live", "legs": live_legs(), "destinationsSet": true, "restarts": 0 }),
        );
        let after = state(
            json!({ "phase": "hold", "legs": live_legs(), "destinationsSet": true, "restarts": 1 }),
        );
        assert_eq!(
            detect_runner_restart(&handed, Some(&before), &after),
            Some(RunnerRestart::Recovered)
        );
        assert_eq!(detect_runner_restart(&handed, Some(&after), &after), None);
        // A first welcome that already counts a restart (it happened while
        // this computer was away) is not news.
        assert_eq!(detect_runner_restart(&handed, None, &after), None);
        // A show resumed after a relaunch holds no keys (C5b): it can only
        // say so, on the rows the runner had.
        let resumed = show(false, Vec::new());
        assert_eq!(
            detect_runner_restart(
                &resumed,
                Some(&had),
                &state(json!({ "phase": "hold", "legs": [] }))
            ),
            Some(RunnerRestart::CannotResend)
        );
        assert_eq!(
            detect_runner_restart(
                &resumed,
                Some(&before),
                &state(
                    json!({ "phase": "hold", "legs": [], "destinationsSet": false, "restarts": 1 })
                )
            ),
            Some(RunnerRestart::CannotResend)
        );
        assert_eq!(
            detect_runner_restart(
                &resumed,
                None,
                &state(json!({ "phase": "hold", "legs": [] }))
            ),
            None
        );
        let rows = restart_leg_rows(&RunnerRestart::CannotResend, &had.legs).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row.state == StreamTargetState::Failed)
        );
        assert!(
            rows[0]
                .message
                .as_deref()
                .unwrap()
                .contains("go live again")
        );
        assert_eq!(restart_leg_rows(&RunnerRestart::Recovered, &had.legs), None);
    }

    #[tokio::test(start_paused = true)]
    async fn direct_legs_may_reopen_only_after_the_web_confirms_the_show_gone() {
        let harness = harness(true);
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        let context = harness.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-2",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome("live"));
        let set = server.next_frame().await;
        server.send(ack(&set["id"]));
        assert!(matches!(
            prepare.await.unwrap().unwrap(),
            PrepareOutcome::Cloud(_)
        ));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;

        // The node is gone: every reconnect is refused. The first failure
        // asks nobody; from the second on the web is asked, and while the
        // web is unreachable the show stays (Connecting), never Failed.
        server.drop_socket();
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .extend([None, None, None]);
        wait_for_phase(&harness.context.slot, CloudPhase::Connecting).await;
        // Attempt 0 (after 1 s) asks nobody; attempt 1 (2 s later) asks the
        // web. Waiting on the call itself keeps this free of timer races.
        wait_until(|| harness.context.web.current_calls.load(Ordering::SeqCst) >= 1).await;
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Connecting);
        assert!(
            !lock(&harness.context.slot)
                .status()
                .direct_fallback_available
        );

        // The web answers: no current show. Now, and only now, Failed with
        // the direct fallback offered.
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse::default()));
        wait_for_phase(&harness.context.slot, CloudPhase::Failed).await;
        let status = lock(&harness.context.slot).status();
        assert!(status.direct_fallback_available);
        assert_eq!(status.end_reason.as_deref(), Some("show-gone"));
        assert_eq!(status.show, None);
        assert!(status.message.is_some());

        // The stop settles the failure: Off, nothing to end on the web.
        harness
            .context
            .on_session_stopped("session-2", Some("bearer".to_string()))
            .await;
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Off);
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn an_unreachable_node_ends_the_show_and_streams_directly_with_one_reason() {
        let harness = harness(true);
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .push_back(None);
        let outcome = harness
            .context
            .prepare_session(
                "session-3",
                Some("bearer".to_string()),
                Vec::new(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Direct));
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Off);
        let fallback = status.fallback.expect("one reason");
        assert_eq!(fallback.reason, CloudFallbackReason::CloudNodeUnreachable);
        assert_eq!(fallback.session_id, "session-3");
        // The created show is ended on the web so no runner waits for a feed.
        assert_eq!(
            *harness.context.web.end_calls.lock().unwrap(),
            vec!["sh_abc".to_string()]
        );

        // The web's own refusals: cloud-full is direct with its reason; a
        // sign-in problem is an error, never a silent direct.
        *harness.context.web.create.lock().unwrap() = Some(Err(CloudApiError::Full));
        let outcome = harness
            .context
            .prepare_session(
                "session-4",
                Some("bearer".to_string()),
                Vec::new(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Direct));
        assert_eq!(
            lock(&harness.context.slot)
                .status()
                .fallback
                .unwrap()
                .reason,
            CloudFallbackReason::CloudFull
        );
        *harness.context.web.create.lock().unwrap() = Some(Err(CloudApiError::Unauthorized));
        assert!(
            harness
                .context
                .prepare_session(
                    "session-5",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None
                )
                .await
                .is_err()
        );
        // The user's switch off: direct, and no reason to toast.
        lock(&harness.context.slot).settings.enabled = Some(false);
        let outcome = harness
            .context
            .prepare_session(
                "session-6",
                Some("bearer".to_string()),
                Vec::new(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Direct));
        assert_eq!(lock(&harness.context.slot).status().fallback, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_live_show_found_at_launch_is_resumable_and_resume_feeds_it_again() {
        let harness = harness(true);
        let created = created();
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse {
                on_air: None,
                show: Some(ShowRecord {
                    output_profile: None,
                    status: "live".to_string(),
                    ..created.show.clone()
                }),
                control: Some(created.control.clone()),
                ingest: Some(created.ingest.clone()),
            }));
        let context = harness.context.clone();
        let detect = tokio::spawn(async move { context.detect_current_show("bearer").await });
        let mut server = harness.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(json!({ "t": "welcome", "state": {
            "phase": "hold", "hold": { "active": true, "reason": "feed-lost", "remainingSeconds": 1500 }
        }}));
        let status = detect.await.unwrap().unwrap();
        assert_eq!(status.phase, CloudPhase::Hold);
        assert_eq!(status.session_id, None);
        assert!(
            status.show.as_ref().unwrap().resumable,
            "the banner's Resume"
        );
        assert_eq!(status.hold.as_ref().unwrap().remaining_seconds, Some(1500));

        // Resume: Go Live creates nothing; it reconnects to the same show,
        // hands the destinations over again, and is Resuming until live.
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse {
                on_air: None,
                show: Some(ShowRecord {
                    output_profile: None,
                    status: "live".to_string(),
                    ..created.show.clone()
                }),
                control: Some(created.control.clone()),
                ingest: None,
            }));
        let context = harness.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-7",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let hello = server.next_frame().await;
        assert_eq!(hello["t"], "hello");
        server.send(welcome("hold"));
        let set = server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        server.send(ack(&set["id"]));
        let PrepareOutcome::Cloud(handover) = prepare.await.unwrap().unwrap() else {
            panic!("resume is a cloud hand-over");
        };
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(
            handover.ingest[0].stream_key, INGEST_KEY,
            "the ingest kept from launch"
        );
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 0);
        wait_for_phase(&harness.context.slot, CloudPhase::Resuming).await;
        assert!(!lock(&harness.context.slot).status().show.unwrap().resumable);
        // The runner lists the legs it was just handed.
        server.send(json!({ "t": "state", "state": { "phase": "live", "liveSeconds": 900, "legs": live_legs() } }));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;

        // End from the banner's End stream (no session): Off.
        let context = harness.context.clone();
        let end =
            tokio::spawn(async move { context.end_current_show(Some("bearer".to_string())).await });
        let frame = server.next_frame().await;
        assert_eq!(frame["kind"], "show.end");
        server.send(ack(&frame["id"]));
        assert_eq!(end.await.unwrap().unwrap().phase, CloudPhase::Off);
    }

    #[tokio::test(start_paused = true)]
    async fn a_go_live_that_meets_a_show_its_node_already_ended_closes_it_and_starts_anew() {
        let harness = harness(true);
        let created = created();
        let stale = ShowRecord {
            output_profile: None,
            id: "sh_old".to_string(),
            status: "live".to_string(),
            ..created.show.clone()
        };
        let stale_control = ShowControl {
            url: "wss://eu-hel-1.live.videorc.com:9443/v1/shows/sh_old/control".to_string(),
            token: TOKEN.to_string(),
            kind: None,
        };
        let web = &harness.context.web;
        web.create_queue
            .lock()
            .unwrap()
            .push_back(Err(CloudApiError::ShowLive(Some(Box::new(stale.clone())))));
        *web.create.lock().unwrap() = Some(Ok(created.clone()));
        for _ in 0..2 {
            web.current
                .lock()
                .unwrap()
                .push_back(Ok(CurrentShowResponse {
                    on_air: None,
                    show: Some(stale.clone()),
                    control: Some(stale_control.clone()),
                    ingest: None,
                }));
        }
        // The web still lists the show; its node already ended it.
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .push_back(Some(CLOSE_CODE_NO_SUCH_SHOW));
        let context = harness.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-9",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let _refused = harness.context.connector.accept().await;
        let mut server = harness.context.connector.accept().await;
        let hello = server.next_frame().await;
        assert_eq!(hello["t"], "hello");
        server.send(welcome("starting"));
        let set = server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        server.send(ack(&set["id"]));
        let PrepareOutcome::Cloud(handover) = prepare.await.unwrap().unwrap() else {
            panic!("Go Live goes through a new show");
        };
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(*web.end_calls.lock().unwrap(), vec!["sh_old".to_string()]);
        assert_eq!(
            web.create_calls.load(Ordering::SeqCst),
            2,
            "one retry, no more"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_resumable_show_that_ended_while_away_makes_go_live_start_a_new_one() {
        let harness = harness(true);
        relaunched_with_a_resumable_show(&harness).await;
        // By the click, the web no longer lists the show.
        harness.context.web.current.lock().unwrap().clear();
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse {
                on_air: None,
                show: None,
                control: None,
                ingest: None,
            }));
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        let context = harness.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-10",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome("starting"));
        let set = server.next_frame().await;
        server.send(ack(&set["id"]));
        let PrepareOutcome::Cloud(handover) = prepare.await.unwrap().unwrap() else {
            panic!("Go Live goes through a new show");
        };
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 1);
    }

    /// A relaunched desktop whose web hands back no ingest (the web never
    /// stores ingest keys) and whose launch check could not connect.
    async fn relaunched_with_a_resumable_show(harness: &Harness) {
        let created = created();
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse {
                on_air: None,
                show: Some(created.show.clone()),
                control: Some(created.control.clone()),
                ingest: None,
            }));
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .push_back(None);
        let status = harness.context.detect_current_show("bearer").await.unwrap();
        assert!(status.show.unwrap().resumable);
        assert!(!status.connected);
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse {
                on_air: None,
                show: Some(created.show.clone()),
                control: Some(created.control.clone()),
                ingest: None,
            }));
    }

    #[tokio::test(start_paused = true)]
    async fn a_relaunched_desktop_resumes_with_the_ingest_the_node_hands_back() {
        let harness = harness(true);
        relaunched_with_a_resumable_show(&harness).await;
        let context = harness.context.clone();
        let resume = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-8",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let hello = server.next_frame().await;
        assert_eq!(hello["t"], "hello");
        server.send(welcome("hold"));
        let ask = server.next_frame().await;
        assert_eq!(ask["kind"], "ingest.get");
        server.send(json!({
            "t": "ack",
            "id": ask["id"],
            "ok": true,
            "result": { "ingest": [{
                "orientation": "horizontal",
                "serverUrl": "rtmps://eu-hel-1.live.videorc.com:1936/live",
                "streamKey": INGEST_KEY,
            }] },
        }));
        let set = server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        server.send(ack(&set["id"]));
        let PrepareOutcome::Cloud(handover) = resume.await.unwrap().unwrap() else {
            panic!("the resume streams through the cloud");
        };
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(handover.ingest.len(), 1);
        assert_eq!(handover.ingest[0].stream_key, INGEST_KEY);
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Resuming);
    }

    #[tokio::test(start_paused = true)]
    async fn a_node_that_cannot_hand_back_the_ingest_fails_the_resume() {
        let harness = harness(true);
        relaunched_with_a_resumable_show(&harness).await;
        let context = harness.context.clone();
        let resume = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-9",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome("hold"));
        let ask = server.next_frame().await;
        assert_eq!(ask["kind"], "ingest.get");
        server.send(
            json!({ "t": "ack", "id": ask["id"], "ok": false, "error": "no ingest for you" }),
        );
        let error = resume.await.unwrap().unwrap_err();
        assert!(error.to_string().contains("ingest"), "{error}");
        // Nothing was handed over: the destinations never left this computer.
        assert!(
            harness
                .context
                .connector
                .sent
                .lock()
                .unwrap()
                .iter()
                .all(|frame| frame["kind"] != "destinations.set")
        );
    }

    // C5b: the Resume notice feeds the show again with the legs the runner
    // holds. No destinations.set (a YouTube broadcast keeps its key), the
    // ingest comes back from the node, and the hold image goes only when the
    // user picked one.
    #[tokio::test(start_paused = true)]
    async fn the_resume_notice_keeps_the_runners_legs_and_sends_no_destinations() {
        let harness = harness(true);
        relaunched_with_a_resumable_show(&harness).await;
        let context = harness.context.clone();
        let resume = tokio::spawn(async move {
            context
                .resume_session(
                    "session-12",
                    Some("bearer".to_string()),
                    Some("cG5n".to_string()),
                )
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let hello = server.next_frame().await;
        assert_eq!(hello["t"], "hello");
        server.send(welcome("hold"));
        let ask = server.next_frame().await;
        assert_eq!(ask["kind"], "ingest.get");
        server.send(json!({
            "t": "ack",
            "id": ask["id"],
            "ok": true,
            // As the C1b node answers: an `srt` block per pair, which this
            // desktop (RTMPS only) reads past.
            "result": { "ingest": [
                { "orientation": "horizontal", "serverUrl": "rtmps://eu-hel-1.live.videorc.com:1936/live", "streamKey": INGEST_KEY,
                  "srt": { "url": "srt://eu-hel-1.live.videorc.com:8890", "streamId": "publish:live/sh_abc-h", "passphrase": SRT_PASSPHRASE, "latencyMs": 1000 } },
                { "orientation": "vertical", "serverUrl": "rtmps://eu-hel-1.live.videorc.com:1936/live", "streamKey": "sh_abc-v?key=ingestSECRET",
                  "srt": { "url": "srt://eu-hel-1.live.videorc.com:8890", "streamId": "publish:live/sh_abc-v", "passphrase": SRT_PASSPHRASE, "latencyMs": 1000 } },
            ] },
        }));
        // The picked hold image, and nothing about destinations.
        let hold = server.next_frame().await;
        assert_eq!(hold["kind"], "hold.image.set");
        assert_eq!(hold["pngBase64"], "cG5n");
        server.send(ack(&hold["id"]));
        let handover = resume.await.unwrap().unwrap();
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(
            handover
                .ingest
                .iter()
                .map(|entry| entry.orientation)
                .collect::<Vec<_>>(),
            vec![
                StreamOutputOrientation::Horizontal,
                StreamOutputOrientation::Vertical
            ],
            "every orientation the show has"
        );
        // The RTMPS pairs, whole: the ingest key stays in the stream key's query.
        assert_eq!(handover.ingest[0].stream_key, INGEST_KEY);
        assert_eq!(handover.ingest[1].stream_key, "sh_abc-v?key=ingestSECRET");
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 0);
        assert!(
            harness
                .context
                .connector
                .sent
                .lock()
                .unwrap()
                .iter()
                .all(|frame| frame["kind"] != "destinations.set"),
            "a resume never hands destinations over"
        );
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Resuming);
        assert_eq!(status.session_id.as_deref(), Some("session-12"));
        assert!(!status.show.unwrap().resumable);
        server.send(json!({ "t": "state", "state": { "phase": "live", "liveSeconds": 900 } }));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_resume_without_a_hold_image_asks_only_for_the_ingest() {
        let harness = harness(true);
        relaunched_with_a_resumable_show(&harness).await;
        let context = harness.context.clone();
        let resume = tokio::spawn(async move {
            context
                .resume_session("session-13", Some("bearer".to_string()), None)
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome("hold"));
        let ask = server.next_frame().await;
        assert_eq!(ask["kind"], "ingest.get");
        server.send(json!({
            "t": "ack",
            "id": ask["id"],
            "ok": true,
            "result": { "ingest": [{
                "orientation": "horizontal",
                "serverUrl": "rtmps://eu-hel-1.live.videorc.com:1936/live",
                "streamKey": INGEST_KEY,
            }] },
        }));
        let handover = resume.await.unwrap().unwrap();
        assert_eq!(handover.ingest[0].stream_key, INGEST_KEY);
        let kinds: Vec<String> = harness
            .context
            .connector
            .sent
            .lock()
            .unwrap()
            .iter()
            .filter(|frame| frame["t"] == "intent")
            .map(|frame| frame["kind"].as_str().unwrap_or("").to_string())
            .collect();
        assert_eq!(kinds, vec!["ingest.get".to_string()]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_resume_of_a_show_that_ended_says_so_and_starts_nothing() {
        let harness = harness(true);
        relaunched_with_a_resumable_show(&harness).await;
        // By the click, the web no longer lists the show.
        harness.context.web.current.lock().unwrap().clear();
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse::default()));
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        let error = harness
            .context
            .resume_session("session-14", Some("bearer".to_string()), None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("already ended"), "{error}");
        assert_eq!(
            harness.context.web.create_calls.load(Ordering::SeqCst),
            0,
            "Resume never creates a show"
        );
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Off);
    }

    #[tokio::test(start_paused = true)]
    async fn a_resume_needs_a_signed_in_account_and_a_show_to_resume() {
        let harness = harness(true);
        let signed_out = harness
            .context
            .resume_session("session-15", None, None)
            .await
            .unwrap_err();
        assert!(signed_out.to_string().contains("Sign in"), "{signed_out}");
        let nothing = harness
            .context
            .resume_session("session-15", Some("bearer".to_string()), None)
            .await
            .unwrap_err();
        assert!(
            nothing.to_string().contains("no Videorc Cloud show"),
            "{nothing}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_that_fails_after_binding_the_show_makes_it_resumable_again() {
        let harness = harness(true);
        relaunched_with_a_resumable_show(&harness).await;
        let context = harness.context.clone();
        let resume = tokio::spawn(async move {
            context
                .resume_session("session-16", Some("bearer".to_string()), None)
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome("hold"));
        let ask = server.next_frame().await;
        server.send(json!({
            "t": "ack",
            "id": ask["id"],
            "ok": true,
            "result": { "ingest": [{
                "orientation": "horizontal",
                "serverUrl": "rtmps://eu-hel-1.live.videorc.com:1936/live",
                "streamKey": INGEST_KEY,
            }] },
        }));
        resume.await.unwrap().unwrap();
        assert!(lock(&harness.context.slot).resumable_show_id().is_none());
        // The session feeding it is still the bound one: nothing changes.
        assert!(!lock(&harness.context.slot).release_unfed_session(Some("session-16")));
        // The start died before FFmpeg ran: the show is live on the runner
        // with no feed, so the Resume notice must come back.
        assert!(lock(&harness.context.slot).release_unfed_session(None));
        let status = lock(&harness.context.slot).status();
        assert!(status.show.unwrap().resumable);
        assert_eq!(status.session_id, None);
        assert_eq!(status.phase, CloudPhase::Hold);
    }

    // --- Lane 3 F2: a show stays visible after a rollback --------------------

    /// What the web's `cloud` block says during a rollback
    /// (`VIDEORC_CLOUD_DISABLED`) or outside the cohort: the plan still has
    /// cloud hours, but the cloud is not on for the account.
    fn rolled_back_entitlement() -> CloudEntitlement {
        CloudEntitlement {
            plan: Some(EntitlementPlan::Max),
            cloud: Some(AiCapabilitiesCloud {
                enabled: false,
                seconds_per_month: 360_000,
                seconds_used: 1000,
                ..AiCapabilitiesCloud::default()
            }),
        }
    }

    /// `GET current` for the held show: no ingest (the web never stores it).
    fn held_current(created: &CreateShowResponse) -> CurrentShowResponse {
        CurrentShowResponse {
            on_air: None,
            show: Some(ShowRecord {
                output_profile: None,
                status: "hold".to_string(),
                ..created.show.clone()
            }),
            control: Some(created.control.clone()),
            ingest: None,
        }
    }

    /// The node's side of a Go Live that feeds the held show again: welcome,
    /// the ingest handed back, then the fresh destinations acked.
    async fn node_feeds_the_held_show(server: &mut FakeServer) {
        let hello = server.next_frame().await;
        assert_eq!(hello["t"], "hello");
        server.send(welcome("hold"));
        let ask = server.next_frame().await;
        assert_eq!(ask["kind"], "ingest.get");
        server.send(json!({
            "t": "ack",
            "id": ask["id"],
            "ok": true,
            "result": { "ingest": [{
                "orientation": "horizontal",
                "serverUrl": "rtmps://eu-hel-1.live.videorc.com:1936/live",
                "streamKey": INGEST_KEY,
            }] },
        }));
        let set = server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        // M3: a platform the host switched off since the show started ends.
        assert_eq!(set["replace"], true);
        server.send(ack(&set["id"]));
    }

    #[test]
    fn the_launch_check_runs_for_cloud_hours_or_a_remembered_show_whatever_the_switches_say() {
        let mut runtime = CloudShowRuntime::default();
        assert!(
            !launch_check_due(&runtime, true),
            "a Basic account that never held a show is never asked"
        );
        runtime.remembered_show = Some("sh_abc".to_string());
        assert!(
            launch_check_due(&runtime, true),
            "a plan that ended mid-show"
        );
        assert!(!launch_check_due(&runtime, false), "signed out");
        runtime.remembered_show = None;
        runtime.entitlement = rolled_back_entitlement();
        assert!(!runtime.entitlement.entitled());
        assert!(
            launch_check_due(&runtime, true),
            "a rollback, or outside the cohort"
        );
        runtime.settings.enabled = Some(false);
        assert!(
            launch_check_due(&runtime, true),
            "the Destinations page's switch off"
        );
        runtime
            .entitlement
            .cloud
            .as_mut()
            .unwrap()
            .seconds_per_month = 0;
        // A paid plan is asked even without cloud hours (`may_own_a_show`,
        // `5bd26a89a`): the plan may have changed under a show that is still
        // live on its node. Only a Basic account with no plan is never asked.
        assert!(
            launch_check_due(&runtime, true),
            "a paid plan without cloud hours could still own a show"
        );
        runtime.entitlement.plan = None;
        assert!(
            !launch_check_due(&runtime, true),
            "no plan and no cloud hours: nothing to ask about"
        );
        runtime.entitlement.cloud.as_mut().unwrap().enabled = true;
        assert!(launch_check_due(&runtime, true));
    }

    /// Lane 3 F2: the computer died mid-show, then the cloud was switched
    /// off. The relaunched desktop finds the show and offers Resume and End;
    /// Go Live feeds that show rather than opening direct legs into the
    /// platforms the runner still holds (C2: two publishers on one key).
    #[tokio::test(start_paused = true)]
    async fn a_show_held_while_the_cloud_is_off_is_found_at_launch_and_fed_by_go_live() {
        let harness = harness(false);
        lock(&harness.context.slot).entitlement = rolled_back_entitlement();
        let created = created();
        assert!(launch_check_due(&lock(&harness.context.slot), true));
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(held_current(&created)));
        let context = harness.context.clone();
        let detect = tokio::spawn(async move { context.detect_current_show("bearer").await });
        let mut banner = harness.context.connector.accept().await;
        let _hello = banner.next_frame().await;
        banner.send(json!({ "t": "welcome", "state": {
            "phase": "hold", "hold": { "active": true, "reason": "feed-lost", "remainingSeconds": 1500 }
        }}));
        let status = detect.await.unwrap().unwrap();
        assert!(!status.entitled);
        assert_eq!(status.phase, CloudPhase::Hold);
        assert!(
            status.show.as_ref().unwrap().resumable,
            "the Resume and End banner"
        );
        assert_eq!(
            *harness.remembered.lock().unwrap(),
            vec![Some("sh_abc".to_string())]
        );

        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(held_current(&created)));
        let context = harness.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-f2",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let mut server = harness.context.connector.accept().await;
        node_feeds_the_held_show(&mut server).await;
        let PrepareOutcome::Cloud(handover) = prepare.await.unwrap().unwrap() else {
            panic!("Go Live feeds the show the runner holds, never direct legs");
        };
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(handover.ingest[0].stream_key, INGEST_KEY);
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 0);
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.fallback, None, "no streaming-directly toast");
        assert_eq!(status.session_id.as_deref(), Some("session-f2"));
    }

    /// D18 with C2: a month whose hours ran out never ends a live show, and
    /// never sends Go Live beside the show the runner holds either.
    #[tokio::test(start_paused = true)]
    async fn a_held_show_is_fed_by_go_live_even_with_the_hours_used_up() {
        let harness = harness(true);
        relaunched_with_a_resumable_show(&harness).await;
        {
            let mut runtime = lock(&harness.context.slot);
            let cloud = runtime.entitlement.cloud.as_mut().unwrap();
            cloud.seconds_used = cloud.seconds_per_month;
            assert_eq!(
                decide_go_live(&runtime, true),
                GoLiveDecision::DirectWithReason(CloudFallbackReason::CloudHoursUsedUp)
            );
        }
        let context = harness.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-h",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let mut server = harness.context.connector.accept().await;
        node_feeds_the_held_show(&mut server).await;
        let PrepareOutcome::Cloud(handover) = prepare.await.unwrap().unwrap() else {
            panic!("the held show, not direct legs");
        };
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(lock(&harness.context.slot).status().fallback, None);
    }

    /// Signed out with a show held: nothing can feed it and direct legs would
    /// double it, so Go Live fails and the show stays offered for Resume.
    #[tokio::test(start_paused = true)]
    async fn a_held_show_while_signed_out_fails_go_live_instead_of_streaming_directly() {
        let harness = harness(true);
        relaunched_with_a_resumable_show(&harness).await;
        lock(&harness.context.slot).entitlement = CloudEntitlement::default();
        let error = harness
            .context
            .prepare_session("session-x", None, Vec::new(), destinations(), None)
            .await
            .expect_err("never direct beside a held show");
        assert_eq!(
            error.to_string(),
            "Sign in to Videorc to resume the stream."
        );
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            lock(&harness.context.slot).resumable_show_id().as_deref(),
            Some("sh_abc")
        );
    }

    /// A show remembered from the last run that the launch check could not
    /// confirm (the web was unreachable, or the plan ended mid-show): Go Live
    /// asks the web before any direct leg. Still open: fed. Gone: direct, and
    /// nothing is left to remember. A launch keeps the remembered show until
    /// the web has answered.
    #[tokio::test(start_paused = true)]
    async fn go_live_asks_the_web_about_a_remembered_show_before_streaming_directly() {
        let harness = harness_remembering(false, Some("sh_abc"));
        assert!(launch_check_due(&lock(&harness.context.slot), true));
        // The launch's entitlement hydrate emits; the remembered show stays.
        harness.context.hydrate_entitlement(None, None);
        harness.context.hooks.emit_from(&harness.context.slot);
        assert!(harness.remembered.lock().unwrap().is_empty());
        assert_eq!(
            lock(&harness.context.slot).remembered_show(),
            Some("sh_abc")
        );

        // Gone on the web: Go Live streams directly and forgets the show.
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse::default()));
        let outcome = harness
            .context
            .prepare_session(
                "session-a",
                Some("bearer".to_string()),
                Vec::new(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Direct));
        assert_eq!(harness.context.web.current_calls.load(Ordering::SeqCst), 1);
        assert_eq!(*harness.remembered.lock().unwrap(), vec![None]);
        assert_eq!(lock(&harness.context.slot).remembered_show(), None);
        assert!(!launch_check_due(&lock(&harness.context.slot), true));
        // The next Go Live has nothing to ask about.
        let outcome = harness
            .context
            .prepare_session(
                "session-b",
                Some("bearer".to_string()),
                Vec::new(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Direct));
        assert_eq!(harness.context.web.current_calls.load(Ordering::SeqCst), 1);

        // Still open on the web: Go Live holds it and feeds it.
        let harness = harness_remembering(false, Some("sh_abc"));
        let created = created();
        for _ in 0..2 {
            harness
                .context
                .web
                .current
                .lock()
                .unwrap()
                .push_back(Ok(held_current(&created)));
        }
        let context = harness.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-c",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let mut banner = harness.context.connector.accept().await;
        let _hello = banner.next_frame().await;
        banner.send(welcome("hold"));
        let mut server = harness.context.connector.accept().await;
        node_feeds_the_held_show(&mut server).await;
        let PrepareOutcome::Cloud(handover) = prepare.await.unwrap().unwrap() else {
            panic!("the remembered show is fed, never doubled by direct legs");
        };
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 0);
        assert!(
            harness.remembered.lock().unwrap().is_empty(),
            "already remembered"
        );

        // The web unreachable: nothing confirms a show, so Go Live streams
        // directly as before and the show stays remembered.
        let harness = harness_remembering(false, Some("sh_abc"));
        let outcome = harness
            .context
            .prepare_session(
                "session-d",
                Some("bearer".to_string()),
                Vec::new(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Direct));
        assert_eq!(
            lock(&harness.context.slot).remembered_show(),
            Some("sh_abc")
        );
        // Plan 222 D6: it says so once ("Videorc couldn't check your last
        // cloud show"), whatever the cloud switch or the plan say.
        let status = lock(&harness.context.slot).status();
        assert_eq!(
            status.fallback.as_ref().map(|fallback| fallback.reason),
            Some(CloudFallbackReason::CloudUnchecked)
        );
        assert_eq!(status.fallback.unwrap().session_id, "session-d");
    }

    // Plan 222 D6: an entitled account that remembers a show it does not
    // hold, with videorc.com unreachable, streams directly with the
    // `cloud-unchecked` reason and creates nothing: the create would only
    // fail the same way, and the words must name the unchecked show.
    #[tokio::test(start_paused = true)]
    async fn a_remembered_show_the_web_cannot_be_asked_about_streams_directly_unchecked() {
        let harness = harness_remembering(true, Some("sh_abc"));
        let outcome = harness
            .context
            .prepare_session(
                "session-u",
                Some("bearer".to_string()),
                Vec::new(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Direct));
        assert_eq!(harness.context.web.current_calls.load(Ordering::SeqCst), 1);
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 0);
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
        let status = lock(&harness.context.slot).status();
        assert_eq!(
            status.fallback.as_ref().map(|fallback| fallback.reason),
            Some(CloudFallbackReason::CloudUnchecked)
        );
        assert_eq!(status.phase, CloudPhase::Off);
        assert_eq!(
            lock(&harness.context.slot).remembered_show(),
            Some("sh_abc")
        );
    }

    // Plan 222 D5 (L4): a stream quality above 1080p60 streams directly with
    // `cloud-quality`, before any show is created or any node is asked.
    #[tokio::test(start_paused = true)]
    async fn a_4k_stream_quality_streams_directly_with_its_reason_and_creates_no_show() {
        let harness = harness(true);
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        let outcome = harness
            .context
            .prepare_session(
                "session-4k",
                Some("bearer".to_string()),
                vec![ShowOutputSpec {
                    orientation: StreamOutputOrientation::Horizontal,
                    width: 3840,
                    height: 2160,
                    fps: 30,
                    video_kbps: 20_000,
                    audio_kbps: 160,
                }],
                destinations(),
                None,
            )
            .await
            .expect("the quality limit is a fallback, never a failed start");
        assert!(matches!(outcome, PrepareOutcome::Direct));
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 0);
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
        let status = lock(&harness.context.slot).status();
        let fallback = status.fallback.expect("the reason is kept for the toast");
        assert_eq!(fallback.reason, CloudFallbackReason::CloudQuality);
        assert_eq!(fallback.session_id, "session-4k");
        assert!(fallback.message.unwrap().contains("1080p60"));
        assert_eq!(status.phase, CloudPhase::Off);
        assert_eq!(status.show, None);

        let spec = |width, height, fps| ShowOutputSpec {
            orientation: StreamOutputOrientation::Horizontal,
            width,
            height,
            fps,
            video_kbps: 6000,
            audio_kbps: 160,
        };
        assert!(!output_above_cloud_limit(&spec(1920, 1080, 60)));
        assert!(!output_above_cloud_limit(&spec(1080, 1920, 30)));
        assert!(!output_above_cloud_limit(&spec(1280, 720, 30)));
        assert!(output_above_cloud_limit(&spec(3840, 2160, 30)));
        assert!(output_above_cloud_limit(&spec(2560, 1440, 30)));
        assert!(output_above_cloud_limit(&spec(1920, 1080, 120)));
    }

    /// The web as it answers the lost route: the show, ended or kept.
    fn lost_answer(status: &str, end_reason: Option<&str>) -> LostShowResponse {
        LostShowResponse {
            show: ShowRecord {
                output_profile: None,
                status: status.to_string(),
                end_reason: end_reason.map(str::to_string),
                ..created().show
            },
        }
    }

    // Plan 222 D7 (L3): the control socket is gone and this computer's feed
    // leg has been down for 20 s while the web still lists the show live.
    // Then, and not before, the show is reported lost. A kept show (the
    // node answered the web) keeps the desktop reconnecting under the hold,
    // and the report is not repeated for a minute; direct legs open only
    // when the web ends the show, with the web's reason.
    #[tokio::test(start_paused = true)]
    async fn a_lost_show_is_reported_after_twenty_seconds_and_direct_opens_only_when_the_web_ends_it()
     {
        let harness = harness(true);
        let server = live_show(&harness).await;
        // The node fell off the network: every connect is refused, and the
        // web, asked, keeps saying the show is live.
        server.drop_socket();
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .extend(std::iter::repeat_n(None, 40));
        for _ in 0..40 {
            harness
                .context
                .web
                .current
                .lock()
                .unwrap()
                .push_back(Ok(held_current(&created())));
        }
        wait_for_phase(&harness.context.slot, CloudPhase::Connecting).await;
        // The feed leg goes down two seconds later.
        tokio::time::sleep(Duration::from_secs(2)).await;
        note_feed_leg(&harness.context.slot, "session-1", true);
        // The web has been asked (attempts 1 to 3: 3, 7 and 15 s) and said
        // live each time; nothing was reported, the feed is not 20 s down.
        wait_until(|| harness.context.web.current_calls.load(Ordering::SeqCst) >= 3).await;
        assert!(harness.context.web.lost_calls.lock().unwrap().is_empty());
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Connecting);

        // 20 s after the feed went down: the report, from inside the backoff.
        harness
            .context
            .web
            .lost
            .lock()
            .unwrap()
            .push_back(Ok(lost_answer("live", None)));
        wait_until(|| harness.context.web.lost_calls.lock().unwrap().len() == 1).await;
        {
            let calls = harness.context.web.lost_calls.lock().unwrap();
            let (show_id, report) = &calls[0];
            assert_eq!(show_id, "sh_abc");
            assert_eq!(report.control_lost, Some(true));
            assert!(
                report
                    .feed_failed_seconds
                    .is_some_and(|seconds| (20..=22).contains(&seconds))
            );
            assert!(report.at.is_some());
            let printed = serde_json::to_string(report).unwrap();
            assert!(printed.contains("\"controlLost\":true"), "{printed}");
            assert!(printed.contains("\"feedFailedSeconds\":"), "{printed}");
        }
        // Kept: the node answered the web. Still Connecting, never direct.
        tokio::time::sleep(Duration::from_secs(5)).await;
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Connecting);
        assert!(!status.direct_fallback_available);
        assert!(status.show.is_some());
        // Not reported again within the minute.
        tokio::time::sleep(Duration::from_secs(40)).await;
        assert_eq!(harness.context.web.lost_calls.lock().unwrap().len(), 1);

        // The second report, a minute on: the node did not answer, the web
        // ended the show. Now, and only now, Failed with direct offered.
        harness
            .context
            .web
            .lost
            .lock()
            .unwrap()
            .push_back(Ok(lost_answer("ended", Some("node-unreachable"))));
        wait_until_within(40, || {
            harness.context.web.lost_calls.lock().unwrap().len() == 2
        })
        .await;
        wait_for_phase(&harness.context.slot, CloudPhase::Failed).await;
        let status = lock(&harness.context.slot).status();
        assert!(status.direct_fallback_available);
        assert_eq!(status.end_reason.as_deref(), Some("node-unreachable"));
        assert_eq!(status.show, None);
        assert!(status.message.unwrap().contains("lost your show"));
        assert_eq!(harness.context.web.lost_calls.lock().unwrap().len(), 2);
        // The stop settles it: Off, and nothing to end on the web.
        harness
            .context
            .on_session_stopped("session-1", Some("bearer".to_string()))
            .await;
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Off);
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
    }

    // Plan 222 D7: a node that fell off the network answers nothing, so a
    // connect sits in its timeout. The report runs on its own clock, from
    // inside that attempt: about 20 s after the feed went down, not after
    // the attempt gave up.
    #[tokio::test(start_paused = true)]
    async fn a_lost_report_interrupts_a_connect_that_hangs_and_lands_at_twenty_seconds() {
        let harness = harness(true);
        let server = live_show(&harness).await;
        let connects_before = harness.context.connector.connects.load(Ordering::SeqCst);
        server.drop_socket();
        // Every reconnect connects and then hears nothing (the black hole).
        for _ in 0..4 {
            harness
                .context
                .web
                .current
                .lock()
                .unwrap()
                .push_back(Ok(held_current(&created())));
        }
        harness
            .context
            .web
            .lost
            .lock()
            .unwrap()
            .push_back(Ok(lost_answer("ended", Some("node-unreachable"))));
        wait_for_phase(&harness.context.slot, CloudPhase::Connecting).await;
        let feed_down_at = tokio::time::Instant::now();
        note_feed_leg(&harness.context.slot, "session-1", true);
        wait_until_within(40, || {
            harness.context.web.lost_calls.lock().unwrap().len() == 1
        })
        .await;
        let reported_after = feed_down_at.elapsed();
        assert!(
            reported_after >= LOST_SHOW_FEED_DOWN
                && reported_after < LOST_SHOW_FEED_DOWN + Duration::from_secs(2),
            "reported {reported_after:?} after the feed went down"
        );
        // One hanging attempt was in flight; the welcome timeout (20 s from
        // 1 s in) had not fired.
        assert_eq!(
            harness.context.connector.connects.load(Ordering::SeqCst),
            connects_before + 1
        );
        wait_for_phase(&harness.context.slot, CloudPhase::Failed).await;
        let status = lock(&harness.context.slot).status();
        assert!(status.direct_fallback_available);
        assert_eq!(status.end_reason.as_deref(), Some("node-unreachable"));
    }

    // Plan 222 D7: a report the web cannot take keeps the show (unknown is
    // never direct), and a feed that comes back clears the clock: nothing
    // more is reported, and the socket's own reconnect carries on.
    #[tokio::test(start_paused = true)]
    async fn a_lost_report_the_web_cannot_take_keeps_the_show_and_a_feed_back_up_clears_the_clock()
    {
        let harness = harness(true);
        let server = live_show(&harness).await;
        server.drop_socket();
        // Refused for as long as this test keeps the socket down.
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .extend(std::iter::repeat_n(None, 40));
        for _ in 0..40 {
            harness
                .context
                .web
                .current
                .lock()
                .unwrap()
                .push_back(Ok(held_current(&created())));
        }
        wait_for_phase(&harness.context.slot, CloudPhase::Connecting).await;
        note_feed_leg(&harness.context.slot, "session-1", true);
        // The lost queue is empty: the web cannot take the report.
        wait_until(|| harness.context.web.lost_calls.lock().unwrap().len() == 1).await;
        tokio::time::sleep(Duration::from_secs(3)).await;
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Connecting);
        assert!(!status.direct_fallback_available);
        // The feed comes back: the clock clears, and nothing is reported
        // again however long the socket stays down.
        note_feed_leg(&harness.context.slot, "session-1", false);
        assert_eq!(
            lock(&harness.context.slot).feed_down_for(tokio::time::Instant::now()),
            None
        );
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert_eq!(harness.context.web.lost_calls.lock().unwrap().len(), 1);
        // Another session's monitor never moves this show's clock.
        note_feed_leg(&harness.context.slot, "session-other", true);
        assert_eq!(
            lock(&harness.context.slot).feed_down_for(tokio::time::Instant::now()),
            None
        );
        // The node is back: the next attempt (within the 15 s backoff)
        // connects and is welcomed.
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .clear();
        let mut reconnected = harness.context.connector.accept_within(20).await;
        assert_eq!(reconnected.next_frame().await["t"], "hello");
        reconnected.send(welcome_with_legs("live"));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;
        assert_eq!(harness.context.web.lost_calls.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn explicit_end_keeps_the_output_until_the_web_confirms() {
        let harness = harness(true);
        {
            let mut runtime = lock(&harness.context.slot);
            runtime.show = Some(ActiveShow {
                record: created_managed_talk().show,
                control: created_managed_talk().control,
                ingest: None,
                session_id: None,
                destinations: Vec::new(),
                handed_over: true,
                hold_image_png_base64: None,
                resuming: false,
            });
        }
        harness.context.web.end_fails.store(true, Ordering::SeqCst);
        assert!(
            harness
                .context
                .end_current_show(Some("bearer".into()))
                .await
                .is_err()
        );
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Ending);
        assert!(lock(&harness.context.slot).status().show.is_some());
        harness.context.web.end_fails.store(false, Ordering::SeqCst);
        let ended = harness
            .context
            .end_current_show(Some("bearer".into()))
            .await
            .unwrap();
        assert_eq!(ended.phase, CloudPhase::Off);
        assert!(ended.show.is_none());
    }

    /// A hand-over that failed while the web could not confirm the show's
    /// end keeps the show remembered: the runner may still hold the keys.
    #[test]
    fn an_unconfirmed_end_keeps_the_show_remembered() {
        let mut runtime = CloudShowRuntime {
            show: Some(ActiveShow {
                record: created().show,
                control: created().control,
                ingest: None,
                session_id: Some("session-1".to_string()),
                destinations: Vec::new(),
                handed_over: false,
                hold_image_png_base64: None,
                resuming: false,
            }),
            ..CloudShowRuntime::default()
        };
        assert_eq!(
            runtime.take_remembered_change(),
            Some(Some("sh_abc".to_string()))
        );
        runtime.clear_show(Some("handover-failed".to_string()));
        runtime.keep_remembering("sh_abc");
        assert_eq!(runtime.take_remembered_change(), None);
        assert_eq!(runtime.remembered_show(), Some("sh_abc"));
        // A confirmed end forgets it.
        runtime.show = Some(ActiveShow {
            record: created().show,
            control: created().control,
            ingest: None,
            session_id: None,
            destinations: Vec::new(),
            handed_over: false,
            hold_image_png_base64: None,
            resuming: false,
        });
        assert_eq!(runtime.take_remembered_change(), None, "the same show");
        runtime.clear_show(Some("ended-by-host".to_string()));
        assert_eq!(runtime.take_remembered_change(), Some(None));
    }

    #[test]
    fn client_info_carries_the_apps_version_not_the_crates() {
        let info = client_info_with_version("0.9.143".to_string());
        assert_eq!(info.app, "desktop");
        assert_eq!(info.version, "0.9.143");
        let wire = serde_json::to_value(&CreateShowRequest {
            device: None,
            kind: "solo".to_string(),
            outputs: Vec::new(),
            hold_max_seconds: 1800,
            client: info,
            preferred_region: None,
            room: None,
        })
        .unwrap();
        assert!(
            wire.get("room").is_none(),
            "a solo create carries no room block"
        );
        assert_eq!(wire["client"]["version"], "0.9.143");
        // `hello` carries the same client block.
        let hello = hello_frame("vcs1.x.y");
        assert_eq!(hello["client"]["app"], "desktop");
        assert!(
            hello["client"]["version"]
                .as_str()
                .is_some_and(|v| !v.is_empty())
        );
        // The real one reads what Electron set, or falls back to the crate.
        assert_eq!(
            client_info().version,
            crate::performance_check::desktop_app_version()
        );
    }

    // The `smoke:streaming-secrets` rule for the cloud (D15): the platform
    // keys and the show's own key and token reach the socket's hand-over
    // frame and nothing else. Not the renderer (`cloud.state`, `cloud.status`),
    // not a log (`Debug`), not a settings record.
    #[tokio::test(start_paused = true)]
    async fn no_plain_key_reaches_the_renderer_the_logs_or_the_settings() {
        let harness = harness(true);
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        let context = harness.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-9",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let mut server = harness.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome("starting"));
        let set = server.next_frame().await;
        server.send(ack(&set["id"]));
        let PrepareOutcome::Cloud(handover) = prepare.await.unwrap().unwrap() else {
            panic!("cloud");
        };
        server.send(json!({ "t": "state", "state": { "phase": "live", "legs": [
            { "id": "youtube-main", "platform": "youtube", "label": "YouTube", "orientation": "horizontal", "state": "live" }
        ]}}));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;

        let secrets = [YOUTUBE_KEY, TWITCH_KEY, INGEST_KEY, TOKEN];
        let leaks = |text: &str| -> Vec<&str> {
            secrets
                .iter()
                .copied()
                .filter(|secret| text.contains(secret))
                .collect()
        };
        // The renderer: every emitted cloud.state and the cloud.status answer.
        for status in harness.emitted.lock().unwrap().iter() {
            let json = serde_json::to_string(status).unwrap();
            assert!(
                leaks(&json).is_empty(),
                "cloud.state leaked {:?}",
                leaks(&json)
            );
        }
        let status_json = serde_json::to_string(&lock(&harness.context.slot).status()).unwrap();
        assert!(leaks(&status_json).is_empty());
        // The legs handed to the session's leg model.
        for (_, legs) in harness.legs.lock().unwrap().iter() {
            let json = serde_json::to_string(legs).unwrap();
            assert!(leaks(&json).is_empty());
        }
        // The logs: Debug of everything that holds a secret redacts it.
        let debug = format!(
            "{:?} {:?} {:?} {:?}",
            destinations(),
            handover,
            created().control,
            lock(&harness.context.slot).show.as_ref().unwrap()
        );
        assert!(leaks(&debug).is_empty(), "Debug leaked {:?}", leaks(&debug));
        // The settings record cannot carry a key: it has no field for one.
        let settings_json = serde_json::to_string(&lock(&harness.context.slot).settings).unwrap();
        assert!(leaks(&settings_json).is_empty());
        // The socket: the platform keys ride ONLY destinations.set, and the
        // show token ONLY hello.
        let sent = harness.context.connector.sent.lock().unwrap().clone();
        for frame in &sent {
            let text = frame.to_string();
            let found = leaks(&text);
            match frame["t"].as_str() {
                Some("hello") => assert_eq!(found, vec![TOKEN], "{text}"),
                Some("intent") if frame["kind"] == "destinations.set" => {
                    assert_eq!(found, vec![YOUTUBE_KEY, TWITCH_KEY], "{text}");
                }
                _ => assert!(found.is_empty(), "{text} leaked {found:?}"),
            }
        }
        assert!(sent.iter().any(|frame| frame["kind"] == "destinations.set"));
    }

    // --- Test cloud (C6b) -------------------------------------------------------

    /// A pusher that reports a scripted outcome after `seconds` of paused
    /// time, or holds until canceled.
    struct FakePusher {
        outcome: StdMutex<TestPushOutcome>,
        pushes: StdMutex<Vec<(String, u32)>>,
        cancels: Arc<AtomicUsize>,
        hold: bool,
    }

    impl FakePusher {
        fn clean() -> Arc<Self> {
            Arc::new(Self {
                outcome: StdMutex::new(TestPushOutcome {
                    ok: true,
                    certificate_failed: false,
                    detail: None,
                }),
                pushes: StdMutex::new(Vec::new()),
                cancels: Arc::new(AtomicUsize::new(0)),
                hold: false,
            })
        }

        fn holding() -> Arc<Self> {
            let mut pusher = Arc::try_unwrap(Self::clean()).ok().unwrap();
            pusher.hold = true;
            Arc::new(pusher)
        }

        fn with_outcome(outcome: TestPushOutcome) -> Arc<Self> {
            let pusher = Self::clean();
            *pusher.outcome.lock().unwrap() = outcome;
            pusher
        }
    }

    impl CloudTestPusher for FakePusher {
        fn push(
            &self,
            _ingest: ShowIngest,
            output: ShowOutputSpec,
            seconds: u64,
            mut cancel: watch::Receiver<bool>,
        ) -> TestPushFuture {
            self.pushes
                .lock()
                .unwrap()
                .push((orientation_id(output.orientation), output.video_kbps));
            let outcome = self.outcome.lock().unwrap().clone();
            let hold = self.hold;
            let cancels = self.cancels.clone();
            Box::pin(async move {
                let wait = async {
                    if hold {
                        std::future::pending::<()>().await;
                    } else {
                        tokio::time::sleep(Duration::from_secs(seconds)).await;
                    }
                };
                tokio::select! {
                    _ = wait => Ok(outcome),
                    _ = wait_canceled(&mut cancel) => {
                        cancels.fetch_add(1, Ordering::SeqCst);
                        Ok(TestPushOutcome { ok: false, certificate_failed: false, detail: Some("canceled".to_string()) })
                    }
                }
            })
        }
    }

    fn test_outputs() -> Vec<ShowOutputSpec> {
        vec![ShowOutputSpec {
            orientation: StreamOutputOrientation::Horizontal,
            width: 1920,
            height: 1080,
            fps: 60,
            video_kbps: 6000,
            audio_kbps: 160,
        }]
    }

    fn feed_state(phase: &str, kbps: u64) -> Value {
        json!({ "t": "state", "state": {
            "phase": phase,
            "liveSeconds": 1,
            "feeds": [{ "orientation": "horizontal", "connected": kbps > 0, "kbps": kbps }],
            "legs": []
        }})
    }

    /// Reads the desktop's frames until `show.end`, skipping pings, and acks it.
    async fn ack_show_end(server: &mut FakeServer) {
        loop {
            let frame = server.next_frame().await;
            if frame["kind"] == "show.end" {
                server.send(ack(&frame["id"]));
                return;
            }
            assert_eq!(frame["t"], "ping", "unexpected frame {frame}");
        }
    }

    fn test_status(slot: &CloudShowSlot) -> CloudTestStatus {
        lock(slot).status().test.expect("a test block")
    }

    #[tokio::test(start_paused = true)]
    async fn a_test_creates_a_test_show_pushes_ten_seconds_and_judges_the_upload() {
        let harness = harness(true);
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        let pusher = FakePusher::clean();
        let status = harness
            .context
            .start_test(Some("bearer".to_string()), test_outputs(), pusher.clone())
            .unwrap();
        assert_eq!(
            status.test.as_ref().unwrap().phase,
            CloudTestPhase::Creating
        );
        assert!(lock(&harness.context.slot).test_running());
        // The slot's show is untouched: the Studio sees Off throughout.
        assert_eq!(status.phase, CloudPhase::Off);

        let mut server = harness.context.connector.accept().await;
        let hello = server.next_frame().await;
        assert_eq!(hello["t"], "hello");
        server.send(welcome("starting"));
        wait_until(|| test_status(&harness.context.slot).phase == CloudTestPhase::Pushing).await;
        assert_eq!(
            pusher.pushes.lock().unwrap().as_slice(),
            &[("horizontal".to_string(), 6000)]
        );
        // The runner's view of the feed: a partial first poll, then steady.
        server.send(feed_state("live", 2000));
        server.send(feed_state("live", 6100));
        server.send(feed_state("live", 6150));
        server.send(feed_state("live", 6100));
        ack_show_end(&mut server).await;
        wait_until(|| !lock(&harness.context.slot).test_running()).await;

        let test = test_status(&harness.context.slot);
        assert_eq!(test.phase, CloudTestPhase::Done);
        let result = test.result.unwrap();
        assert!(result.ok, "{result:?}");
        assert_eq!(result.reason, None);
        assert!(result.time_to_live_ms.is_some());
        assert_eq!(result.uploads.len(), 1);
        assert_eq!(result.uploads[0].target_kbps, 6000);
        assert_eq!(result.uploads[0].measured_kbps, Some(6100));
        // The web saw a test create and its end; the runner saw show.end.
        assert_eq!(
            harness.context.web.create_kinds.lock().unwrap().as_slice(),
            &["test".to_string()]
        );
        assert_eq!(
            harness.context.web.end_calls.lock().unwrap().as_slice(),
            &["sh_abc".to_string()]
        );
        let sent = harness.context.connector.sent.lock().unwrap().clone();
        assert!(sent.iter().any(|frame| frame["kind"] == "show.end"));
        assert!(
            !sent.iter().any(|frame| frame["kind"] == "destinations.set"),
            "a test never hands destinations over"
        );
        // The Studio's show slot never changed hands.
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Off);
        assert!(lock(&harness.context.slot).show.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_upload_fails_the_test_with_what_it_reached() {
        let harness = harness(true);
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        harness
            .context
            .start_test(
                Some("bearer".to_string()),
                test_outputs(),
                FakePusher::clean(),
            )
            .unwrap();
        let mut server = harness.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome("starting"));
        server.send(feed_state("live", 2100));
        server.send(feed_state("live", 2050));
        server.send(feed_state("live", 2100));
        ack_show_end(&mut server).await;
        wait_until(|| !lock(&harness.context.slot).test_running()).await;
        let result = test_status(&harness.context.slot).result.unwrap();
        assert!(!result.ok);
        assert_eq!(result.reason, Some(CloudTestReason::TooSlow));
        assert_eq!(result.uploads[0].measured_kbps, Some(2100));
        assert!(result.time_to_live_ms.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_certificate_and_a_feed_that_never_arrives_are_named() {
        // The certificate first: FFmpeg refused the node, nothing else counts.
        let refused = harness(true);
        *refused.context.web.create.lock().unwrap() = Some(Ok(created()));
        refused
            .context
            .start_test(
                Some("bearer".to_string()),
                test_outputs(),
                FakePusher::with_outcome(TestPushOutcome {
                    ok: false,
                    certificate_failed: true,
                    detail: Some("[tls] certificate verify failed".to_string()),
                }),
            )
            .unwrap();
        let mut server = refused.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome("starting"));
        ack_show_end(&mut server).await;
        wait_until(|| !lock(&refused.context.slot).test_running()).await;
        let result = test_status(&refused.context.slot).result.unwrap();
        assert_eq!(result.reason, Some(CloudTestReason::Certificate));
        assert!(
            result
                .message
                .unwrap()
                .contains("certificate verify failed")
        );

        // A clean push the runner never saw: something blocks the stream.
        let quiet = harness(true);
        *quiet.context.web.create.lock().unwrap() = Some(Ok(created()));
        quiet
            .context
            .start_test(
                Some("bearer".to_string()),
                test_outputs(),
                FakePusher::clean(),
            )
            .unwrap();
        let mut server = quiet.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome("starting"));
        ack_show_end(&mut server).await;
        wait_until(|| !lock(&quiet.context.slot).test_running()).await;
        let result = test_status(&quiet.context.slot).result.unwrap();
        assert_eq!(result.reason, Some(CloudTestReason::NoFeed));
        assert_eq!(result.time_to_live_ms, None);
        assert_eq!(result.uploads[0].measured_kbps, None);
        assert_eq!(quiet.context.web.end_calls.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_web_refusing_the_test_names_the_reason_and_nothing_connects() {
        let harness = harness(true);
        *harness.context.web.create.lock().unwrap() = Some(Err(CloudApiError::TestLimit {
            reset_at: Some("2026-10-17T13:00:00.000Z".to_string()),
        }));
        harness
            .context
            .start_test(
                Some("bearer".to_string()),
                test_outputs(),
                FakePusher::clean(),
            )
            .unwrap();
        wait_until(|| !lock(&harness.context.slot).test_running()).await;
        let result = test_status(&harness.context.slot).result.unwrap();
        assert_eq!(result.reason, Some(CloudTestReason::Limit));
        assert_eq!(result.reset_at.as_deref(), Some("2026-10-17T13:00:00.000Z"));
        assert_eq!(result.uploads[0].target_kbps, 6000);
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());

        // The node unreachable at hello: can't reach, and the show is ended.
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .push_back(None);
        harness
            .context
            .start_test(
                Some("bearer".to_string()),
                test_outputs(),
                FakePusher::clean(),
            )
            .unwrap();
        wait_until(|| !lock(&harness.context.slot).test_running()).await;
        let result = test_status(&harness.context.slot).result.unwrap();
        assert_eq!(result.reason, Some(CloudTestReason::CantReach));
        assert_eq!(
            harness.context.web.end_calls.lock().unwrap().as_slice(),
            &["sh_abc".to_string()]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_test_refuses_while_signed_out_unentitled_a_show_is_held_or_a_test_runs() {
        let unentitled = harness(false);
        assert_eq!(
            unentitled
                .context
                .start_test(None, test_outputs(), FakePusher::clean())
                .unwrap_err(),
            CloudTestRefusal::SignedOut
        );
        assert_eq!(
            unentitled
                .context
                .start_test(
                    Some("bearer".to_string()),
                    test_outputs(),
                    FakePusher::clean()
                )
                .unwrap_err(),
            CloudTestRefusal::NotEntitled
        );

        let harness = harness(true);
        assert_eq!(
            harness
                .context
                .start_test(Some("bearer".to_string()), Vec::new(), FakePusher::clean())
                .unwrap_err(),
            CloudTestRefusal::NoOutputs
        );
        lock(&harness.context.slot).show = Some(ActiveShow {
            record: created().show,
            control: created().control,
            ingest: None,
            session_id: None,
            destinations: Vec::new(),
            handed_over: false,
            hold_image_png_base64: None,
            resuming: false,
        });
        assert_eq!(
            harness
                .context
                .start_test(
                    Some("bearer".to_string()),
                    test_outputs(),
                    FakePusher::clean()
                )
                .unwrap_err(),
            CloudTestRefusal::ShowLive
        );
        lock(&harness.context.slot).show = None;

        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        harness
            .context
            .start_test(
                Some("bearer".to_string()),
                test_outputs(),
                FakePusher::holding(),
            )
            .unwrap();
        assert_eq!(
            harness
                .context
                .start_test(
                    Some("bearer".to_string()),
                    test_outputs(),
                    FakePusher::clean()
                )
                .unwrap_err(),
            CloudTestRefusal::Running
        );
        assert_eq!(CloudTestRefusal::Running.code(), "cloud-test-running");
        harness.context.cancel_test().await;
        assert!(!lock(&harness.context.slot).test_running());
    }

    #[tokio::test(start_paused = true)]
    async fn go_live_ends_a_running_test_first_and_drops_its_result() {
        let harness = harness(true);
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        let pusher = FakePusher::holding();
        harness
            .context
            .start_test(Some("bearer".to_string()), test_outputs(), pusher.clone())
            .unwrap();
        let mut test_server = harness.context.connector.accept().await;
        let _hello = test_server.next_frame().await;
        test_server.send(welcome("starting"));
        wait_until(|| test_status(&harness.context.slot).phase == CloudTestPhase::Pushing).await;

        let context = harness.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-live",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        // The test ends on the socket and the web before the show is created.
        ack_show_end(&mut test_server).await;
        wait_until(|| !lock(&harness.context.slot).test_running()).await;
        assert_eq!(pusher.cancels.load(Ordering::SeqCst), 1);
        assert_eq!(lock(&harness.context.slot).status().test, None);
        assert_eq!(
            harness.context.web.end_calls.lock().unwrap().as_slice(),
            &["sh_abc".to_string()]
        );

        let mut show_server = harness.context.connector.accept().await;
        let _hello = show_server.next_frame().await;
        show_server.send(welcome("starting"));
        let set = show_server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        show_server.send(ack(&set["id"]));
        let PrepareOutcome::Cloud(_) = prepare.await.unwrap().unwrap() else {
            panic!("the show should have started through the cloud");
        };
        assert_eq!(
            harness.context.web.create_kinds.lock().unwrap().as_slice(),
            &["test".to_string(), "solo".to_string()]
        );
    }

    #[test]
    fn the_test_verdict_orders_its_reasons() {
        let outputs = test_outputs();
        let clean: Vec<Result<TestPushOutcome>> = vec![Ok(TestPushOutcome {
            ok: true,
            certificate_failed: false,
            detail: None,
        })];
        let steady: HashMap<String, Vec<u32>> =
            HashMap::from([("horizontal".to_string(), vec![1000, 6100, 6200])]);
        let verdict = |samples: &HashMap<String, Vec<u32>>,
                       outcomes: &[Result<TestPushOutcome>],
                       live: Option<u64>,
                       ended: Option<&str>,
                       timed_out: bool| {
            test_verdict(TestVerdictInput {
                outputs: &outputs,
                samples,
                outcomes,
                time_to_live_ms: live,
                ended_by_runner: ended.map(str::to_string),
                timed_out,
            })
        };
        let ok = verdict(&steady, &clean, Some(2300), None, false);
        assert!(ok.ok);
        assert_eq!(ok.uploads[0].measured_kbps, Some(6100));
        assert_eq!(ok.time_to_live_ms, Some(2300));
        assert_eq!(ok.message, None);

        // 85% of video plus audio is the line: 5236 kbps here.
        let edge = HashMap::from([("horizontal".to_string(), vec![5236])]);
        assert!(verdict(&edge, &clean, Some(1), None, false).ok);
        let under = HashMap::from([("horizontal".to_string(), vec![5235])]);
        assert_eq!(
            verdict(&under, &clean, Some(1), None, false).reason,
            Some(CloudTestReason::TooSlow)
        );
        assert_eq!(
            verdict(&steady, &clean, None, None, false).reason,
            Some(CloudTestReason::NoFeed)
        );
        assert_eq!(
            verdict(&steady, &clean, Some(1), Some("no-feed"), false).reason,
            Some(CloudTestReason::Failed)
        );
        let timed = verdict(&steady, &clean, Some(1), None, true);
        assert_eq!(timed.reason, Some(CloudTestReason::Failed));
        assert_eq!(
            timed.message.as_deref(),
            Some("the test did not finish in time")
        );
        let certificate: Vec<Result<TestPushOutcome>> = vec![Ok(TestPushOutcome {
            ok: false,
            certificate_failed: true,
            detail: Some("certificate verify failed".to_string()),
        })];
        assert_eq!(
            verdict(&steady, &certificate, Some(1), Some("ended"), true).reason,
            Some(CloudTestReason::Certificate)
        );
        let crashed: Vec<Result<TestPushOutcome>> = vec![Err(anyhow::anyhow!("ffmpeg exited 1"))];
        let failed = verdict(&steady, &crashed, Some(1), None, false);
        assert_eq!(failed.reason, Some(CloudTestReason::Failed));
        assert!(failed.message.unwrap().contains("ffmpeg exited 1"));
        // A push that never ran (FFmpeg missing) is this computer's failure,
        // never a feed the network blocked.
        let never_ran: Vec<Result<TestPushOutcome>> = vec![Err(anyhow::anyhow!(
            "The Videorc Cloud test couldn't start FFmpeg."
        ))];
        assert_eq!(
            verdict(&HashMap::new(), &never_ran, None, None, false).reason,
            Some(CloudTestReason::Failed)
        );
        // Live and clean, but the node never measured the feed: unmeasured,
        // never an unmeasured "too slow".
        let unmeasured = verdict(&HashMap::new(), &clean, Some(1), None, false);
        assert!(unmeasured.ok, "{unmeasured:?}");
        assert_eq!(unmeasured.uploads[0].measured_kbps, None);
        assert_eq!(median_kbps(&[]), None);
        assert_eq!(median_kbps(&[3, 1, 2]), Some(2));
    }

    #[tokio::test(start_paused = true)]
    async fn a_test_show_left_open_on_the_web_is_ended_before_a_go_live_or_a_new_test() {
        // A crashed desktop's test still holds the account's one open show.
        let stale = ShowRecord {
            output_profile: None,
            id: "sh_test".to_string(),
            status: "live".to_string(),
            kind: "test".to_string(),
            ..created().show
        };

        // Go Live: the web refuses with the test; it is ended, never adopted
        // as resumable, and the show is created once more.
        let go_live = harness(true);
        let web = &go_live.context.web;
        web.create_queue
            .lock()
            .unwrap()
            .push_back(Err(CloudApiError::ShowLive(Some(Box::new(stale.clone())))));
        *web.create.lock().unwrap() = Some(Ok(created()));
        let context = go_live.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-1",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let mut server = go_live.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome("starting"));
        let set = server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        server.send(ack(&set["id"]));
        let PrepareOutcome::Cloud(handover) = prepare.await.unwrap().unwrap() else {
            panic!("Go Live goes through a new show");
        };
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(*web.end_calls.lock().unwrap(), vec!["sh_test".to_string()]);
        assert_eq!(web.create_calls.load(Ordering::SeqCst), 2, "one retry");
        assert_eq!(web.current_calls.load(Ordering::SeqCst), 0, "never adopted");

        // A new test: the stale one is ended and the new one runs.
        let tester = harness(true);
        let web = &tester.context.web;
        web.create_queue
            .lock()
            .unwrap()
            .push_back(Err(CloudApiError::ShowLive(Some(Box::new(stale.clone())))));
        *web.create.lock().unwrap() = Some(Ok(created()));
        tester
            .context
            .start_test(
                Some("bearer".to_string()),
                test_outputs(),
                FakePusher::clean(),
            )
            .unwrap();
        let mut server = tester.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome("starting"));
        server.send(feed_state("live", 6100));
        server.send(feed_state("live", 6150));
        ack_show_end(&mut server).await;
        wait_until(|| !lock(&tester.context.slot).test_running()).await;
        let result = test_status(&tester.context.slot).result.unwrap();
        assert!(result.ok, "{result:?}");
        assert_eq!(
            *web.end_calls.lock().unwrap(),
            vec!["sh_test".to_string(), "sh_abc".to_string()]
        );
        assert_eq!(
            *web.create_kinds.lock().unwrap(),
            vec!["test".to_string(), "test".to_string()]
        );

        // A show that is not a test stays: the test names it and ends nothing.
        let busy = harness(true);
        *busy.context.web.create.lock().unwrap() =
            Some(Err(CloudApiError::ShowLive(Some(Box::new(ShowRecord {
                output_profile: None,
                status: "live".to_string(),
                ..created().show
            })))));
        busy.context
            .start_test(
                Some("bearer".to_string()),
                test_outputs(),
                FakePusher::clean(),
            )
            .unwrap();
        wait_until(|| !lock(&busy.context.slot).test_running()).await;
        let result = test_status(&busy.context.slot).result.unwrap();
        assert_eq!(result.reason, Some(CloudTestReason::ShowLive));
        assert!(busy.context.web.end_calls.lock().unwrap().is_empty());
        assert_eq!(busy.context.web.create_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_start_stops_a_running_test_without_waiting_for_it() {
        let harness = harness(true);
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        let pusher = FakePusher::holding();
        harness
            .context
            .start_test(Some("bearer".to_string()), test_outputs(), pusher.clone())
            .unwrap();
        let mut server = harness.context.connector.accept().await;
        let _hello = server.next_frame().await;
        server.send(welcome("starting"));
        wait_until(|| test_status(&harness.context.slot).phase == CloudTestPhase::Pushing).await;

        // The signal answers at once; the task stops the push and ends the
        // test's show on its own, and its result is dropped.
        assert!(lock(&harness.context.slot).signal_test_cancel());
        assert!(lock(&harness.context.slot).test_running(), "nothing waited");
        ack_show_end(&mut server).await;
        wait_until(|| !lock(&harness.context.slot).test_running()).await;
        assert_eq!(pusher.cancels.load(Ordering::SeqCst), 1);
        assert_eq!(lock(&harness.context.slot).status().test, None);
        assert_eq!(
            *harness.context.web.end_calls.lock().unwrap(),
            vec!["sh_abc".to_string()]
        );
        assert!(!lock(&harness.context.slot).signal_test_cancel());
    }

    // Plan 222 review M3: the Go Live hand-over's `destinations.set` carries
    // `replace: true` (the runner ends the legs it does not name), and a
    // single-id Reconnect carries no flag, so the other legs keep running.
    #[tokio::test(start_paused = true)]
    async fn the_hand_over_replaces_the_runners_legs_and_a_reconnect_does_not() {
        let harness = harness(true);
        let mut server = live_show(&harness).await;
        let set = harness
            .context
            .connector
            .sent
            .lock()
            .unwrap()
            .iter()
            .find(|frame| frame["kind"] == "destinations.set")
            .cloned()
            .expect("the hand-over");
        assert_eq!(set["replace"], true);
        assert_eq!(set["destinations"].as_array().unwrap().len(), 2);

        let context = harness.context.clone();
        let reconnect =
            tokio::spawn(async move { context.reconnect_destination("youtube-main").await });
        let frame = loop {
            let frame = server.next_frame().await;
            if frame["t"] != "ping" {
                break frame;
            }
        };
        assert_eq!(frame["kind"], "destinations.set");
        assert_eq!(frame["destinations"].as_array().unwrap().len(), 1);
        assert_eq!(frame["destinations"][0]["id"], "youtube-main");
        assert!(frame.get("replace").is_none(), "{frame}");
        server.send(ack(&frame["id"]));
        reconnect.await.unwrap().unwrap();
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Live);
    }

    // Plan 222 review M1: a Stop while offline (the socket down, the web
    // unreachable) ends the show on this computer but can confirm nothing:
    // the runner may still hold the platforms, so the show stays remembered
    // and the next launch or Go Live asks the web first. Either confirmation
    // (the runner's ack, the web's end) forgets it.
    #[tokio::test(start_paused = true)]
    async fn a_stop_nobody_confirmed_keeps_the_show_remembered() {
        // Neither: remembered, and the launch check is owed again.
        let harness = harness(true);
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse::default()));
        harness.context.detect_current_show("bearer").await.unwrap();
        assert!(!launch_check_due(&lock(&harness.context.slot), true));
        let server = live_show(&harness).await;
        assert_eq!(
            *harness.remembered.lock().unwrap(),
            vec![Some("sh_abc".to_string())]
        );
        server.drop_socket();
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .extend(std::iter::repeat_n(None, 20));
        harness.context.web.end_fails.store(true, Ordering::SeqCst);
        wait_for_phase(&harness.context.slot, CloudPhase::Connecting).await;
        harness
            .context
            .on_session_stopped("session-1", Some("bearer".to_string()))
            .await;
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Off);
        assert_eq!(status.show, None);
        assert_eq!(
            *harness.context.web.end_calls.lock().unwrap(),
            vec!["sh_abc".to_string()]
        );
        assert_eq!(
            lock(&harness.context.slot).remembered_show(),
            Some("sh_abc")
        );
        assert_eq!(
            *harness.remembered.lock().unwrap(),
            vec![Some("sh_abc".to_string())],
            "never forgotten"
        );
        assert!(launch_check_due(&lock(&harness.context.slot), true));
        // The next Go Live asks the web before any direct leg (D6).
        let asked_before = harness.context.web.current_calls.load(Ordering::SeqCst);
        let outcome = harness
            .context
            .prepare_session(
                "session-2",
                Some("bearer".to_string()),
                Vec::new(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Direct));
        assert_eq!(
            harness.context.web.current_calls.load(Ordering::SeqCst),
            asked_before + 1
        );
        let status = lock(&harness.context.slot).status();
        assert_eq!(
            status.fallback.map(|fallback| fallback.reason),
            Some(CloudFallbackReason::CloudUnchecked)
        );

        // The web confirms the end: forgotten, whatever the runner said.
        let harness = harness_remembering(true, None);
        let server = live_show(&harness).await;
        server.drop_socket();
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .extend(std::iter::repeat_n(None, 20));
        wait_for_phase(&harness.context.slot, CloudPhase::Connecting).await;
        harness
            .context
            .on_session_stopped("session-1", Some("bearer".to_string()))
            .await;
        assert_eq!(lock(&harness.context.slot).remembered_show(), None);
        assert_eq!(
            *harness.remembered.lock().unwrap(),
            vec![Some("sh_abc".to_string()), None]
        );

        // The runner acks the end: forgotten, whatever the web said.
        let harness = harness_remembering(true, None);
        let mut server = live_show(&harness).await;
        harness.context.web.end_fails.store(true, Ordering::SeqCst);
        let context = harness.context.clone();
        let stop = tokio::spawn(async move {
            context
                .on_session_stopped("session-1", Some("bearer".to_string()))
                .await
        });
        ack_show_end(&mut server).await;
        stop.await.unwrap();
        assert_eq!(lock(&harness.context.slot).remembered_show(), None);
        assert_eq!(
            *harness.remembered.lock().unwrap(),
            vec![Some("sh_abc".to_string()), None]
        );

        // Signed out with the socket down: nothing can confirm; remembered.
        let harness = harness_remembering(true, None);
        let server = live_show(&harness).await;
        server.drop_socket();
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .extend(std::iter::repeat_n(None, 20));
        wait_for_phase(&harness.context.slot, CloudPhase::Connecting).await;
        harness.context.on_session_stopped("session-1", None).await;
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
        assert_eq!(
            lock(&harness.context.slot).remembered_show(),
            Some("sh_abc")
        );
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Off);
    }

    // Plan 222 review M2: a show this desktop remembers but could not
    // confirm, with nobody signed in to ask: the start fails, as a held
    // show's does, and the show stays remembered. Never direct unchecked.
    #[tokio::test(start_paused = true)]
    async fn a_remembered_show_while_signed_out_fails_go_live_instead_of_streaming_directly() {
        for entitled in [true, false] {
            let harness = harness_remembering(entitled, Some("sh_abc"));
            let error = harness
                .context
                .prepare_session("session-x", None, Vec::new(), destinations(), None)
                .await
                .expect_err("never direct beside a show nobody could check");
            assert_eq!(
                error.to_string(),
                "Sign in to Videorc to resume the stream."
            );
            assert_eq!(harness.context.web.current_calls.load(Ordering::SeqCst), 0);
            assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 0);
            assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
            let status = lock(&harness.context.slot).status();
            assert_eq!(status.phase, CloudPhase::Off);
            assert_eq!(status.fallback, None, "nothing streamed, no toast");
            assert_eq!(
                lock(&harness.context.slot).remembered_show(),
                Some("sh_abc")
            );
            assert!(
                harness.remembered.lock().unwrap().is_empty(),
                "still remembered"
            );
        }
    }

    // Plan 222 review L1: the launch check connects its banner socket after
    // the web answers; a Resume (or Go Live) that binds the show while that
    // connect is in flight installs its own socket, and the late banner
    // socket closes instead of displacing it.
    #[tokio::test(start_paused = true)]
    async fn a_late_launch_check_socket_never_displaces_a_resume_that_bound_the_show() {
        let harness = harness(true);
        let created = created();
        for _ in 0..2 {
            harness
                .context
                .web
                .current
                .lock()
                .unwrap()
                .push_back(Ok(CurrentShowResponse {
                    on_air: None,
                    show: Some(created.show.clone()),
                    control: Some(created.control.clone()),
                    ingest: None,
                }));
        }
        let context = harness.context.clone();
        let detect = tokio::spawn(async move { context.detect_current_show("bearer").await });
        // The banner socket: hello sent, welcome not yet answered.
        let mut banner = harness.context.connector.accept().await;
        assert_eq!(banner.next_frame().await["t"], "hello");
        assert_eq!(
            lock(&harness.context.slot).resumable_show_id().as_deref(),
            Some("sh_abc")
        );

        // Resume meanwhile: its own socket, the ingest handed back.
        let context = harness.context.clone();
        let resume = tokio::spawn(async move {
            context
                .resume_session("session-r", Some("bearer".to_string()), None)
                .await
        });
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(welcome("hold"));
        let ask = server.next_frame().await;
        assert_eq!(ask["kind"], "ingest.get");
        server.send(json!({
            "t": "ack",
            "id": ask["id"],
            "ok": true,
            "result": { "ingest": [{
                "orientation": "horizontal",
                "serverUrl": "rtmps://eu-hel-1.live.videorc.com:1936/live",
                "streamKey": INGEST_KEY,
            }] },
        }));
        let handover = resume.await.unwrap().unwrap();
        assert_eq!(handover.show_id, "sh_abc");
        let generation = lock(&harness.context.slot).generation;
        assert_eq!(
            lock(&harness.context.slot).status().session_id.as_deref(),
            Some("session-r")
        );

        // The banner's welcome lands late: nothing changes hands.
        banner.send(welcome("hold"));
        detect.await.unwrap().unwrap();
        let status = lock(&harness.context.slot).status();
        assert_eq!(
            lock(&harness.context.slot).generation,
            generation,
            "the resume's socket stays"
        );
        assert_eq!(status.session_id.as_deref(), Some("session-r"));
        assert!(status.connected);
        // The show's control still goes through the resume's socket: Stop
        // ends the show there.
        let context = harness.context.clone();
        let stop = tokio::spawn(async move {
            context
                .on_session_stopped("session-r", Some("bearer".to_string()))
                .await
        });
        ack_show_end(&mut server).await;
        stop.await.unwrap();
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Off);
    }

    // Plan 222 review L2: a reconnect refused for a bad token asks the web;
    // the same show listed without a control token (the web cannot mint one
    // right now) is unknown, not gone: the runner still holds the
    // platforms, so the desktop keeps reconnecting and never goes direct.
    // Listed ended, or as another show, it is gone as before.
    #[tokio::test(start_paused = true)]
    async fn a_show_listed_without_a_token_keeps_the_desktop_reconnecting() {
        let harness = harness(true);
        let server = live_show(&harness).await;
        server.drop_socket();
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .push_back(Some(CLOSE_CODE_BAD_TOKEN));
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse {
                on_air: None,
                show: Some(ShowRecord {
                    output_profile: None,
                    status: "live".to_string(),
                    ..created().show
                }),
                control: None,
                ingest: None,
            }));
        wait_for_phase(&harness.context.slot, CloudPhase::Connecting).await;
        wait_until(|| harness.context.web.current_calls.load(Ordering::SeqCst) >= 1).await;
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Connecting);
        assert!(status.show.is_some());
        assert!(!status.direct_fallback_available);
        // The refused socket (the fake pushes one for a close code too) is
        // spent; the next attempt is taken, and the show carries on.
        let _refused = harness.context.connector.accept().await;
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(welcome_with_legs("live"));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 3);

        // Listed ended (a token or not): gone.
        server.drop_socket();
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .push_back(Some(CLOSE_CODE_BAD_TOKEN));
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse {
                on_air: None,
                show: Some(ShowRecord {
                    output_profile: None,
                    status: "ended".to_string(),
                    ..created().show
                }),
                control: Some(created().control),
                ingest: None,
            }));
        wait_for_phase(&harness.context.slot, CloudPhase::Failed).await;
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.end_reason.as_deref(), Some("show-gone"));
        assert!(status.direct_fallback_available);
    }

    // Plan 222 review L4: a relaunched desktop whose resume cannot reach the
    // node has no socket loop to report the show lost from (D7), so the
    // resume asks the lost route itself. Kept (the node answered the web),
    // or the web could not be asked: the resume fails and the show stays
    // resumable. Ended (the node did not answer): the show is gone, and Go
    // Live starts a new one.
    #[tokio::test(start_paused = true)]
    async fn a_resume_whose_node_does_not_answer_reports_the_show_lost() {
        let harness = harness(true);
        relaunched_with_a_resumable_show(&harness).await;
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .push_back(None);
        harness
            .context
            .web
            .lost
            .lock()
            .unwrap()
            .push_back(Ok(lost_answer("live", None)));
        let error = harness
            .context
            .resume_session("session-r", Some("bearer".to_string()), None)
            .await
            .expect_err("kept: the resume fails");
        assert!(
            error.to_string().contains("could not be reached"),
            "{error}"
        );
        {
            let calls = harness.context.web.lost_calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0, "sh_abc");
            assert_eq!(calls[0].1.control_lost, Some(true));
            assert_eq!(calls[0].1.feed_failed_seconds, None);
            assert!(calls[0].1.at.is_some());
        }
        assert_eq!(
            lock(&harness.context.slot).resumable_show_id().as_deref(),
            Some("sh_abc")
        );

        // The web could not take the report: the same, still resumable.
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(held_current(&created())));
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .push_back(None);
        let error = harness
            .context
            .resume_session("session-r", Some("bearer".to_string()), None)
            .await
            .expect_err("unknown: the resume fails");
        assert!(
            error.to_string().contains("could not be reached"),
            "{error}"
        );
        assert_eq!(harness.context.web.lost_calls.lock().unwrap().len(), 2);
        assert_eq!(
            lock(&harness.context.slot).resumable_show_id().as_deref(),
            Some("sh_abc")
        );

        // The node did not answer the web: ended, and Go Live starts anew.
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(held_current(&created())));
        harness
            .context
            .connector
            .refuse_next
            .lock()
            .unwrap()
            .push_back(None);
        harness
            .context
            .web
            .lost
            .lock()
            .unwrap()
            .push_back(Ok(lost_answer("ended", Some("node-unreachable"))));
        *harness.context.web.create.lock().unwrap() = Some(Ok(created()));
        let context = harness.context.clone();
        let prepare = tokio::spawn(async move {
            context
                .prepare_session(
                    "session-g",
                    Some("bearer".to_string()),
                    Vec::new(),
                    destinations(),
                    None,
                )
                .await
        });
        let mut server = harness.context.connector.accept().await;
        assert_eq!(server.next_frame().await["t"], "hello");
        server.send(welcome("starting"));
        let set = server.next_frame().await;
        assert_eq!(set["kind"], "destinations.set");
        server.send(ack(&set["id"]));
        let PrepareOutcome::Cloud(handover) = prepare.await.unwrap().unwrap() else {
            panic!("a new show, never direct");
        };
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(harness.context.web.lost_calls.lock().unwrap().len(), 3);
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 1);
        assert!(
            harness.context.web.end_calls.lock().unwrap().is_empty(),
            "ended by the web; nothing to end"
        );
    }

    // Plan 222 review L4: the launch check counts as done only once the web
    // has answered; until then every successful entitlement refresh runs it
    // again (`launch_check_due`), two at once are one, and a sign-out owes
    // a fresh one for the next sign-in.
    #[tokio::test(start_paused = true)]
    async fn the_launch_check_is_due_until_the_web_answers_and_runs_once_at_a_time() {
        let harness = harness_remembering(true, Some("sh_abc"));
        assert!(launch_check_due(&lock(&harness.context.slot), true));
        // The web unreachable: still due, the show still remembered.
        assert!(harness.context.detect_current_show("bearer").await.is_err());
        assert!(launch_check_due(&lock(&harness.context.slot), true));
        assert_eq!(
            lock(&harness.context.slot).remembered_show(),
            Some("sh_abc")
        );
        // Two checks at once: one asks the web, the other returns at once.
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(held_current(&created())));
        let context = harness.context.clone();
        let first = tokio::spawn(async move { context.detect_current_show("bearer").await });
        let mut banner = harness.context.connector.accept().await;
        assert_eq!(banner.next_frame().await["t"], "hello");
        harness.context.detect_current_show("bearer").await.unwrap();
        assert_eq!(harness.context.web.current_calls.load(Ordering::SeqCst), 2);
        banner.send(welcome("hold"));
        let status = first.await.unwrap().unwrap();
        assert!(status.show.unwrap().resumable);
        assert!(status.connected);
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 1);
        // Answered: no longer due.
        assert!(!launch_check_due(&lock(&harness.context.slot), true));

        // Nothing to find: answered too, and a sign-out owes a fresh check.
        let harness = harness_remembering(true, None);
        harness
            .context
            .web
            .current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse::default()));
        harness.context.detect_current_show("bearer").await.unwrap();
        assert!(!launch_check_due(&lock(&harness.context.slot), true));
        harness.context.hydrate_entitlement(None, None);
        assert!(
            !launch_check_due(&lock(&harness.context.slot), true),
            "signed out: no account to check for"
        );
        harness.context.hydrate_entitlement(
            Some(EntitlementPlan::Max),
            Some(AiCapabilitiesCloud {
                enabled: true,
                seconds_per_month: 360_000,
                ..AiCapabilitiesCloud::default()
            }),
        );
        assert!(
            launch_check_due(&lock(&harness.context.slot), true),
            "the next sign-in checks again"
        );
    }

    // Plan 222 review L5: a show the runner ends (the hold limit, the
    // 12-hour cap) leaves the session's platform rows: they go Stopped, with
    // the reason in plain words, before the show is forgotten.
    #[tokio::test(start_paused = true)]
    async fn a_show_the_runner_ends_stops_the_platform_rows() {
        let harness = harness(true);
        let server = live_show(&harness).await;
        server.send(json!({ "t": "state", "state": {
            "phase": "ended", "endReason": "hold-limit", "liveSeconds": 400, "feeds": [], "legs": []
        }}));
        wait_for_phase(&harness.context.slot, CloudPhase::Off).await;
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.show, None);
        assert_eq!(status.end_reason.as_deref(), Some("hold-limit"));
        let legs = harness.legs.lock().unwrap();
        let (session, rows) = legs.last().expect("the rows were pushed");
        assert_eq!(session, "session-1");
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row.state == StreamTargetState::Stopped)
        );
        assert_eq!(rows[0].target_id, "youtube-main");
        assert_eq!(rows[1].target_id, "twitch-main");
        assert_eq!(
            rows[0].message.as_deref(),
            Some("Videorc Cloud ended the show: the hold ran past its limit.")
        );
    }

    // Plan 222 review L6: `show.kind` is closed to solo, talk and test in
    // the renderer's contract while the web's is an open string; a kind the
    // web adds later reads as absent, never as a failed app load.
    #[test]
    fn an_unknown_show_kind_reads_as_absent() {
        let runtime_with = |kind: &str| CloudShowRuntime {
            show: Some(ActiveShow {
                record: ShowRecord {
                    output_profile: None,
                    kind: kind.to_string(),
                    ..created().show
                },
                control: created().control,
                ingest: None,
                session_id: None,
                destinations: Vec::new(),
                handed_over: false,
                hold_image_png_base64: None,
                resuming: false,
            }),
            ..CloudShowRuntime::default()
        };
        for kind in ["solo", "talk", "test"] {
            assert_eq!(
                runtime_with(kind).status().show.unwrap().kind.as_deref(),
                Some(kind)
            );
        }
        for kind in ["panel", "", "SOLO"] {
            let status = runtime_with(kind).status();
            assert_eq!(status.show.as_ref().unwrap().kind, None, "{kind:?}");
            let json = serde_json::to_value(&status).unwrap();
            assert!(json["show"].get("kind").is_none(), "{json}");
        }
    }

    // --- Plan 234: web control (C2) ----------------------------------------------
    //
    // A managed show: the media runs on LiveKit Cloud, there is no node, and
    // the show's control is HTTPS on videorc.com (`cloud_control_web.rs`).
    // These replay the exchanges of `docs/cloud/managed-media-wire.md`
    // against the fake web above. No socket ever opens.

    /// LiveKit's RTMPS ingress as a managed create answers it.
    const LIVEKIT_INGEST: &str = "rtmps://videorc-abc123.rtmp.livekit.cloud/x";

    /// A managed create answer (wire section 1): web control, LiveKit's
    /// ingress as the ingest, `nodeId: "livekit"`, no socket and no token.
    fn created_managed() -> CreateShowResponse {
        serde_json::from_value(json!({
            "show": {
                "id": "sh_abc", "status": "ready", "kind": "solo", "nodeId": "livekit",
                "createdAt": "2026-11-13T20:00:00.000Z", "startedAt": null, "phaseSinceAt": null,
                "lastSeenAt": null, "endedAt": null, "endReason": null,
                "expiresAt": "2026-11-14T07:55:00.000Z", "holdMaxSeconds": 1800
            },
            "ingest": [{
                "orientation": "horizontal", "serverUrl": LIVEKIT_INGEST, "streamKey": INGEST_KEY
            }],
            "control": { "kind": "web", "url": "", "token": "" },
            "allowance": { "enabled": true, "secondsPerMonth": 36000, "secondsUsed": 1200 }
        }))
        .expect("a managed create answer parses")
    }

    /// What `GET current` lists for the managed show while it is open.
    fn managed_current(status: &str) -> CurrentShowResponse {
        let created = created_managed();
        CurrentShowResponse {
            on_air: None,
            show: Some(ShowRecord {
                output_profile: None,
                status: status.to_string(),
                ..created.show
            }),
            control: Some(created.control),
            ingest: Some(created.ingest),
        }
    }

    fn managed_outputs() -> Vec<ShowOutputSpec> {
        vec![ShowOutputSpec {
            orientation: StreamOutputOrientation::Horizontal,
            width: 1920,
            height: 1080,
            fps: 30,
            video_kbps: 6000,
            audio_kbps: 160,
        }]
    }

    /// A managed show's `state` (wire section 3): an egress runs while it
    /// has legs.
    fn managed_state(phase: &str, legs: Value) -> Value {
        let has_legs = legs.as_array().is_some_and(|legs| !legs.is_empty());
        json!({
            "phase": phase, "liveSeconds": 3,
            "feeds": [{ "orientation": "horizontal", "connected": phase == "live" }],
            "legs": legs, "destinationsSet": has_legs, "restarts": 0,
            "holdImageSet": false, "desktopConnected": true
        })
    }

    /// A managed show whose streaming egress ended by itself `restarts` times.
    fn managed_state_without_egress(restarts: u32) -> Value {
        let mut state = managed_state("live", json!([]));
        state["restarts"] = json!(restarts);
        state
    }

    fn web_error(status: u16, code: &str) -> CloudApiError {
        CloudApiError::Other {
            status,
            code: code.to_string(),
            message: String::new(),
        }
    }

    /// A real PNG, small: what a picked takeover screen comes to.
    fn tiny_png_base64() -> String {
        use base64::Engine as _;
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(8, 8, image::Rgba([13, 13, 15, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(png.into_inner())
    }

    /// Go Live through a managed show, up to both legs live: the create,
    /// the first state, the hand-over, then the page on air.
    async fn managed_live_show(harness: &Harness) {
        let web = &harness.context.web;
        *web.create.lock().unwrap() = Some(Ok(created_managed()));
        web.set_state(managed_state("starting", json!([])));
        let outcome = harness
            .context
            .prepare_session(
                "session-1",
                Some("bearer".to_string()),
                managed_outputs(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Cloud(_)));
        web.set_state(managed_state("live", live_legs()));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;
    }

    /// Wire section 1: `control.kind` picks the transport. No kind is the
    /// node socket, `web` is web control, and anything else is a transport
    /// this build does not know.
    #[test]
    fn the_create_answers_control_kind_picks_the_transport() {
        let managed = created_managed();
        assert_eq!(managed.control.transport_kind(), ControlKind::Web);
        assert_eq!(managed.control.url, "");
        assert_eq!(managed.show.node_id, "livekit");
        assert_eq!(created().control.transport_kind(), ControlKind::Node);
        let node: ShowControl =
            serde_json::from_value(json!({ "url": "wss://node.test/control", "token": TOKEN }))
                .unwrap();
        assert_eq!(node.kind, None);
        assert_eq!(node.transport_kind(), ControlKind::Node);
        let unknown: ShowControl =
            serde_json::from_value(json!({ "kind": "quic", "url": "", "token": TOKEN })).unwrap();
        assert_eq!(unknown.transport_kind(), ControlKind::Unknown);
        assert!(!format!("{unknown:?}").contains(TOKEN));
        // The managed `current` answer of section 2.1 parses, with its ingest.
        let current: CurrentShowResponse = serde_json::from_value(json!({
            "show": { "id": "sh_abc", "status": "hold", "kind": "solo", "nodeId": "livekit" },
            "control": { "kind": "web", "url": "", "token": "" },
            "ingest": [{ "orientation": "horizontal", "serverUrl": LIVEKIT_INGEST, "streamKey": INGEST_KEY }]
        }))
        .unwrap();
        assert_eq!(current.control.unwrap().transport_kind(), ControlKind::Web);
        assert_eq!(current.ingest.unwrap()[0].server_url, LIVEKIT_INGEST);
    }

    // The whole solo show over web control: create, the first state, the
    // hand-over as `PUT …/destinations`, the page on air, a hold and the
    // return, and Stop. The status is what a node show's would be.
    #[tokio::test(start_paused = true)]
    async fn a_managed_show_goes_live_over_web_control_holds_returns_and_stops() {
        let harness = harness(true);
        let web = harness.context.web.clone();
        *web.create.lock().unwrap() = Some(Ok(created_managed()));
        web.set_state(managed_state("starting", json!([])));
        let png = tiny_png_base64();

        // 1. The create answers `control.kind: "web"`. The first state is
        //    asked without `since` (the socket's welcome), then the
        //    destinations and the hold image go, each as its own request.
        let outcome = harness
            .context
            .prepare_session(
                "session-1",
                Some("bearer".to_string()),
                managed_outputs(),
                destinations(),
                Some(png.clone()),
            )
            .await
            .unwrap();
        let PrepareOutcome::Cloud(handover) = outcome else {
            panic!("expected a cloud hand-over");
        };
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(handover.ingest[0].server_url, LIVEKIT_INGEST);
        assert_eq!(handover.ingest[0].stream_key, INGEST_KEY);
        assert_eq!(
            harness.context.connector.connects.load(Ordering::SeqCst),
            0,
            "a managed show opens no socket"
        );
        {
            let managed = web.managed.lock().unwrap();
            assert_eq!(managed.polls[0].0, None, "the first state has no since");
            assert_eq!(managed.destinations.len(), 1);
            let body = &managed.destinations[0];
            // The frame's fields and nothing of the frame itself.
            assert_eq!(body["replace"], true, "the hand-over replaces (M3)");
            assert_eq!(body["destinations"][0]["id"], "youtube-main");
            assert_eq!(body["destinations"][0]["platform"], "youtube");
            assert_eq!(body["destinations"][0]["label"], "YouTube");
            assert_eq!(body["destinations"][0]["orientation"], "horizontal");
            assert_eq!(
                body["destinations"][0]["url"],
                format!("rtmps://a.rtmp.youtube.com/live2/{YOUTUBE_KEY}")
            );
            assert_eq!(body["destinations"][1]["id"], "twitch-main");
            for socket_only in ["t", "id", "kind"] {
                assert!(body.get(socket_only).is_none(), "{socket_only} in {body}");
            }
            assert_eq!(managed.hold_images, vec![png.clone()]);
        }
        {
            let status = lock(&harness.context.slot).status();
            assert_eq!(status.phase, CloudPhase::Connecting);
            assert_eq!(status.session_id.as_deref(), Some("session-1"));
            let show = status.show.as_ref().unwrap();
            assert_eq!(show.id, "sh_abc");
            assert_eq!(show.node_id, "livekit");
            assert!(!show.resumable);
            assert!(status.connected);
            assert_eq!(status.allowance.as_ref().unwrap().seconds_used, 1_200);
        }
        assert_eq!(
            *harness.remembered.lock().unwrap(),
            vec![Some("sh_abc".to_string())]
        );

        // 2. The page's first decoded frame: live, and the legs reach the
        //    session's leg model. A feed without a reading has no kbps.
        web.set_state(json!({
            "phase": "live", "liveSeconds": 3,
            "feeds": [{ "orientation": "horizontal", "connected": true }],
            "legs": [
                { "id": "youtube-main", "platform": "youtube", "label": "YouTube", "orientation": "horizontal",
                  "state": "live", "since": "2026-11-13T20:00:07.000Z" },
                { "id": "twitch-main", "platform": "twitch", "label": "Twitch", "orientation": "horizontal",
                  "state": "connecting" }
            ],
            "destinationsSet": true, "restarts": 0, "holdImageSet": true, "desktopConnected": true,
            "program": { "audioRmsDb": -23.5, "audioSilentSeconds": 0, "blackSeconds": 0 }
        }));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;
        {
            let legs = harness.legs.lock().unwrap();
            let (session, runtime) = legs.last().expect("legs reached the session");
            assert_eq!(session, "session-1");
            assert_eq!(runtime[0].target_id, "youtube-main");
            assert_eq!(runtime[0].state, StreamTargetState::Live);
            assert_eq!(runtime[1].state, StreamTargetState::Connecting);
        }
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.feeds[0].kbps, None);
        assert_eq!(status.live_seconds, Some(3));
        assert_eq!(status.program.unwrap().audio_silent_seconds, Some(0));
        assert_eq!(status.restart, None);
        // The watchdog reads the program block, as on a node show.
        assert!(
            lock(&harness.context.slot)
                .watchdog_signal("session-1")
                .is_some()
        );

        // 3. The feed drops: the page holds, the legs stay up.
        web.set_state(json!({
            "phase": "hold", "liveSeconds": 40,
            "hold": { "active": true, "since": "2026-11-13T20:20:34.000Z", "reason": "feed-lost", "remainingSeconds": 1741 },
            "feeds": [{ "orientation": "horizontal", "connected": false }],
            "legs": live_legs(),
            "destinationsSet": true, "restarts": 0, "holdImageSet": true, "desktopConnected": true,
            "program": { "audioRmsDb": -100.0, "audioSilentSeconds": 3, "blackSeconds": 0 }
        }));
        wait_for_phase(&harness.context.slot, CloudPhase::Hold).await;
        let status = lock(&harness.context.slot).status();
        let hold = status.hold.as_ref().unwrap();
        assert_eq!(hold.remaining_seconds, Some(1741));
        assert_eq!(hold.reason.as_deref(), Some("feed-lost"));
        assert!(!status.direct_fallback_available);

        // 4. The feed is back: the page fades back and says live.
        web.set_state(managed_state("live", live_legs()));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;
        assert_eq!(lock(&harness.context.slot).status().hold, None);
        // Every poll after the first names the last `rev` it saw.
        let polls = web.polls();
        assert!(polls.len() >= 4, "{polls:?}");
        let revs: Vec<u64> = polls[1..].iter().map(|(since, _)| since.unwrap()).collect();
        assert!(revs.windows(2).all(|pair| pair[0] <= pair[1]), "{revs:?}");
        // Nothing but the hand-over sent destinations.
        assert_eq!(web.destination_bodies().len(), 1);

        // 5. Stop: `POST …/end`, once, and Off. There is no `show.end`.
        harness
            .context
            .on_session_stopped("session-1", Some("bearer".to_string()))
            .await;
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Off);
        assert_eq!(status.show, None);
        assert_eq!(status.end_reason.as_deref(), Some("ended-by-host"));
        assert_eq!(*web.end_calls.lock().unwrap(), vec!["sh_abc".to_string()]);
        assert_eq!(
            *harness.remembered.lock().unwrap(),
            vec![Some("sh_abc".to_string()), None]
        );
        let phases: Vec<CloudPhase> = harness
            .emitted
            .lock()
            .unwrap()
            .iter()
            .map(|status| status.phase)
            .collect();
        for phase in [
            CloudPhase::Connecting,
            CloudPhase::Live,
            CloudPhase::Hold,
            CloudPhase::Ending,
        ] {
            assert!(phases.contains(&phase), "{phase:?} in {phases:?}");
        }
        assert_eq!(phases.last(), Some(&CloudPhase::Off));
        // The poll stopped with the show.
        tokio::time::sleep(Duration::from_secs(1)).await;
        let polled = web.polls().len();
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(web.polls().len(), polled);
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
    }

    // Wire section 15: one of several destinations dies. Its leg reads
    // `failed` with the web's fixed message, and the watchdog's Reconnect is
    // `PUT …/destinations` with that one id and no `replace`.
    #[tokio::test(start_paused = true)]
    async fn a_failed_leg_on_a_managed_show_is_reconnected_with_that_one_destination() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let web = harness.context.web.clone();
        web.set_state(managed_state(
            "live",
            json!([
                { "id": "youtube-main", "platform": "youtube", "label": "YouTube", "orientation": "horizontal", "state": "live" },
                { "id": "twitch-main", "platform": "twitch", "label": "Twitch", "orientation": "horizontal",
                  "state": "failed", "error": "Could not connect to the platform." }
            ]),
        ));
        wait_until(|| {
            harness
                .legs
                .lock()
                .unwrap()
                .last()
                .is_some_and(|(_, rows)| {
                    rows.iter()
                        .any(|row| row.state == StreamTargetState::Failed)
                })
        })
        .await;
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Live);
        assert_eq!(status.legs[0].state, StreamTargetState::Live);
        assert_eq!(status.legs[1].state, StreamTargetState::Failed);
        assert_eq!(
            status.legs[1].message.as_deref(),
            Some("Could not connect to the platform.")
        );
        // Nothing went by itself: a failed leg waits for the host.
        assert_eq!(web.destination_bodies().len(), 1);

        harness
            .context
            .reconnect_destination("twitch-main")
            .await
            .unwrap();
        let bodies = web.destination_bodies();
        assert_eq!(bodies.len(), 2);
        let reconnect = &bodies[1];
        assert_eq!(reconnect["destinations"].as_array().unwrap().len(), 1);
        assert_eq!(reconnect["destinations"][0]["id"], "twitch-main");
        assert_eq!(
            reconnect["destinations"][0]["url"],
            format!("rtmp://live.twitch.tv/app/{TWITCH_KEY}")
        );
        assert!(
            reconnect.get("replace").is_none(),
            "a reconnect never replaces: the other legs keep running"
        );
        // A target this show never had sends nothing.
        assert!(harness.context.reconnect_destination("nope").await.is_err());
        assert_eq!(web.destination_bodies().len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_m3_failed_talk_preparation_never_claims_the_host() {
        for camera_busy in [true, false] {
            let harness = harness(true);
            hold_unconnected_for_review(&harness, true);
            harness
                .context
                .web
                .set_state(managed_talk_state(json!([]), true, 1));
            harness.camera_busy.store(camera_busy, Ordering::SeqCst);
            if !camera_busy {
                harness
                    .context
                    .web
                    .fail_polls([CloudApiError::Unauthorized]);
            }
            assert!(
                harness
                    .context
                    .resume_room(Some("bearer".into()))
                    .await
                    .is_err()
            );
            assert!(harness.context.web.on_air_calls.lock().unwrap().is_empty());
            assert!(lock(&harness.context.slot).talk.is_none());
            assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_m4_connected_host_reclaims_after_an_unjoined_phone_claim() {
        use crate::cloud_talk::{CloudRoomClientState, RoomClientReportParams};
        for action in ["hand-off", "resume", "automatic"] {
            let harness = harness(true);
            managed_room(&harness).await;
            harness.context.report_client(RoomClientReportParams {
                state: CloudRoomClientState::Connected,
                detail: None,
            });
            let mut state = managed_talk_state(json!([]), true, 1);
            state["onAir"] = json!({"deviceId":"BBBBBBBBBBBBBBBBBBBBBB","kind":"phone","source":"host","waiting":false});
            harness.context.web.set_state(state);
            wait_until(|| {
                lock(&harness.context.slot)
                    .status()
                    .on_air
                    .is_some_and(|air| !air.this_device)
            })
            .await;
            match action {
                "hand-off" => {
                    harness
                        .context
                        .hand_off(Some("bearer".into()))
                        .await
                        .unwrap();
                }
                "resume" => {
                    harness
                        .context
                        .resume_room(Some("bearer".into()))
                        .await
                        .unwrap();
                }
                _ => {
                    tokio::time::sleep(Duration::from_secs(6)).await;
                }
            }
            assert_eq!(
                harness.context.web.on_air_calls.lock().unwrap().as_slice(),
                &[("host".into(), "go".into())]
            );
            tokio::time::sleep(Duration::from_secs(10)).await;
            assert_eq!(harness.context.web.on_air_calls.lock().unwrap().len(), 1);
            assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_m5_a_completed_local_hand_off_answers_success_even_without_web_confirmation() {
        for error in [
            None,
            Some(CloudApiError::Unauthorized),
            Some(web_error(404, "not-found")),
            Some(web_error(503, "cloud-media-unavailable")),
        ] {
            let harness = harness(true);
            managed_live_show(&harness).await;
            let confirmed = error.is_none();
            if let Some(error) = error {
                harness
                    .context
                    .web
                    .hand_off_errors
                    .lock()
                    .unwrap()
                    .push_back(error);
            }
            let answer = harness
                .context
                .hand_off(Some("bearer".into()))
                .await
                .unwrap();
            assert_eq!(
                serde_json::to_value(answer).unwrap(),
                json!({"ok":true,"confirmed":confirmed})
            );
            assert!(lock(&harness.context.slot).status().show.unwrap().resumable);
            assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_m6_go_live_never_claims_a_show_live_elsewhere() {
        let harness = harness(true);
        hold_unconnected_for_review(&harness, false);
        lock(&harness.context.slot).runner = Some(serde_json::from_value(json!({"onAir":{"deviceId":"BBBBBBBBBBBBBBBBBBBBBB","name":"Private phone","kind":"phone","source":"camera","waiting":false}})).unwrap());
        let Err(error) = harness
            .context
            .prepare_session(
                "new-live",
                Some("bearer".into()),
                managed_outputs(),
                destinations(),
                None,
            )
            .await
        else {
            panic!("Go Live must refuse without returning a handover");
        };
        assert_eq!(
            continuation_error_code(&error),
            Some("cloud-show-live-elsewhere")
        );
        assert_eq!(
            error.to_string(),
            "Your show is live on another device. Use Continue here, or end it first."
        );
        assert!(harness.context.web.on_air_calls.lock().unwrap().is_empty());
        assert!(harness.context.web.destination_bodies().is_empty());
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_m6_failed_handover_never_ends_an_adopted_show() {
        let harness = harness(true);
        hold_unconnected_for_review(&harness, false);
        harness
            .context
            .web
            .set_state(managed_state("live", live_legs()));
        harness
            .context
            .web
            .managed
            .lock()
            .unwrap()
            .destinations_answers
            .push_back(Err(DestinationsFailure {
                error: web_error(422, "invalid-destinations"),
                refused: Vec::new(),
            }));
        assert!(
            harness
                .context
                .resume_into_session("new-live", "bearer", "sh_abc", Some(destinations()), None)
                .await
                .is_err()
        );
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
        assert!(lock(&harness.context.slot).status().show.unwrap().resumable);
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_m6_talk_go_live_also_refuses_a_show_live_elsewhere() {
        let harness = harness(true);
        managed_room(&harness).await;
        let mut state = managed_talk_state(live_legs(), true, 1);
        state["onAir"] = json!({"deviceId":"BBBBBBBBBBBBBBBBBBBBBB","kind":"phone","source":"host","waiting":false});
        harness.context.web.set_state(state);
        wait_until(|| {
            lock(&harness.context.slot)
                .status()
                .on_air
                .is_some_and(|air| !air.this_device)
        })
        .await;
        let Err(error) = harness
            .context
            .talk_go_live(Some("bearer".into()), destinations(), Vec::new())
            .await
        else {
            panic!("Go Live must refuse elsewhere");
        };
        assert_eq!(
            continuation_error_code(&error),
            Some("cloud-show-live-elsewhere")
        );
        assert!(harness.context.web.destination_bodies().is_empty());
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_m7_unfed_keyless_computers_poll_as_idle() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        assert!(
            harness
                .context
                .web
                .poll_idle
                .lock()
                .unwrap()
                .iter()
                .all(|idle| !idle)
        );
        harness
            .context
            .stop_for_continuation("sh_abc", CloudStoppedBy::HandOff)
            .await
            .unwrap();
        harness
            .context
            .web
            .set_state(managed_state("live", live_legs()));
        tokio::time::sleep(Duration::from_secs(28)).await;
        assert_eq!(
            harness.context.web.poll_idle.lock().unwrap().last(),
            Some(&true)
        );
        harness
            .context
            .resume_session("resumed", Some("bearer".into()), None)
            .await
            .unwrap();
        harness
            .context
            .finish_resume("bearer", "resumed")
            .await
            .unwrap();
        harness
            .context
            .web
            .set_state(managed_state("live", live_legs()));
        tokio::time::sleep(Duration::from_secs(28)).await;
        assert_eq!(
            harness.context.web.poll_idle.lock().unwrap().last(),
            Some(&false)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_l1_go_uses_the_full_budget_without_a_feed_webhook() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        {
            let mut runtime = lock(&harness.context.slot);
            runtime.pending_feed_go = true;
            runtime.claiming_air = true;
        }
        harness.context.web.go_ready.store(true, Ordering::SeqCst);
        harness
            .context
            .web
            .go_errors
            .lock()
            .unwrap()
            .extend((0..39).map(|i| {
                web_error(
                    if i % 2 == 0 { 503 } else { 409 },
                    if i % 2 == 0 {
                        "cloud-media-unavailable"
                    } else {
                        "cloud-source-not-ready"
                    },
                )
            }));
        let mut state = managed_state("live", live_legs());
        state["feeds"][0]["connected"] = json!(false);
        harness.context.web.set_state(state);
        let started = tokio::time::Instant::now();
        harness
            .context
            .finish_resume("bearer", "session-1")
            .await
            .unwrap();
        assert!(started.elapsed() >= Duration::from_secs(39));
        assert!(started.elapsed() < Duration::from_secs(40));
        assert_eq!(
            harness
                .context
                .web
                .on_air_calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, step)| step == "go")
                .count(),
            40
        );
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
    }
    #[tokio::test(start_paused = true)]
    async fn r2_a_l1_an_unready_feed_gets_the_entire_forty_second_budget() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        {
            let mut runtime = lock(&harness.context.slot);
            runtime.pending_feed_go = true;
            runtime.claiming_air = true;
        }
        let mut state = managed_state("live", live_legs());
        state["feeds"][0]["connected"] = json!(false);
        harness.context.web.set_state(state);
        let started = tokio::time::Instant::now();
        let error = harness
            .context
            .finish_resume("bearer", "session-1")
            .await
            .unwrap_err();
        assert_eq!(
            continuation_error_code(&error),
            Some("cloud-source-not-ready")
        );
        assert_eq!(started.elapsed(), Duration::from_secs(40));
        assert_eq!(harness.context.web.on_air_calls.lock().unwrap().len(), 40);
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_l2_adopt_accepts_this_device_or_waiting_and_refuses_elsewhere() {
        for (own, waiting, allowed) in [
            (true, false, true),
            (false, true, true),
            (false, false, false),
        ] {
            let harness = harness(true);
            let mut current = held_current(&created_managed());
            let id = if own {
                lock(&harness.context.slot).device.id.clone()
            } else {
                "BBBBBBBBBBBBBBBBBBBBBB".into()
            };
            current.on_air = Some(CloudOnAirWire {
                device_id: Some(id),
                waiting,
                kind: Some(CloudDeviceKind::Computer),
                source: Some(CloudAirSource::Feed),
                ..Default::default()
            });
            harness
                .context
                .web
                .current
                .lock()
                .unwrap()
                .push_back(Ok(current));
            harness
                .context
                .web
                .set_state(managed_state("live", live_legs()));
            let answer = harness
                .context
                .adopt_live_show("new-live", "bearer", None, destinations(), None)
                .await;
            assert_eq!(answer.is_ok(), allowed);
            if !allowed {
                let error = answer.err().expect("elsewhere is refused");
                assert_eq!(
                    continuation_error_code(&error),
                    Some("cloud-show-live-elsewhere")
                );
                assert!(!error.to_string().contains("End it"));
            }
            assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_l3_reholding_the_same_show_keeps_the_stop_marker() {
        let harness = harness(true);
        hold_unconnected_for_review(&harness, false);
        lock(&harness.context.slot).stopped_by = Some(CloudStoppedBy::HandOff);
        harness
            .context
            .web
            .set_state(managed_state("live", live_legs()));
        harness
            .context
            .hold_current_show("bearer", held_current(&created_managed()), 0)
            .await
            .unwrap();
        assert_eq!(
            lock(&harness.context.slot).stopped_by,
            Some(CloudStoppedBy::HandOff)
        );
        harness
            .context
            .finish_resume("bearer", "local-recording")
            .await
            .unwrap();
        assert_eq!(
            lock(&harness.context.slot).stopped_by,
            Some(CloudStoppedBy::HandOff)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_l4_a_concurrent_stop_during_hand_off_never_ends_the_show() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let (entered, started) = oneshot::channel();
        let (release, held) = oneshot::channel();
        *harness.context.web.hand_off_gate.lock().unwrap() = Some((entered, held));
        let context = harness.context.clone();
        let hand_off = tokio::spawn(async move { context.hand_off(Some("bearer".into())).await });
        started.await.unwrap();
        harness
            .context
            .on_session_stopped("session-1", Some("bearer".into()))
            .await;
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
        release.send(()).unwrap();
        hand_off.await.unwrap().unwrap();
        assert!(lock(&harness.context.slot).status().show.unwrap().resumable);
    }

    #[test]
    fn r2_a_l5_unknown_air_enums_do_not_break_state_or_status() {
        let runtime = CloudShowRuntime { runner: Some(serde_json::from_value(json!({"onAir":{"deviceId":"BBBBBBBBBBBBBBBBBBBBBB","kind":"future-device","source":"future-source","waiting":false}})).unwrap()), ..CloudShowRuntime::default() };
        let air = runtime.status().on_air.unwrap();
        assert_eq!(air.kind, CloudDeviceKind::Computer);
        assert_eq!(air.source, CloudAirSource::Feed);
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_l5_missing_persisted_identity_uses_legacy_create() {
        let harness = harness(true);
        lock(&harness.context.slot).device.id.clear();
        managed_live_show(&harness).await;
        assert_eq!(
            harness
                .context
                .web
                .create_has_device
                .lock()
                .unwrap()
                .as_slice(),
            &[false]
        );
    }
    #[test]
    fn r2_a_l5_loading_identity_defers_the_computer_name_lookup() {
        let database = crate::storage::Database::open_in_memory_for_tests();
        let device = load_device(&database);
        assert!(device.name == "This computer");
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_l6_talk_hand_off_stops_a_local_recording_normally() {
        let mut harness = harness(true);
        managed_room(&harness).await;
        let stops = Arc::new(AtomicUsize::new(0));
        let observed = stops.clone();
        harness.context.hooks.stop = Arc::new(move || {
            observed.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        });
        harness
            .context
            .hand_off(Some("bearer".into()))
            .await
            .unwrap();
        assert_eq!(stops.load(Ordering::SeqCst), 1);
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
        assert!(lock(&harness.context.slot).status().show.unwrap().resumable);
    }
    #[tokio::test(start_paused = true)]
    async fn r2_a_l6_an_already_ended_session_is_a_successful_continuation_stop() {
        let mut harness = harness(true);
        managed_live_show(&harness).await;
        harness.context.hooks.stop =
            Arc::new(|| Box::pin(async { Err(CloudStopFailure::NoActiveSession) }));
        harness
            .context
            .hand_off(Some("bearer".into()))
            .await
            .unwrap();
        assert!(lock(&harness.context.slot).status().show.unwrap().resumable);
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_l6_a_refused_local_stop_retains_the_room_and_clears_the_pending_intent() {
        let mut harness = harness(true);
        managed_room(&harness).await;
        harness.context.hooks.stop =
            Arc::new(|| Box::pin(async { Err(CloudStopFailure::Failed("still sending".into())) }));
        assert!(
            harness
                .context
                .hand_off(Some("bearer".into()))
                .await
                .is_err()
        );
        let status = lock(&harness.context.slot).status();
        assert!(status.room.is_some());
        assert_eq!(status.stopped_by, None);
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_l3_a_metadata_reclaim_cannot_clear_a_continuation_stop() {
        let harness = harness(true);
        managed_room(&harness).await;
        lock(&harness.context.slot).stopped_by = Some(CloudStoppedBy::HandOff);
        harness
            .context
            .claim_talk_host(
                "bearer",
                "sh_abc",
                Some(tokio::time::Instant::now() + Duration::from_secs(20)),
            )
            .await
            .unwrap();
        assert_eq!(
            lock(&harness.context.slot).stopped_by,
            Some(CloudStoppedBy::HandOff)
        );
    }

    fn hold_unconnected_for_review(harness: &Harness, talk: bool) {
        let created = if talk {
            created_managed_talk()
        } else {
            created_managed()
        };
        lock(&harness.context.slot).show = Some(ActiveShow {
            record: created.show,
            control: created.control,
            ingest: Some(created.ingest),
            session_id: None,
            destinations: Vec::new(),
            handed_over: false,
            hold_image_png_base64: None,
            resuming: false,
        });
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_m1_failed_prepare_hello_does_not_poison_a_local_start() {
        for error in [
            CloudApiError::Unauthorized,
            web_error(503, "cloud-media-unavailable"),
        ] {
            let harness = harness(true);
            hold_unconnected_for_review(&harness, false);
            let mut state = managed_state("live", live_legs());
            state["onAir"] = json!({"deviceId":"BBBBBBBBBBBBBBBBBBBBBB","source":"camera","kind":"phone","waiting":false});
            harness.context.web.set_state(state);
            harness.context.web.fail_polls([error.clone(), error]);
            assert!(
                harness
                    .context
                    .resume_session("resume", Some("bearer".into()), None)
                    .await
                    .is_err()
            );
            assert!(!lock(&harness.context.slot).pending_feed_go);
            assert!(!lock(&harness.context.slot).claiming_air);
            // The post-start hook for an unrelated, successful local recording.
            assert!(
                harness
                    .context
                    .finish_resume("bearer", "local-recording")
                    .await
                    .is_ok()
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_m1_an_unrelated_start_cannot_finish_another_sessions_claim() {
        let harness = harness(true);
        hold_unconnected_for_review(&harness, false);
        {
            let mut runtime = lock(&harness.context.slot);
            runtime.show.as_mut().unwrap().session_id = Some("resume".into());
            runtime.pending_feed_go = true;
            runtime.claiming_air = true;
        }
        harness
            .context
            .finish_resume("bearer", "local-recording")
            .await
            .unwrap();
        assert!(lock(&harness.context.slot).pending_feed_go);
        assert!(harness.context.web.on_air_calls.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn r2_a_m1_cancelled_hello_releases_the_prepare_claim() {
        let harness = harness(true);
        hold_unconnected_for_review(&harness, false);
        harness
            .context
            .web
            .set_state(managed_state("live", live_legs()));
        harness
            .context
            .web
            .first_state_delay_ms
            .store(60_000, Ordering::SeqCst);
        assert!(
            tokio::time::timeout(
                Duration::from_secs(1),
                harness
                    .context
                    .resume_session("resume", Some("bearer".into()), None)
            )
            .await
            .is_err()
        );
        assert!(!lock(&harness.context.slot).claiming_air);
        assert!(!lock(&harness.context.slot).pending_feed_go);
    }

    #[tokio::test(start_paused = true)]
    async fn cloud_hand_off_keeps_the_show_even_when_the_post_fails() {
        for fail in [false, true] {
            let mut harness = harness(true);
            let slot = harness.context.slot.clone();
            let emitted = harness.emitted.clone();
            harness.context.hooks.stop = Arc::new(move || {
                let slot = slot.clone();
                let emitted = emitted.clone();
                Box::pin(async move {
                    assert_eq!(lock(&slot).stopped_by, Some(CloudStoppedBy::HandOff));
                    assert_eq!(
                        emitted.lock().unwrap().last().unwrap().stopped_by,
                        Some(CloudStoppedBy::HandOff)
                    );
                    Ok(())
                })
            });
            managed_live_show(&harness).await;
            harness
                .context
                .web
                .hand_off_fails
                .store(fail, Ordering::SeqCst);
            let result = harness.context.hand_off(Some("bearer".into())).await;
            assert_eq!(result.unwrap().confirmed, !fail);
            harness
                .context
                .on_session_stopped("session-1", Some("bearer".into()))
                .await;
            assert_eq!(harness.context.web.hand_off_calls.load(Ordering::SeqCst), 1);
            assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
            let runtime = lock(&harness.context.slot);
            assert_eq!(runtime.status().stopped_by, Some(CloudStoppedBy::HandOff));
            assert!(runtime.status().show.unwrap().resumable);
            assert!(runtime.remembered_show().is_some());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn cloud_hand_off_leaves_the_talk_room_open() {
        let harness = harness(true);
        managed_room(&harness).await;
        harness
            .context
            .hand_off(Some("bearer".into()))
            .await
            .unwrap();
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
        let status = lock(&harness.context.slot).status();
        assert!(status.room.is_none());
        let show = status.show.unwrap();
        assert!(show.resumable);
        assert_eq!(show.kind.as_deref(), Some("talk"));
    }

    #[tokio::test(start_paused = true)]
    async fn cloud_taken_over_stops_solo_but_talk_waits_for_a_duplicate_host() {
        for talk in [false, true] {
            let harness = harness(true);
            if talk {
                managed_room(&harness).await;
            } else {
                managed_live_show(&harness).await;
            }
            note_feed_leg(&harness.context.slot, "session-1", true);
            let mut state = if talk {
                managed_talk_state(json!([]), true, 1)
            } else {
                managed_state("live", json!([]))
            };
            state["onAir"] = json!({"deviceId":"BBBBBBBBBBBBBBBBBBBBBB","name":"iPhone","kind":"phone","source":if talk {"host"} else {"camera"},"since":"now","waiting":false});
            harness.context.web.set_state(state);
            if talk {
                wait_until(|| {
                    lock(&harness.context.slot)
                        .status()
                        .on_air
                        .is_some_and(|air| !air.this_device)
                })
                .await;
                // host/go only announces intent. A failed phone join must
                // leave this desktop's host connection and room intact.
                tokio::time::sleep(Duration::from_secs(4)).await;
                let status = lock(&harness.context.slot).status();
                assert!(status.room.is_some());
                assert_eq!(status.stopped_by, None);
                assert!(!status.show.unwrap().resumable);
                harness
                    .context
                    .report_client(crate::cloud_talk::RoomClientReportParams {
                        state: crate::cloud_talk::CloudRoomClientState::Disconnected,
                        detail: Some(crate::cloud_talk::TAKEN_OVER_DETAIL.into()),
                    });
            }
            wait_until(|| {
                lock(&harness.context.slot).status().stopped_by == Some(CloudStoppedBy::TakenOver)
            })
            .await;
            wait_until(|| {
                lock(&harness.context.slot)
                    .status()
                    .show
                    .is_some_and(|show| show.resumable)
            })
            .await;
            harness
                .context
                .on_session_stopped("session-1", Some("bearer".into()))
                .await;
            assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
            assert_eq!(harness.context.web.hand_off_calls.load(Ordering::SeqCst), 0);
            assert!(lock(&harness.context.slot).failed.is_none());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn cloud_continue_prepares_then_retries_go_until_the_web_accepts_the_feed() {
        for camera in [false, true] {
            let harness = harness(true);
            managed_live_show(&harness).await;
            harness
                .context
                .stop_for_continuation("sh_abc", CloudStoppedBy::HandOff)
                .await
                .unwrap();
            let mut state = managed_state("starting", live_legs());
            state["onAir"] = json!({"deviceId":"BBBBBBBBBBBBBBBBBBBBBB","name":"iPhone","kind":"phone","source":if camera {"camera"} else {"feed"},"waiting":false,"since":"now"});
            harness.context.web.set_state(state);
            let mut current = held_current(&created_managed());
            current.ingest = Some(created_managed().ingest);
            current.ingest.as_mut().unwrap()[0].stream_key = "stale-current-ingress".into();
            harness
                .context
                .web
                .current
                .lock()
                .unwrap()
                .push_back(Ok(current));
            let handover = harness
                .context
                .resume_session("session-2", Some("bearer".into()), None)
                .await
                .unwrap();
            assert_eq!(handover.ingest, created_managed().ingest);
            assert_eq!(
                harness.context.web.on_air_calls.lock().unwrap().as_slice(),
                &[("feed".into(), "prepare".into())]
            );
            if camera {
                let context = harness.context.clone();
                let go =
                    tokio::spawn(async move { context.finish_resume("bearer", "session-2").await });
                tokio::time::sleep(Duration::from_secs(1)).await;
                assert!(harness.context.web.on_air_calls.lock().unwrap().len() >= 2);
                let mut state = harness.context.web.managed.lock().unwrap().state.clone();
                state["feeds"][0]["connected"] = json!(true);
                harness.context.web.set_state(state);
                go.await.unwrap().unwrap();
                assert_eq!(
                    harness
                        .context
                        .web
                        .on_air_calls
                        .lock()
                        .unwrap()
                        .last()
                        .unwrap()
                        .1,
                    "go"
                );
            } else {
                harness
                    .context
                    .finish_resume("bearer", "session-2")
                    .await
                    .unwrap();
                assert_eq!(harness.context.web.on_air_calls.lock().unwrap().len(), 1);
            }
            assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn cloud_continue_failure_leaves_the_show_resumable() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        lock(&harness.context.slot).pending_feed_go = true;
        lock(&harness.context.slot).claiming_air = true;
        let mut state = managed_state("starting", live_legs());
        state["onAir"] = json!({"deviceId":"BBBBBBBBBBBBBBBBBBBBBB","name":"iPhone","kind":"phone","source":"camera","waiting":false,"since":"now"});
        harness.context.web.set_state(state);
        let result = harness.context.finish_resume("bearer", "session-1").await;
        assert_eq!(
            continuation_error_code(&result.unwrap_err()),
            Some("cloud-source-not-ready")
        );
        assert!(lock(&harness.context.slot).status().show.unwrap().resumable);
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn cloud_discovery_checks_every_minute_and_focus_at_most_every_ten_seconds() {
        let harness = harness(true);
        for _ in 0..5 {
            harness
                .context
                .web
                .current
                .lock()
                .unwrap()
                .push_back(Ok(CurrentShowResponse::default()));
        }
        harness
            .context
            .check_current_show("bearer", false)
            .await
            .unwrap();
        harness
            .context
            .check_current_show("bearer", true)
            .await
            .unwrap();
        assert_eq!(harness.context.web.current_calls.load(Ordering::SeqCst), 1);
        tokio::time::sleep(Duration::from_secs(10)).await;
        harness
            .context
            .check_current_show("bearer", true)
            .await
            .unwrap();
        assert_eq!(harness.context.web.current_calls.load(Ordering::SeqCst), 2);
        tokio::time::sleep(Duration::from_secs(59)).await;
        harness
            .context
            .check_current_show("bearer", false)
            .await
            .unwrap();
        assert_eq!(harness.context.web.current_calls.load(Ordering::SeqCst), 2);
        tokio::time::sleep(Duration::from_secs(1)).await;
        harness
            .context
            .check_current_show("bearer", false)
            .await
            .unwrap();
        assert_eq!(harness.context.web.current_calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn cloud_resume_candidates_use_live_leg_ids_and_refuse_changed_keys() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let mut candidate = destinations()[0].clone();
        candidate.id = "a-different-computers-target".into();
        harness.context.set_reconnect_candidates(vec![candidate]);
        let before = harness.context.web.destination_bodies().len();
        harness
            .context
            .reconnect_destination("youtube-main")
            .await
            .unwrap();
        let bodies = harness.context.web.destination_bodies();
        assert_eq!(bodies.len(), before + 1);
        assert_eq!(
            bodies.last().unwrap()["destinations"][0]["id"],
            "youtube-main"
        );
        assert!(bodies.last().unwrap().get("replace").is_none());
        harness
            .context
            .web
            .managed
            .lock()
            .unwrap()
            .destinations_answers
            .push_back(Err(DestinationsFailure {
                error: web_error(422, "cloud-destinations-refused"),
                refused: vec![crate::cloud_control_web::RefusedDestination {
                    id: "youtube-main".into(),
                    code: "destination-changed".into(),
                }],
            }));
        let error = harness
            .context
            .reconnect_destination("youtube-main")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("does not match"));
    }

    #[test]
    fn cloud_chat_uses_the_live_broadcast_and_candidate_matching_is_unambiguous() {
        let harness = harness(true);
        let mut settings = crate::streaming::StreamingSettings {
            targets: crate::streaming::default_stream_targets(),
            enabled: true,
            mode: crate::streaming::StreamMode::Single,
            selected_target_id: None,
            default_output_preset: crate::protocol::VideoPreset::Tutorial1080p30,
            default_bitrate_kbps: 6000,
            enabled_target_ids: Vec::new(),
        };
        let target = settings
            .targets
            .iter_mut()
            .find(|t| t.platform == StreamPlatform::Youtube)
            .unwrap();
        target.enabled = true;
        target.platform_broadcast_id = Some("stale".into());
        let mut leg: RunnerLeg = serde_json::from_value(live_legs()[0].clone()).unwrap();
        leg.broadcast_id = Some("live_123".into());
        lock(&harness.context.slot).runner = Some(RunnerState {
            legs: vec![leg.clone()],
            ..RunnerState::default()
        });
        harness.context.resume_chat_settings(&mut settings);
        assert_eq!(
            settings
                .targets
                .iter()
                .find(|t| t.platform == StreamPlatform::Youtube)
                .unwrap()
                .platform_broadcast_id
                .as_deref(),
            Some("live_123")
        );
        let candidates = vec![destinations()[0].clone(), destinations()[0].clone()];
        assert!(reconnect_candidates(&[leg], &candidates).is_empty());
    }

    // Wire section 8.4: a show's only stream dies and LiveKit reports
    // nothing. The web flags the leg `resend`, and the desktop, which holds
    // the address, sends that one destination again by itself: without
    // `replace`, and at most once per leg in 30 s.
    #[tokio::test(start_paused = true)]
    async fn a_leg_that_asks_for_its_address_gets_it_again_once_in_thirty_seconds() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let web = harness.context.web.clone();
        let asking = |live_seconds: u64| {
            let mut state = managed_state(
                "live",
                json!([
                    { "id": "youtube-main", "platform": "youtube", "label": "YouTube", "orientation": "horizontal",
                      "state": "reconnecting", "resend": true },
                    { "id": "twitch-main", "platform": "twitch", "label": "Twitch", "orientation": "horizontal", "state": "live" },
                    // A leg this computer holds no address for: the web's to give up on.
                    { "id": "kick-main", "platform": "kick", "label": "Kick", "orientation": "horizontal",
                      "state": "reconnecting", "resend": true }
                ]),
            );
            state["liveSeconds"] = json!(live_seconds);
            state
        };
        web.set_state(asking(10));
        wait_until(|| web.destination_bodies().len() == 2).await;
        let resend = &web.destination_bodies()[1];
        assert_eq!(resend["destinations"].as_array().unwrap().len(), 1);
        assert_eq!(resend["destinations"][0]["id"], "youtube-main");
        assert_eq!(
            resend["destinations"][0]["url"],
            format!("rtmps://a.rtmp.youtube.com/live2/{YOUTUBE_KEY}")
        );
        assert!(resend.get("replace").is_none());
        // The leg shows as reconnecting; `resend` never reaches the status.
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.legs[0].state, StreamTargetState::Reconnecting);
        assert!(!serde_json::to_string(&status).unwrap().contains("resend"));

        // Still asking a moment later, in a new state: not again yet.
        tokio::time::sleep(Duration::from_secs(10)).await;
        web.set_state(asking(20));
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(web.destination_bodies().len(), 2);

        // Thirty seconds after the first, it goes again, once.
        tokio::time::sleep(Duration::from_secs(16)).await;
        web.set_state(asking(41));
        wait_until(|| web.destination_bodies().len() == 3).await;
        assert_eq!(
            web.destination_bodies()[2]["destinations"][0]["id"],
            "youtube-main"
        );
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(web.destination_bodies().len(), 3);
    }

    // Wire section 15: the egress dies. The state shows no legs,
    // `destinationsSet: false` and `restarts` up by one, and the desktop
    // sends the whole list again without `replace`, as it does after a
    // runner restart. The host reads "Videorc Cloud restarted your show".
    #[tokio::test(start_paused = true)]
    async fn a_managed_show_whose_egress_died_gets_the_whole_list_again() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let web = harness.context.web.clone();

        web.set_state(managed_state_without_egress(1));
        wait_until(|| web.destination_bodies().len() == 2).await;
        let again = &web.destination_bodies()[1];
        assert_eq!(again["destinations"].as_array().unwrap().len(), 2);
        assert_eq!(again["destinations"][0]["id"], "youtube-main");
        assert_eq!(again["destinations"][1]["id"], "twitch-main");
        assert!(again.get("replace").is_none(), "the upsert, never replace");
        let restart = lock(&harness.context.slot).status().restart.unwrap();
        assert!(restart.destinations_resent);
        {
            let legs = harness.legs.lock().unwrap();
            let (_, rows) = legs.last().unwrap();
            assert_eq!(rows.len(), 2);
            for row in rows {
                assert_eq!(row.state, StreamTargetState::Reconnecting);
                assert_eq!(
                    row.message.as_deref(),
                    Some("Videorc Cloud restarted your show.")
                );
            }
        }
        // The same state again (a poll's wait ran out) sends nothing more.
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(web.destination_bodies().len(), 2);

        // The new egress starts: the legs are back, and nothing is sent.
        let mut back = managed_state("live", live_legs());
        back["restarts"] = json!(1);
        web.set_state(back);
        wait_until(|| {
            let legs = lock(&harness.context.slot).status().legs;
            legs.len() == 2 && legs.iter().all(|leg| leg.state == StreamTargetState::Live)
        })
        .await;
        assert_eq!(web.destination_bodies().len(), 2);

        // It dies again: the list goes again.
        web.set_state(managed_state_without_egress(2));
        wait_until(|| web.destination_bodies().len() == 3).await;
        let mut back = managed_state("live", live_legs());
        back["restarts"] = json!(2);
        web.set_state(back);
        wait_until(|| {
            let legs = lock(&harness.context.slot).status().legs;
            legs.len() == 2 && legs.iter().all(|leg| leg.state == StreamTargetState::Live)
        })
        .await;
        assert!(
            lock(&harness.context.slot)
                .status()
                .restart
                .is_some_and(|restart| restart.destinations_resent)
        );

        // A third time, and LiveKit refuses the new egress on both tries
        // (the route's one retry, 1 s later): the restart is unrecovered.
        let refusal = || DestinationsFailure {
            error: web_error(503, "cloud-media-unavailable"),
            refused: Vec::new(),
        };
        web.managed
            .lock()
            .unwrap()
            .destinations_answers
            .extend([Err(refusal()), Err(refusal())]);
        web.set_state(managed_state_without_egress(3));
        wait_until(|| {
            lock(&harness.context.slot)
                .status()
                .restart
                .is_some_and(|restart| !restart.destinations_resent)
        })
        .await;
        assert_eq!(web.destination_bodies().len(), 5);
        // Never direct beside a show the web still lists.
        let status = lock(&harness.context.slot).status();
        assert!(!status.direct_fallback_available);
        assert_eq!(status.show.as_ref().unwrap().id, "sh_abc");
    }

    // A state and an intent's answer are two requests, so they can arrive
    // in either order. A state the web built before the hand-over took
    // effect, arriving after its answer, is dropped: it is not an egress
    // that died, and nothing is sent again.
    #[tokio::test(start_paused = true)]
    async fn a_state_read_before_the_hand_over_is_not_a_restart() {
        let harness = harness(true);
        let web = harness.context.web.clone();
        *web.create.lock().unwrap() = Some(Ok(created_managed()));
        web.set_state(managed_state("starting", json!([])));
        // The hand-over's answer names the `rev` it produced: 3.
        web.managed
            .lock()
            .unwrap()
            .destinations_answers
            .push_back(Ok(json!({ "ok": true, "rev": 3 })));
        harness
            .context
            .prepare_session(
                "session-1",
                Some("bearer".to_string()),
                managed_outputs(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        // `rev` 2 was read before it: still no egress.
        web.set_state(managed_state("starting", json!([])));
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(lock(&harness.context.slot).status().restart, None);
        assert_eq!(web.destination_bodies().len(), 1);
        // `rev` 3 is the hand-over's own state, and it is taken.
        web.set_state(managed_state(
            "starting",
            json!([
                { "id": "youtube-main", "platform": "youtube", "label": "YouTube", "orientation": "horizontal", "state": "connecting" },
                { "id": "twitch-main", "platform": "twitch", "label": "Twitch", "orientation": "horizontal", "state": "connecting" }
            ]),
        ));
        wait_until(|| lock(&harness.context.slot).status().legs.len() == 2).await;
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.restart, None);
        assert_eq!(status.legs[0].state, StreamTargetState::Connecting);
        assert_eq!(web.destination_bodies().len(), 1);
    }

    // Wire section 3, the last row: a 5xx, a timeout or a network error.
    // Back off 1, 2, 4, 8, then 15 s; from the second failure ask `current`
    // after each one; unknown is never "gone". The status says not
    // connected from the first failure, and connected at the next 200.
    #[tokio::test(start_paused = true)]
    async fn a_failed_poll_backs_off_and_unknown_is_never_gone() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let web = harness.context.web.clone();
        let asked_before = web.current_calls.load(Ordering::SeqCst);
        web.fail_polls([
            web_error(503, "cloud-media-unavailable"),
            CloudApiError::Transport("timed out".to_string()),
            web_error(500, "internal"),
            CloudApiError::Transport("connection reset".to_string()),
            web_error(502, "bad-gateway"),
            CloudApiError::Full,
        ]);
        let first = web.polls().len();
        // A new state releases the poll that is waiting; the next six fail.
        web.set_state(managed_state("live", live_legs()));
        wait_until(|| !lock(&harness.context.slot).status().connected).await;
        // Not connected, and nothing else: the show, its session and its
        // legs stay, and direct never opens.
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Connecting);
        assert!(!status.direct_fallback_available);
        assert_eq!(status.session_id.as_deref(), Some("session-1"));
        assert_eq!(status.legs.len(), 2);

        wait_until_within(60, || lock(&harness.context.slot).status().connected).await;
        let polls = web.polls();
        let failed = &polls[first..first + 6];
        let recovered = &polls[first + 6];
        let gaps: Vec<u64> = polls[first..first + 7]
            .windows(2)
            .map(|pair| (pair[1].1 - pair[0].1).as_secs())
            .collect();
        assert_eq!(gaps, vec![1, 2, 4, 8, 15, 15]);
        // The first failed poll still named the last `rev`; after a failure
        // the next asks without one, which the web answers at once.
        assert!(failed[0].0.is_some());
        assert!(failed[1..].iter().all(|(since, _)| since.is_none()));
        assert_eq!(recovered.0, None);
        // `current` was asked after the second failure and each one after.
        assert_eq!(web.current_calls.load(Ordering::SeqCst) - asked_before, 5);
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Live);
        assert_eq!(status.show.as_ref().unwrap().id, "sh_abc");
        assert_eq!(web.destination_bodies().len(), 1, "nothing was re-sent");
        assert!(web.lost_calls.lock().unwrap().is_empty());
    }

    // Wire section 3, the 404 row: ask `current`. Listed there: back off
    // and poll again. Gone there too: the show is gone, and only then may
    // the session stream directly.
    #[tokio::test(start_paused = true)]
    async fn a_404_from_the_state_route_asks_current_before_the_show_is_gone() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let web = harness.context.web.clone();

        web.current
            .lock()
            .unwrap()
            .push_back(Ok(managed_current("live")));
        web.fail_polls([web_error(404, "cloud-show-not-found")]);
        web.set_state(managed_state("live", live_legs()));
        wait_until(|| !lock(&harness.context.slot).status().connected).await;
        wait_until_within(10, || lock(&harness.context.slot).status().connected).await;
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Live);
        assert_eq!(web.current_calls.load(Ordering::SeqCst), 1);

        web.current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse::default()));
        web.fail_polls([web_error(404, "cloud-show-not-found")]);
        web.set_state(managed_state("live", live_legs()));
        wait_for_phase(&harness.context.slot, CloudPhase::Failed).await;
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.end_reason.as_deref(), Some("show-gone"));
        assert!(status.direct_fallback_available);
        assert_eq!(status.show, None);
    }

    // Wire section 3: a 200 that says `phase: "ended"` and a 409
    // `cloud-show-ended` are the same end. The platform rows stop with the
    // reason, and nothing polls afterwards.
    #[tokio::test(start_paused = true)]
    async fn an_ended_managed_show_stops_the_rows_and_the_poll() {
        let by_state = harness(true);
        managed_live_show(&by_state).await;
        let web = by_state.context.web.clone();
        web.set_state(json!({
            "phase": "ended", "endReason": "hold-limit", "liveSeconds": 1900, "feeds": [], "legs": []
        }));
        wait_for_phase(&by_state.context.slot, CloudPhase::Off).await;
        let status = lock(&by_state.context.slot).status();
        assert_eq!(status.end_reason.as_deref(), Some("hold-limit"));
        assert_eq!(status.show, None);
        {
            let legs = by_state.legs.lock().unwrap();
            let (_, rows) = legs.last().unwrap();
            assert_eq!(rows.len(), 2);
            for row in rows {
                assert_eq!(row.state, StreamTargetState::Stopped);
                assert_eq!(
                    row.message.as_deref(),
                    Some("Videorc Cloud ended the show: the hold ran past its limit.")
                );
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        let polled = web.polls().len();
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(web.polls().len(), polled);
        // Ended by the web: nothing is left to remember, and nobody calls
        // `POST …/end` for it.
        assert_eq!(by_state.remembered.lock().unwrap().last(), Some(&None));
        assert!(web.end_calls.lock().unwrap().is_empty());

        let by_refusal = harness(true);
        managed_live_show(&by_refusal).await;
        let web = by_refusal.context.web.clone();
        web.fail_polls([web_error(409, "cloud-show-ended")]);
        web.set_state(managed_state("live", live_legs()));
        wait_for_phase(&by_refusal.context.slot, CloudPhase::Off).await;
        let status = lock(&by_refusal.context.slot).status();
        assert_eq!(status.show, None);
        assert!(!status.direct_fallback_available);
        assert_eq!(
            by_refusal.legs.lock().unwrap().last().unwrap().1[0].state,
            StreamTargetState::Stopped
        );
    }

    // Wire section 3, the 401 row: stop polling. The show stays held, with
    // its session, and the next sign-in owes a launch check. Stop still
    // ends it through the web.
    #[tokio::test(start_paused = true)]
    async fn a_refused_sign_in_stops_the_poll_and_keeps_the_show() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let web = harness.context.web.clone();
        lock(&harness.context.slot).launch_checked = true;
        web.fail_polls([CloudApiError::Unauthorized]);
        web.set_state(managed_state("live", live_legs()));
        wait_until(|| lock(&harness.context.slot).control_tx.is_none()).await;
        let status = lock(&harness.context.slot).status();
        assert!(!status.connected);
        assert_eq!(status.phase, CloudPhase::Connecting);
        assert_eq!(status.show.as_ref().unwrap().id, "sh_abc");
        assert_eq!(status.session_id.as_deref(), Some("session-1"));
        assert!(!status.direct_fallback_available);
        assert!(launch_check_due(&lock(&harness.context.slot), true));
        let polled = web.polls().len();
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert_eq!(web.polls().len(), polled, "polling stopped");
        assert_eq!(web.current_calls.load(Ordering::SeqCst), 0);
        // No control: a Reconnect says so and sends nothing.
        assert!(
            harness
                .context
                .reconnect_destination("twitch-main")
                .await
                .is_err()
        );
        assert_eq!(web.destination_bodies().len(), 1);
        harness
            .context
            .on_session_stopped("session-1", Some("fresh-bearer".to_string()))
            .await;
        assert_eq!(*web.end_calls.lock().unwrap(), vec!["sh_abc".to_string()]);
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Off);
    }

    // Wire section 3, the 409 `cloud-control-mismatch` row: ask `current`
    // and use the control it names. Web control named again: back off and
    // poll. The node socket named: the show's control starts over on it,
    // with its session and its hand-over untouched.
    #[tokio::test(start_paused = true)]
    async fn a_control_mismatch_follows_the_control_current_names() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let web = harness.context.web.clone();

        web.current
            .lock()
            .unwrap()
            .push_back(Ok(managed_current("live")));
        web.fail_polls([web_error(409, "cloud-control-mismatch")]);
        web.set_state(managed_state("live", live_legs()));
        wait_until(|| !lock(&harness.context.slot).status().connected).await;
        wait_until_within(10, || lock(&harness.context.slot).status().connected).await;
        assert!(matches!(
            lock(&harness.context.slot).control_tx,
            Some(ControlHandle::Web(_))
        ));
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);

        let mut on_a_node = managed_current("live");
        on_a_node.control = Some(created().control);
        web.current.lock().unwrap().push_back(Ok(on_a_node));
        web.fail_polls([web_error(409, "cloud-control-mismatch")]);
        web.set_state(managed_state("live", live_legs()));
        let mut server = harness.context.connector.accept().await;
        let hello = server.next_frame().await;
        assert_eq!(hello["t"], "hello");
        assert_eq!(hello["token"], TOKEN);
        server.send(welcome_with_legs("live"));
        wait_until(|| {
            matches!(
                lock(&harness.context.slot).control_tx,
                Some(ControlHandle::Node(_))
            )
        })
        .await;
        let runtime = lock(&harness.context.slot);
        let show = runtime.show.as_ref().unwrap();
        assert_eq!(show.control.transport_kind(), ControlKind::Node);
        assert_eq!(show.session_id.as_deref(), Some("session-1"));
        assert!(show.handed_over);
        assert_eq!(show.destinations.len(), 2);
        assert_eq!(runtime.status().phase, CloudPhase::Live);
        assert_eq!(runtime.status().restart, None);
    }

    // Wire section 15: the desktop posts `lost` when its own feed leg has
    // been down 20 s, whatever the last poll said, with `controlLost`
    // saying whether that poll failed. Direct opens only when the web's
    // answer says the show ended.
    #[tokio::test(start_paused = true)]
    async fn a_managed_shows_lost_feed_is_reported_whatever_the_poll_says() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let web = harness.context.web.clone();
        for _ in 0..40 {
            web.current
                .lock()
                .unwrap()
                .push_back(Ok(managed_current("hold")));
        }

        // The poll is healthy and the feed leg is down: reported at 20 s,
        // and the web keeps the show (the room exists; the hold covers it).
        web.lost
            .lock()
            .unwrap()
            .push_back(Ok(lost_answer("hold", None)));
        note_feed_leg(&harness.context.slot, "session-1", true);
        tokio::time::sleep(Duration::from_secs(19)).await;
        assert!(web.lost_calls.lock().unwrap().is_empty());
        wait_until_within(5, || web.lost_calls.lock().unwrap().len() == 1).await;
        {
            let calls = web.lost_calls.lock().unwrap();
            let (show_id, report) = &calls[0];
            assert_eq!(show_id, "sh_abc");
            assert_eq!(report.control_lost, Some(false));
            assert_eq!(report.feed_failed_seconds, Some(20));
        }
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Live);

        // A minute later, with the poll failing too, the web ends it.
        web.lost
            .lock()
            .unwrap()
            .push_back(Ok(lost_answer("ended", Some("media-lost"))));
        web.fail_polls((0..40).map(|_| web_error(503, "cloud-media-unavailable")));
        web.set_state(managed_state("hold", live_legs()));
        wait_until_within(90, || {
            lock(&harness.context.slot).phase() == CloudPhase::Failed
        })
        .await;
        let calls = web.lost_calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].1.control_lost, Some(true));
        let status = lock(&harness.context.slot).status();
        assert_eq!(status.end_reason.as_deref(), Some("media-lost"));
        assert!(status.direct_fallback_available);
    }

    // Wire section 1: a create answer this build cannot follow never holds
    // a show. An unknown `control.kind` ends the show and streams directly
    // with `cloud-node-unreachable`; the web's 422 `cloud-quality` streams
    // directly with the existing quality notice.
    #[tokio::test(start_paused = true)]
    async fn a_create_answer_this_build_cannot_follow_streams_directly() {
        let unknown = harness(true);
        let mut created = created_managed();
        created.control.kind = Some("quic".to_string());
        *unknown.context.web.create.lock().unwrap() = Some(Ok(created));
        let outcome = unknown
            .context
            .prepare_session(
                "session-1",
                Some("bearer".to_string()),
                managed_outputs(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Direct));
        let status = lock(&unknown.context.slot).status();
        assert_eq!(
            status.fallback.as_ref().unwrap().reason,
            CloudFallbackReason::CloudNodeUnreachable
        );
        assert_eq!(status.show, None);
        assert_eq!(
            *unknown.context.web.end_calls.lock().unwrap(),
            vec!["sh_abc".to_string()]
        );
        assert_eq!(unknown.context.connector.connects.load(Ordering::SeqCst), 0);
        assert!(unknown.context.web.polls().is_empty());
        assert!(unknown.context.web.destination_bodies().is_empty());

        let quality = harness(true);
        *quality.context.web.create.lock().unwrap() = Some(Err(classify_cloud_failure(
            422,
            "cloud-quality",
            "An output is above 1920x1080 at 30 fps.".to_string(),
            None,
            None,
        )));
        // 1080p60 passes this computer's own limit; only the web knows the
        // show would be managed.
        let outcome = quality
            .context
            .prepare_session(
                "session-1",
                Some("bearer".to_string()),
                test_outputs(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Direct));
        let status = lock(&quality.context.slot).status();
        assert_eq!(
            status.fallback.as_ref().unwrap().reason,
            CloudFallbackReason::CloudQuality
        );
        assert_eq!(status.show, None);
        assert_eq!(quality.context.web.create_calls.load(Ordering::SeqCst), 1);
    }

    // The stream-key rule on web control: a destination address crosses to
    // videorc.com in the body of `PUT …/destinations` and nowhere else. Not
    // the status, not the leg rows, not a `Debug`, and not an error, even
    // when the web's refusal echoes the request in every field it has.
    #[tokio::test(start_paused = true)]
    async fn no_destination_address_leaves_the_destinations_body_on_web_control() {
        let secrets = [YOUTUBE_KEY, TWITCH_KEY, INGEST_KEY];
        let leaks = |text: &str| -> Vec<&str> {
            secrets
                .iter()
                .copied()
                .filter(|secret| text.contains(secret))
                .collect()
        };

        // 1. A show that runs.
        let harness = harness(true);
        managed_live_show(&harness).await;
        for status in harness.emitted.lock().unwrap().iter() {
            let json = serde_json::to_string(status).unwrap();
            assert!(
                leaks(&json).is_empty(),
                "cloud.state leaked {:?}",
                leaks(&json)
            );
        }
        for (_, legs) in harness.legs.lock().unwrap().iter() {
            assert!(leaks(&serde_json::to_string(legs).unwrap()).is_empty());
        }
        let body =
            DestinationsBody::from_frame(&destinations_set_frame("id", &destinations(), true))
                .unwrap();
        let debug = format!(
            "{:?} {:?} {:?}",
            body,
            created_managed(),
            lock(&harness.context.slot).show.as_ref().unwrap()
        );
        assert!(leaks(&debug).is_empty(), "Debug leaked {:?}", leaks(&debug));
        // The keys rode the one body.
        let sent = harness.context.web.destination_bodies();
        assert_eq!(leaks(&sent[0].to_string()), vec![YOUTUBE_KEY, TWITCH_KEY]);
        assert!(
            harness
                .context
                .web
                .managed
                .lock()
                .unwrap()
                .hold_images
                .is_empty()
        );

        // 2. A hand-over the web refuses, echoing the request.
        let refused = harness_remembering(true, None);
        let web = refused.context.web.clone();
        *web.create.lock().unwrap() = Some(Ok(created_managed()));
        web.set_state(managed_state("starting", json!([])));
        let youtube = format!("rtmps://a.rtmp.youtube.com/live2/{YOUTUBE_KEY}");
        web.managed
            .lock()
            .unwrap()
            .destinations_answers
            .push_back(Err(DestinationsFailure {
                error: CloudApiError::Other {
                    status: 422,
                    code: "cloud-destinations-refused".to_string(),
                    message: format!("could not start {youtube}"),
                },
                refused: vec![crate::cloud_control_web::RefusedDestination {
                    id: "youtube-main".to_string(),
                    code: format!("destination-no-app {youtube} {TWITCH_KEY}"),
                }],
            }));
        // The web confirms the refused show ended.
        web.current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse::default()));
        let error = refused
            .context
            .prepare_session(
                "session-1",
                Some("bearer".to_string()),
                managed_outputs(),
                destinations(),
                None,
            )
            .await
            .unwrap_err();
        let text = format!("{error:#}");
        assert!(
            leaks(&text).is_empty(),
            "the error leaked {:?}: {text}",
            leaks(&text)
        );
        assert!(!text.contains("a.rtmp.youtube.com"), "{text}");
        assert!(text.contains("cloud-destinations-refused"), "{text}");
        // Today's refused hand-over: the show is ended and forgotten.
        assert_eq!(*web.end_calls.lock().unwrap(), vec!["sh_abc".to_string()]);
        let status = lock(&refused.context.slot).status();
        assert_eq!(status.phase, CloudPhase::Off);
        assert_eq!(status.end_reason.as_deref(), Some("handover-failed"));
        for status in refused.emitted.lock().unwrap().iter() {
            assert!(leaks(&serde_json::to_string(status).unwrap()).is_empty());
        }
    }

    // Wire section 6.4: a show on web control has no return picture.
    // `cloud.return.set` sends nothing and answers the contract's line.
    #[tokio::test(start_paused = true)]
    async fn the_return_is_not_available_on_web_control() {
        let solo = harness(true);
        managed_live_show(&solo).await;
        let error = solo.context.set_return(true).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "The program return is not available on this show."
        );
        assert_eq!(solo.context.web.destination_bodies().len(), 1);
    }

    // --- Plan 234: resume and relaunch through `current` (C3) --------------------
    //
    // Wire sections 2.1 and 15: after a relaunch `GET current` hands back
    // the control block and the ingest (LiveKit's list, never stored), the
    // desktop feeds the same ingress, and no destination is sent while an
    // egress is alive. They go again only when `destinationsSet` is false
    // and this computer still holds them (D9).

    /// A relaunched desktop whose launch check found the managed show: held,
    /// resumable and polled, with the egress still pushing every platform.
    async fn relaunched_with_a_managed_show(harness: &Harness) {
        let web = &harness.context.web;
        web.set_state(managed_state("hold", live_legs()));
        web.current
            .lock()
            .unwrap()
            .push_back(Ok(managed_current("hold")));
        let status = harness.context.detect_current_show("bearer").await.unwrap();
        let show = status.show.as_ref().expect("the show is held");
        assert_eq!(show.id, "sh_abc");
        assert!(show.resumable);
        assert_eq!(status.phase, CloudPhase::Hold);
        assert!(status.connected);
        assert!(matches!(
            lock(&harness.context.slot).control_tx,
            Some(ControlHandle::Web(_))
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_managed_show_found_at_launch_is_resumed_through_current_with_no_destinations() {
        let harness = harness(true);
        relaunched_with_a_managed_show(&harness).await;
        let web = harness.context.web.clone();
        // The legs the egress holds are on the banner before any resume.
        assert_eq!(lock(&harness.context.slot).status().legs.len(), 2);

        // The Resume notice: `current` again, the same ingress, and nothing
        // else. The egress keeps its legs and its keys (C5b).
        web.current
            .lock()
            .unwrap()
            .push_back(Ok(managed_current("hold")));
        let handover = harness
            .context
            .resume_session("session-2", Some("bearer".to_string()), None)
            .await
            .unwrap();
        assert_eq!(handover.show_id, "sh_abc");
        assert_eq!(handover.ingest[0].server_url, LIVEKIT_INGEST);
        assert_eq!(handover.ingest[0].stream_key, INGEST_KEY);
        assert!(web.destination_bodies().is_empty());
        assert!(web.managed.lock().unwrap().hold_images.is_empty());
        {
            let status = lock(&harness.context.slot).status();
            assert_eq!(status.phase, CloudPhase::Resuming);
            assert_eq!(status.session_id.as_deref(), Some("session-2"));
            assert!(!status.show.as_ref().unwrap().resumable);
        }

        // The feed reaches the ingress again and the page fades back.
        web.set_state(managed_state("live", live_legs()));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;
        // Nothing was handed over, yet the egress's legs carry the session:
        // a down leg can still be seen (and the watchdog reads the program).
        assert!(lock(&harness.context.slot).carries_session("session-2"));
        {
            let legs = harness.legs.lock().unwrap();
            let (session, rows) = legs.last().expect("the legs reached the session");
            assert_eq!(session, "session-2");
            assert_eq!(rows.len(), 2);
        }
        assert!(web.destination_bodies().is_empty());
        assert_eq!(web.create_calls.load(Ordering::SeqCst), 0);
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
        // This computer holds no address, so it cannot reconnect one, and
        // says why.
        let error = harness
            .context
            .reconnect_destination("youtube-main")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("go live again"), "{error}");

        // With a hold image picked, that one request goes, and still no
        // destination.
        let picked = harness_remembering(true, None);
        relaunched_with_a_managed_show(&picked).await;
        let web = picked.context.web.clone();
        web.current
            .lock()
            .unwrap()
            .push_back(Ok(managed_current("hold")));
        let png = tiny_png_base64();
        picked
            .context
            .resume_session("session-2", Some("bearer".to_string()), Some(png.clone()))
            .await
            .unwrap();
        assert_eq!(web.managed.lock().unwrap().hold_images, vec![png]);
        assert!(web.destination_bodies().is_empty());
    }

    // Wire section 2.1: `ingest` is LiveKit's list at that moment. When
    // LiveKit does not answer it is omitted, nothing else can hand it back,
    // and the resume fails with today's message. The show stays resumable.
    #[tokio::test(start_paused = true)]
    async fn a_resume_whose_prepare_omits_ingest_fails_and_the_show_stays_resumable() {
        let harness = harness(true);
        let web = harness.context.web.clone();
        web.on_air_without_ingest.store(true, Ordering::SeqCst);
        web.set_state(managed_state("hold", live_legs()));
        let unlisted = || CurrentShowResponse {
            on_air: None,
            ingest: None,
            ..managed_current("hold")
        };
        web.current.lock().unwrap().push_back(Ok(unlisted()));
        harness.context.detect_current_show("bearer").await.unwrap();
        web.current.lock().unwrap().push_back(Ok(unlisted()));
        let error = harness
            .context
            .resume_session("session-2", Some("bearer".to_string()), None)
            .await
            .unwrap_err();
        let text = error.to_string();
        assert!(
            text.contains("could not hand back the show's ingest address"),
            "{text}"
        );
        let status = lock(&harness.context.slot).status();
        assert!(status.show.as_ref().unwrap().resumable);
        assert_eq!(status.session_id, None);
        assert!(web.destination_bodies().is_empty());
        assert!(web.end_calls.lock().unwrap().is_empty());
        assert!(web.lost_calls.lock().unwrap().is_empty());
    }

    // D9: the egress dies on a show that was resumed after a relaunch.
    // Nobody on this computer holds the keys, so nothing is sent and the
    // rows say what to do.
    #[tokio::test(start_paused = true)]
    async fn a_resumed_managed_show_whose_egress_died_sends_nothing_and_says_so() {
        let harness = harness(true);
        relaunched_with_a_managed_show(&harness).await;
        let web = harness.context.web.clone();
        web.current
            .lock()
            .unwrap()
            .push_back(Ok(managed_current("hold")));
        harness
            .context
            .resume_session("session-2", Some("bearer".to_string()), None)
            .await
            .unwrap();
        web.set_state(managed_state("live", live_legs()));
        wait_for_phase(&harness.context.slot, CloudPhase::Live).await;

        web.set_state(managed_state_without_egress(1));
        wait_until(|| lock(&harness.context.slot).status().restart.is_some()).await;
        let restart = lock(&harness.context.slot).status().restart.unwrap();
        assert!(!restart.destinations_resent);
        {
            let legs = harness.legs.lock().unwrap();
            let (session, rows) = legs.last().unwrap();
            assert_eq!(session, "session-2");
            assert_eq!(rows.len(), 2);
            for row in rows {
                assert_eq!(row.state, StreamTargetState::Failed);
                assert_eq!(
                    row.message.as_deref(),
                    Some(
                        "Videorc Cloud restarted your show. Stop, then go live again to reconnect."
                    )
                );
            }
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(web.destination_bodies().is_empty());
    }

    // Go Live on the held show is a new broadcast by choice: it feeds the
    // show that is live and hands its fresh destinations over with
    // `replace`. No show is created.
    #[tokio::test(start_paused = true)]
    async fn go_live_on_a_held_managed_show_hands_its_destinations_over_and_creates_nothing() {
        let harness = harness(true);
        relaunched_with_a_managed_show(&harness).await;
        let web = harness.context.web.clone();
        web.current
            .lock()
            .unwrap()
            .push_back(Ok(managed_current("hold")));
        let outcome = harness
            .context
            .prepare_session(
                "session-2",
                Some("bearer".to_string()),
                managed_outputs(),
                destinations(),
                None,
            )
            .await
            .unwrap();
        let PrepareOutcome::Cloud(handover) = outcome else {
            panic!("expected a cloud hand-over");
        };
        assert_eq!(handover.ingest[0].server_url, LIVEKIT_INGEST);
        assert_eq!(web.create_calls.load(Ordering::SeqCst), 0);
        let bodies = web.destination_bodies();
        assert_eq!(bodies.len(), 1);
        assert_eq!(bodies[0]["replace"], true);
        assert_eq!(bodies[0]["destinations"].as_array().unwrap().len(), 2);
        let runtime = lock(&harness.context.slot);
        let show = runtime.show.as_ref().unwrap();
        assert!(show.handed_over);
        assert_eq!(show.session_id.as_deref(), Some("session-2"));
    }

    // D9, with the keys still on this computer: videorc.com goes away and
    // comes back. While the egress lived through it, nothing is sent. When
    // it died meanwhile (`destinationsSet: false`), the whole list goes.
    #[tokio::test(start_paused = true)]
    async fn after_an_outage_the_list_goes_only_when_the_egress_died() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let web = harness.context.web.clone();
        let outage = || {
            (0..3).map(|_| CloudApiError::Transport("videorc.com could not be reached".to_string()))
        };

        // 1. The egress lived: the first state back lists every leg.
        web.fail_polls(outage());
        web.set_state(managed_state("live", live_legs()));
        wait_until(|| !lock(&harness.context.slot).status().connected).await;
        wait_until_within(15, || lock(&harness.context.slot).status().connected).await;
        assert_eq!(web.destination_bodies().len(), 1);
        assert_eq!(lock(&harness.context.slot).status().restart, None);

        // 2. It died while nobody could ask.
        web.fail_polls(outage());
        web.set_state(managed_state("live", live_legs()));
        wait_until(|| !lock(&harness.context.slot).status().connected).await;
        web.set_state(managed_state_without_egress(1));
        wait_until_within(15, || web.destination_bodies().len() == 2).await;
        let again = &web.destination_bodies()[1];
        assert_eq!(again["destinations"].as_array().unwrap().len(), 2);
        assert!(again.get("replace").is_none());
        assert!(
            lock(&harness.context.slot)
                .status()
                .restart
                .is_some_and(|restart| restart.destinations_resent)
        );
    }

    // Wire section 3, the 401 row, to its end: the sign-in that follows
    // runs the launch check, and the show a session still feeds gets its
    // poll back. Nothing of the show changes and nothing is sent.
    #[tokio::test(start_paused = true)]
    async fn a_new_sign_in_gives_a_fed_managed_show_its_poll_back() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let web = harness.context.web.clone();
        web.fail_polls([CloudApiError::Unauthorized]);
        web.set_state(managed_state("live", live_legs()));
        wait_until(|| lock(&harness.context.slot).control_tx.is_none()).await;
        assert!(launch_check_due(&lock(&harness.context.slot), true));

        web.current
            .lock()
            .unwrap()
            .push_back(Ok(managed_current("live")));
        let status = harness
            .context
            .detect_current_show("fresh-bearer")
            .await
            .unwrap();
        assert!(status.connected);
        assert_eq!(status.phase, CloudPhase::Live);
        assert_eq!(status.session_id.as_deref(), Some("session-1"));
        assert!(!launch_check_due(&lock(&harness.context.slot), true));
        {
            let runtime = lock(&harness.context.slot);
            assert!(matches!(runtime.control_tx, Some(ControlHandle::Web(_))));
            let show = runtime.show.as_ref().unwrap();
            assert!(show.handed_over);
            assert_eq!(show.destinations.len(), 2);
        }
        // It polls again: the next state arrives.
        web.set_state(managed_state("hold", live_legs()));
        wait_for_phase(&harness.context.slot, CloudPhase::Hold).await;
        assert_eq!(web.destination_bodies().len(), 1, "nothing was re-sent");
        // A second launch check changes nothing: the show has its control.
        web.current
            .lock()
            .unwrap()
            .push_back(Ok(managed_current("hold")));
        let generation = lock(&harness.context.slot).generation;
        harness
            .context
            .detect_current_show("fresh-bearer")
            .await
            .unwrap();
        assert_eq!(lock(&harness.context.slot).generation, generation);
    }

    // Wire section 3, the 401 row, when the show ended meanwhile: the
    // sign-in that follows finds no show, and that settles the held one.
    // The session is offered direct streaming, as when a poll sees the end.
    #[tokio::test(start_paused = true)]
    async fn a_new_sign_in_settles_a_fed_managed_show_that_ended_meanwhile() {
        let harness = harness(true);
        managed_live_show(&harness).await;
        let web = harness.context.web.clone();
        web.fail_polls([CloudApiError::Unauthorized]);
        web.set_state(managed_state("live", live_legs()));
        wait_until(|| lock(&harness.context.slot).control_tx.is_none()).await;
        assert!(lock(&harness.context.slot).show.is_some());

        web.current
            .lock()
            .unwrap()
            .push_back(Ok(CurrentShowResponse::default()));
        let status = harness
            .context
            .detect_current_show("fresh-bearer")
            .await
            .unwrap();
        assert!(status.show.is_none());
        assert!(!status.connected);
        assert!(status.direct_fallback_available);
        assert!(!launch_check_due(&lock(&harness.context.slot), true));
        assert!(lock(&harness.context.slot).show.is_none());
        assert!(
            web.destination_bodies().len() <= 1,
            "nothing was sent to a gone show"
        );
    }

    // A show `current` lists on a control transport this build does not
    // know is held, never polled, never reported lost, and its resume says
    // why. End still closes it.
    #[tokio::test(start_paused = true)]
    async fn a_held_show_on_an_unknown_control_is_not_resumed_or_reported_lost() {
        let harness = harness(true);
        let web = harness.context.web.clone();
        let unknown = || {
            let mut current = managed_current("hold");
            current.control.as_mut().unwrap().kind = Some("quic".to_string());
            current
        };
        web.current.lock().unwrap().push_back(Ok(unknown()));
        let status = harness.context.detect_current_show("bearer").await.unwrap();
        assert!(status.show.as_ref().unwrap().resumable);
        assert!(!status.connected);
        web.current.lock().unwrap().push_back(Ok(unknown()));
        let error = harness
            .context
            .resume_session("session-2", Some("bearer".to_string()), None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("can't resume"), "{error}");
        assert!(web.lost_calls.lock().unwrap().is_empty());
        assert!(web.polls().is_empty());
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
        assert!(
            lock(&harness.context.slot)
                .status()
                .show
                .is_some_and(|show| show.resumable)
        );
        harness
            .context
            .end_current_show(Some("bearer".to_string()))
            .await
            .unwrap();
        assert_eq!(*web.end_calls.lock().unwrap(), vec!["sh_abc".to_string()]);
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Off);
    }

    // --- Plan 234: the hold image on web control (C4) ----------------------------

    // Wire section 2.4: the hold image goes through `PUT …/hold-image`, and
    // the route takes a PNG of at most 2 MiB and 1,920 pixels a side, so an
    // image over either is scaled before it leaves. Best effort, as today:
    // one that cannot be read leaves the default card and never fails the
    // start.
    #[tokio::test(start_paused = true)]
    async fn a_managed_shows_hold_image_is_fitted_before_it_leaves() {
        use base64::Engine as _;
        let engine = base64::engine::general_purpose::STANDARD;
        let harness = harness(true);
        let web = harness.context.web.clone();
        *web.create.lock().unwrap() = Some(Ok(created_managed()));
        web.set_state(managed_state("starting", json!([])));
        // Wider than the route takes (and small, so the test stays quick).
        let mut wide = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2400, 30, image::Rgba([13, 13, 15, 255]))
            .write_to(&mut wide, image::ImageFormat::Png)
            .unwrap();
        let outcome = harness
            .context
            .prepare_session(
                "session-1",
                Some("bearer".to_string()),
                managed_outputs(),
                destinations(),
                Some(engine.encode(wide.into_inner())),
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Cloud(_)));
        let sent = web.managed.lock().unwrap().hold_images.clone();
        assert_eq!(sent.len(), 1);
        let png = engine.decode(&sent[0]).unwrap();
        assert!(png.len() <= 2 * 1024 * 1024);
        let fitted = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap();
        assert_eq!((fitted.width(), fitted.height()), (1920, 24));
        // The show keeps the image it was given, for a later re-send.
        assert!(
            lock(&harness.context.slot)
                .show
                .as_ref()
                .unwrap()
                .hold_image_png_base64
                .is_some()
        );

        // An image this computer cannot read: no request, and the show
        // still starts with the default card.
        let unreadable = harness_remembering(true, None);
        let web = unreadable.context.web.clone();
        *web.create.lock().unwrap() = Some(Ok(created_managed()));
        web.set_state(managed_state("starting", json!([])));
        let outcome = unreadable
            .context
            .prepare_session(
                "session-1",
                Some("bearer".to_string()),
                managed_outputs(),
                destinations(),
                Some("iVBORw0KGgo=".to_string()),
            )
            .await
            .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Cloud(_)));
        assert!(web.managed.lock().unwrap().hold_images.is_empty());
        assert_eq!(web.destination_bodies().len(), 1);
    }

    // --- Plan 234: Test cloud against an ingress (C5) ----------------------------
    //
    // Wire section 13.1 (D16): a managed test show is a room and one ingress
    // per output, with no egress. The desktop pushes its 10 s pattern to the
    // ingress and reads the show's state by polling; `ingress_started`
    // makes it live. It ends through `POST …/end` alone. The verdict rules
    // are the node test's.

    fn created_managed_test() -> CreateShowResponse {
        let mut created = created_managed();
        created.show.kind = "test".to_string();
        created
    }

    /// A managed test show's state: a feed, and never a leg.
    fn managed_test_state(phase: &str, kbps: Option<u64>) -> Value {
        let mut feed = json!({ "orientation": "horizontal", "connected": phase == "live" });
        if let Some(kbps) = kbps {
            feed["kbps"] = json!(kbps);
        }
        json!({
            "phase": phase, "liveSeconds": 1, "feeds": [feed], "legs": [],
            "destinationsSet": false, "restarts": 0, "holdImageSet": false,
            "desktopConnected": true
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_test_on_a_managed_show_polls_its_state_and_ends_through_the_web() {
        let harness = harness(true);
        let web = harness.context.web.clone();
        *web.create.lock().unwrap() = Some(Ok(created_managed_test()));
        web.set_state(managed_test_state("starting", None));
        let pusher = FakePusher::clean();
        harness
            .context
            .start_test(Some("bearer".to_string()), test_outputs(), pusher.clone())
            .unwrap();
        wait_until(|| test_status(&harness.context.slot).phase == CloudTestPhase::Pushing).await;
        assert_eq!(
            pusher.pushes.lock().unwrap().as_slice(),
            &[("horizontal".to_string(), 6000)]
        );
        // `ingress_started`: the feed is connected and the show is live.
        // LiveKit reported no bitrate in Phase 0, so the feed has no kbps:
        // unmeasured, never slow.
        web.set_state(managed_test_state("live", None));
        wait_until(|| !lock(&harness.context.slot).test_running()).await;

        let test = test_status(&harness.context.slot);
        assert_eq!(test.phase, CloudTestPhase::Done);
        let result = test.result.unwrap();
        assert!(result.ok, "{result:?}");
        assert_eq!(result.reason, None);
        assert!(result.time_to_live_ms.is_some());
        assert_eq!(result.uploads.len(), 1);
        assert_eq!(result.uploads[0].target_kbps, 6000);
        assert_eq!(result.uploads[0].measured_kbps, None);
        // The web saw a test create and its end. Nothing else: no socket,
        // no destination, no hold image.
        assert_eq!(
            web.create_kinds.lock().unwrap().as_slice(),
            &["test".to_string()]
        );
        assert_eq!(
            web.end_calls.lock().unwrap().as_slice(),
            &["sh_abc".to_string()]
        );
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
        assert!(web.destination_bodies().is_empty());
        assert!(web.managed.lock().unwrap().hold_images.is_empty());
        // The first state was asked without `since`, the rest with one.
        let polls = web.polls();
        assert_eq!(polls[0].0, None);
        assert!(polls.len() >= 2 && polls[1..].iter().all(|(since, _)| since.is_some()));
        // It stopped polling with the test, and the Studio's slot never
        // changed hands.
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(web.polls().len(), polls.len());
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Off);
        assert!(lock(&harness.context.slot).show.is_none());
    }

    // The verdict rules stay (D16): readings above 0 are kept and judged
    // against the target, a poll that fails is asked again, and a show the
    // web ends first is named.
    #[tokio::test(start_paused = true)]
    async fn a_managed_test_keeps_the_verdict_rules() {
        // A slow upload, with one poll failing on the way.
        let slow = harness(true);
        let web = slow.context.web.clone();
        *web.create.lock().unwrap() = Some(Ok(created_managed_test()));
        web.set_state(managed_test_state("starting", None));
        slow.context
            .start_test(
                Some("bearer".to_string()),
                test_outputs(),
                FakePusher::clean(),
            )
            .unwrap();
        wait_until(|| test_status(&slow.context.slot).phase == CloudTestPhase::Pushing).await;
        web.fail_polls([web_error(503, "cloud-media-unavailable")]);
        for kbps in [2100, 0, 2050, 2100] {
            web.set_state(managed_test_state("live", Some(kbps)));
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
        wait_until(|| !lock(&slow.context.slot).test_running()).await;
        let result = test_status(&slow.context.slot).result.unwrap();
        assert!(!result.ok);
        assert_eq!(result.reason, Some(CloudTestReason::TooSlow));
        assert_eq!(result.uploads[0].measured_kbps, Some(2100));
        assert!(result.time_to_live_ms.is_some());

        // The web ends the test show before the push is done (`max-show`).
        let ended = harness_remembering(true, None);
        let web = ended.context.web.clone();
        *web.create.lock().unwrap() = Some(Ok(created_managed_test()));
        web.set_state(managed_test_state("starting", None));
        ended
            .context
            .start_test(
                Some("bearer".to_string()),
                test_outputs(),
                FakePusher::holding(),
            )
            .unwrap();
        wait_until(|| test_status(&ended.context.slot).phase == CloudTestPhase::Pushing).await;
        web.set_state(managed_test_state("live", None));
        tokio::time::sleep(Duration::from_secs(1)).await;
        web.set_state(json!({
            "phase": "ended", "endReason": "max-show", "liveSeconds": 30, "feeds": [], "legs": []
        }));
        wait_until(|| !lock(&ended.context.slot).test_running()).await;
        let result = test_status(&ended.context.slot).result.unwrap();
        assert_eq!(result.reason, Some(CloudTestReason::Failed));
        assert!(
            result.message.as_deref().unwrap().contains("max-show"),
            "{result:?}"
        );

        // A feed that never arrives: the state never says live.
        let silent = harness_remembering(true, None);
        let web = silent.context.web.clone();
        *web.create.lock().unwrap() = Some(Ok(created_managed_test()));
        web.set_state(managed_test_state("starting", None));
        silent
            .context
            .start_test(
                Some("bearer".to_string()),
                test_outputs(),
                FakePusher::clean(),
            )
            .unwrap();
        wait_until(|| !lock(&silent.context.slot).test_running()).await;
        let result = test_status(&silent.context.slot).result.unwrap();
        assert_eq!(result.reason, Some(CloudTestReason::NoFeed));
        assert_eq!(web.end_calls.lock().unwrap().len(), 1);

        // A control this build does not know: the test cannot reach it, and
        // the show it created is still ended.
        let unknown = harness_remembering(true, None);
        let web = unknown.context.web.clone();
        let mut created = created_managed_test();
        created.control.kind = Some("quic".to_string());
        *web.create.lock().unwrap() = Some(Ok(created));
        unknown
            .context
            .start_test(
                Some("bearer".to_string()),
                test_outputs(),
                FakePusher::clean(),
            )
            .unwrap();
        wait_until(|| !lock(&unknown.context.slot).test_running()).await;
        let result = test_status(&unknown.context.slot).result.unwrap();
        assert_eq!(result.reason, Some(CloudTestReason::CantReach));
        assert_eq!(web.end_calls.lock().unwrap().len(), 1);
        assert!(web.polls().is_empty());
    }

    // --- Plan 234: talk shows on web control (T3) --------------------------------
    //
    // A managed talk show has no ingress and no runner: host and guests join
    // the room as today, the program page composes the stage from room
    // metadata the web writes, and the desktop's intents are routes (wire
    // sections 1, 2.3, 2.5, 2.6, 6.2, 6.3, 13.2). The overlays alone are not
    // a route: the host's renderer sends them to the room.

    /// A managed talk create answer (wire section 1, "Talk show"): no ingest,
    /// no runner token, web control, and today's three blocks.
    fn created_managed_talk() -> CreateShowResponse {
        let mut created = created_talk();
        created.show.node_id = "livekit".to_string();
        created.control = created_managed().control;
        created.ingest = Vec::new();
        created
    }

    /// A managed talk show's `state` (wire section 6.2): the room exists,
    /// the host is in it, and the return is never on.
    fn managed_talk_state(legs: Value, stage_set: bool, page_joins: u32) -> Value {
        let on_air = legs.as_array().is_some_and(|legs| !legs.is_empty());
        json!({
            "phase": "live", "liveSeconds": 3, "feeds": [], "legs": legs,
            "destinationsSet": on_air, "restarts": 0, "holdImageSet": false,
            "desktopConnected": true,
            "room": {
                "connected": true,
                "participants": [
                    { "identity": "host:sh_abc", "name": "Orc", "role": "host", "onStage": true,
                      "video": true, "audio": true, "muted": false, "screen": false,
                      "quality": "good", "sinceMs": 10 }
                ],
                "layout": "solo", "hostAway": false, "returnEnabled": false,
                "stageSet": stage_set, "pageJoins": page_joins
            }
        })
    }

    /// Open the room of a managed talk show: the create, the first state,
    /// the camera lent, and the poll running. No socket.
    async fn managed_room(harness: &Harness) {
        lock(&harness.context.slot).entitlement = talk_entitlement();
        let web = &harness.context.web;
        *web.create.lock().unwrap() = Some(Ok(created_managed_talk()));
        web.set_state(managed_talk_state(json!([]), false, 0));
        let status = harness
            .context
            .open_room(Some("bearer".to_string()), room_open_params(), false)
            .await
            .expect("the managed room opens");
        let room = status.room.expect("a room in the status");
        assert_eq!(room.phase, crate::cloud_talk::CloudRoomPhase::Open);
        assert!(matches!(
            lock(&harness.context.slot).control_tx,
            Some(ControlHandle::Web(_))
        ));
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn room_open_bounds_preparation_before_creating_any_show() {
        let mut harness = harness(true);
        lock(&harness.context.slot).entitlement = talk_entitlement();
        let camera = harness.camera.clone();
        harness.context.hooks.camera = Arc::new(move |handover| {
            let camera = camera.clone();
            Box::pin(async move {
                camera.lock().unwrap().push(handover);
                if handover == crate::cloud_talk::CameraHandover::Lend {
                    std::future::pending::<()>().await;
                }
                Ok(())
            })
        });
        let started = tokio::time::Instant::now();
        let error = harness
            .context
            .open_room(Some("bearer".into()), room_open_params(), false)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("Preparing the room timed out"));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(harness.context.web.create_calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            harness.camera.lock().unwrap().last(),
            Some(&crate::cloud_talk::CameraHandover::Return)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn managed_room_open_timeout_retains_ownership_until_independent_end_finishes() {
        for end_fails in [false, true] {
            let mut harness = harness(true);
            let camera = harness.camera.clone();
            harness.context.hooks.camera = Arc::new(move |handover| {
                let camera = camera.clone();
                Box::pin(async move {
                    if handover == crate::cloud_talk::CameraHandover::Return {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                    camera.lock().unwrap().push(handover);
                    Ok(())
                })
            });
            lock(&harness.context.slot).entitlement = talk_entitlement();
            let web = &harness.context.web;
            *web.create.lock().unwrap() = Some(Ok(created_managed_talk()));
            web.create_delay_ms.store(19_000, Ordering::SeqCst);
            web.first_state_delay_ms.store(8_000, Ordering::SeqCst);
            web.end_delay_ms.store(4_000, Ordering::SeqCst);
            web.end_fails.store(end_fails, Ordering::SeqCst);
            let started = tokio::time::Instant::now();
            let error = harness
                .context
                .open_room(Some("bearer".into()), room_open_params(), false)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("timed out"));
            assert!(started.elapsed() >= Duration::from_secs(22));
            assert!(started.elapsed() < Duration::from_secs(23));
            assert_eq!(
                lock(&harness.context.slot).remembered_show(),
                Some("sh_abc")
            );
            assert_eq!(
                harness.remembered.lock().unwrap().last(),
                Some(&Some("sh_abc".into()))
            );
            assert!(lock(&harness.context.slot).show.is_none());
            tokio::task::yield_now().await;
            assert_eq!(web.end_calls.lock().unwrap().as_slice(), &["sh_abc"]);
            let reopen = harness
                .context
                .open_room(Some("bearer".into()), room_open_params(), false)
                .await
                .unwrap_err();
            assert!(reopen.to_string().contains("still returning"));
            assert_eq!(web.create_calls.load(Ordering::SeqCst), 1);
            tokio::time::sleep(Duration::from_secs(3)).await;
            assert!(!lock(&harness.context.slot).room_camera_returning);
            web.current
                .lock()
                .unwrap()
                .push_back(Ok(held_current(&created_managed_talk())));
            let recovery = harness
                .context
                .detect_current_show("bearer")
                .await
                .unwrap_err();
            assert!(recovery.to_string().contains("still closing"));
            assert!(lock(&harness.context.slot).show.is_none());
            assert!(!lock(&harness.context.slot).launch_checked);
            let resume = harness
                .context
                .resume_room(Some("bearer".into()))
                .await
                .unwrap_err();
            assert!(resume.to_string().contains("still closing"));
            assert_eq!(
                web.end_calls.lock().unwrap().len(),
                1,
                "no concurrent End retry"
            );
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert_eq!(
                harness.camera.lock().unwrap().last(),
                Some(&crate::cloud_talk::CameraHandover::Return)
            );
            assert!(!lock(&harness.context.slot).room_camera_returning);
            assert_eq!(
                lock(&harness.context.slot).remembered_show(),
                end_fails.then_some("sh_abc")
            );
            if end_fails {
                web.end_fails.store(false, Ordering::SeqCst);
                web.current
                    .lock()
                    .unwrap()
                    .push_back(Ok(held_current(&created_managed_talk())));
                assert!(harness.context.detect_current_show("bearer").await.is_err());
                tokio::task::yield_now().await;
                assert_eq!(web.end_calls.lock().unwrap().len(), 2);
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            assert!(lock(&harness.context.slot).failed_room_open_end.is_none());
            assert!(lock(&harness.context.slot).remembered_show().is_none());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn stale_current_absence_cannot_release_new_failed_open_cleanup() {
        for preparing_session in [false, true] {
            let harness = harness(true);
            lock(&harness.context.slot).entitlement = talk_entitlement();
            lock(&harness.context.slot).keep_remembering("sh_previous");
            let web = &harness.context.web;
            web.current
                .lock()
                .unwrap()
                .push_back(Ok(CurrentShowResponse::default()));
            let (started, ready) = tokio::sync::oneshot::channel();
            let (release, wait) = tokio::sync::oneshot::channel();
            *web.current_reply_gate.lock().unwrap() = Some((started, wait));
            let context = harness.context.clone();
            let stale = tokio::spawn(async move {
                if preparing_session {
                    context
                        .prepare_session(
                            "session-stale",
                            Some("bearer".into()),
                            Vec::new(),
                            destinations(),
                            None,
                        )
                        .await
                        .map(|_| ())
                } else {
                    context.detect_current_show("bearer").await.map(|_| ())
                }
            });
            ready.await.unwrap();
            *web.create.lock().unwrap() = Some(Ok(created_managed_talk()));
            web.first_state_delay_ms.store(40_000, Ordering::SeqCst);
            web.end_delay_ms.store(20_000, Ordering::SeqCst);
            assert!(
                harness
                    .context
                    .open_room(Some("bearer".into()), room_open_params(), false)
                    .await
                    .is_err()
            );
            assert!(lock(&harness.context.slot).failed_room_end_in_flight);
            release.send(()).unwrap();
            assert!(
                stale
                    .await
                    .unwrap()
                    .unwrap_err()
                    .to_string()
                    .contains("changed while checking")
            );
            {
                let runtime = lock(&harness.context.slot);
                assert_eq!(runtime.failed_room_open_end.as_deref(), Some("sh_abc"));
                assert!(runtime.failed_room_end_in_flight);
                assert!(!runtime.launch_checked);
                assert_eq!(runtime.remembered_show(), Some("sh_abc"));
                assert!(runtime.show.is_none());
            }
            // A request sent after the cleanup started can confirm absence.
            web.current
                .lock()
                .unwrap()
                .push_back(Ok(CurrentShowResponse::default()));
            harness.context.detect_current_show("bearer").await.unwrap();
            let runtime = lock(&harness.context.slot);
            assert!(runtime.failed_room_open_end.is_none());
            assert!(!runtime.failed_room_end_in_flight);
            assert!(runtime.launch_checked);
            assert!(runtime.remembered_show().is_none());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn timed_out_failed_room_end_keeps_recovery_blocked_until_a_confirmed_retry() {
        let harness = harness(true);
        let web = &harness.context.web;
        {
            let mut runtime = lock(&harness.context.slot);
            runtime.keep_remembering("sh_abc");
            runtime.failed_room_open_end = Some("sh_abc".into());
        }
        web.end_delay_ms.store(40_000, Ordering::SeqCst);
        harness.context.retry_failed_room_end("bearer", "sh_abc");
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_secs(23)).await;
        assert!(!lock(&harness.context.slot).failed_room_end_in_flight);
        assert_eq!(
            lock(&harness.context.slot).failed_room_open_end.as_deref(),
            Some("sh_abc")
        );
        web.end_delay_ms.store(0, Ordering::SeqCst);
        web.current
            .lock()
            .unwrap()
            .push_back(Ok(held_current(&created_managed_talk())));
        assert!(harness.context.detect_current_show("bearer").await.is_err());
        assert!(lock(&harness.context.slot).show.is_none());
        tokio::task::yield_now().await;
        assert!(lock(&harness.context.slot).failed_room_open_end.is_none());
        assert!(lock(&harness.context.slot).remembered_show().is_none());
        assert_eq!(web.end_calls.lock().unwrap().len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn overlapping_room_opens_cannot_replace_the_camera_owner() {
        let harness = harness(true);
        lock(&harness.context.slot).entitlement = talk_entitlement();
        *harness.context.web.create.lock().unwrap() =
            Some(Err(CloudApiError::Transport("create failed".into())));
        harness
            .context
            .web
            .create_delay_ms
            .store(1_000, Ordering::SeqCst);
        let first = harness
            .context
            .open_room(Some("bearer".into()), room_open_params(), false);
        tokio::pin!(first);
        assert!(futures_util::poll!(first.as_mut()).is_pending());
        let second = harness
            .context
            .open_room(Some("bearer".into()), room_open_params(), false)
            .await;
        assert!(second.unwrap_err().to_string().contains("already opening"));
        let resume = harness.context.resume_room(Some("bearer".into())).await;
        assert!(resume.unwrap_err().to_string().contains("already opening"));
        assert_eq!(
            harness.camera.lock().unwrap().as_slice(),
            &[crate::cloud_talk::CameraHandover::Lend]
        );
        assert!(first.await.is_err());
        assert_eq!(
            harness.camera.lock().unwrap().as_slice(),
            &[
                crate::cloud_talk::CameraHandover::Lend,
                crate::cloud_talk::CameraHandover::Return
            ]
        );
        assert!(
            lock(&harness.context.slot)
                .room_open_gate
                .clone()
                .try_lock_owned()
                .is_ok()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn node_room_open_keeps_its_socket_budget_after_slow_create() {
        let harness = harness(true);
        lock(&harness.context.slot).entitlement = talk_entitlement();
        *harness.context.web.create.lock().unwrap() = Some(Ok(created_talk()));
        harness
            .context
            .web
            .create_delay_ms
            .store(19_000, Ordering::SeqCst);
        let context = harness.context.clone();
        let started = tokio::time::Instant::now();
        let open = tokio::spawn(async move {
            context
                .open_room(Some("bearer".into()), room_open_params(), false)
                .await
        });
        let mut server = harness.context.connector.accept_within(21).await;
        assert_eq!(server.next_frame().await["t"], "hello");
        tokio::time::sleep(Duration::from_secs(4)).await;
        server.send(welcome_talk(false));
        assert!(open.await.unwrap().is_ok());
        assert!(started.elapsed() >= Duration::from_secs(23));
        assert!(harness.context.web.end_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn failed_room_cleanup_cannot_forget_a_newer_show() {
        let mut runtime = CloudShowRuntime::default();
        runtime.keep_remembering("sh_new");
        runtime.forget_failed_open_if_remembered("sh_old");
        assert_eq!(runtime.remembered_show(), Some("sh_new"));
    }

    fn stage_with_a_guest() -> crate::cloud_talk::CloudStage {
        serde_json::from_value(json!({
            "layout": "side-by-side",
            "onStage": ["host:sh_abc", "g_0123456789abcdefghijkl"],
            "hostShape": "rounded"
        }))
        .unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn a_held_managed_room_regains_control_after_sign_in_or_resume() {
        for resume in [false, true] {
            let harness = harness(true);
            managed_room(&harness).await;
            let web = harness.context.web.clone();
            harness
                .context
                .talk_go_live(Some("bearer".to_string()), destinations(), vec![])
                .await
                .unwrap();
            web.set_state(managed_talk_state(live_legs(), true, 1));
            web.fail_polls([CloudApiError::Unauthorized]);
            web.set_state(managed_talk_state(live_legs(), true, 1));
            wait_until(|| lock(&harness.context.slot).control_tx.is_none()).await;
            let mut current = managed_current("live");
            current.show.as_mut().unwrap().kind = "talk".to_string();
            web.current.lock().unwrap().push_back(Ok(current));
            let before_camera = harness.camera.lock().unwrap().len();
            let status = if resume {
                harness
                    .context
                    .resume_room(Some("fresh-bearer".to_string()))
                    .await
                    .unwrap()
            } else {
                harness
                    .context
                    .detect_current_show("fresh-bearer")
                    .await
                    .unwrap()
            };
            assert!(status.connected);
            assert!(status.room.is_some());
            assert_eq!(
                harness.camera.lock().unwrap().len(),
                before_camera,
                "the room keeps its camera"
            );
            assert_eq!(web.destination_bodies().len(), 1, "no destinations re-sent");
            harness
                .context
                .set_stage(stage_with_a_guest())
                .await
                .unwrap();
            harness.context.recording_start().await.unwrap();
            harness.context.legs_end_of(None).await.unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn end_livestream_invalidates_single_and_full_destination_recovery_retries() {
        for full_list in [false, true] {
            let harness = harness(true);
            managed_room(&harness).await;
            let web = harness.context.web.clone();
            harness
                .context
                .talk_go_live(Some("bearer".to_string()), destinations(), vec![])
                .await
                .unwrap();
            web.set_state(managed_talk_state(live_legs(), true, 1));
            wait_until(|| lock(&harness.context.slot).status().legs.len() == 2).await;
            web.managed
                .lock()
                .unwrap()
                .destinations_answers
                .push_back(Err(DestinationsFailure {
                    error: web_error(503, "cloud-media-unavailable"),
                    refused: Vec::new(),
                }));
            let mut state = managed_talk_state(live_legs(), true, 1);
            if full_list {
                state["legs"] = json!([]);
                state["destinationsSet"] = json!(false);
                state["restarts"] = json!(1);
            } else {
                state["legs"][0]["resend"] = json!(true);
            }
            web.set_state(state);
            // The failing first request is observed while virtual time is
            // still inside the one-second retry gap.
            wait_until(|| web.destination_bodies().len() == 2).await;
            harness.context.legs_end_of(None).await.unwrap();
            web.set_state(managed_talk_state(json!([]), true, 1));
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert_eq!(
                web.destination_bodies().len(),
                2,
                "no PUT follows End livestream, full_list={full_list}"
            );
            assert_eq!(web.managed.lock().unwrap().legs_ends.len(), 1);
            assert!(
                lock(&harness.context.slot)
                    .show
                    .as_ref()
                    .unwrap()
                    .destinations
                    .is_empty()
            );
        }
    }

    /// Plan 251: both screens reach `PUT …/stage`, with `screen` the first
    /// of them for a reader that knows only one.
    #[tokio::test(start_paused = true)]
    async fn a_managed_talk_show_sends_both_screens_of_a_two_screens_stage() {
        let harness = harness(true);
        managed_room(&harness).await;
        let web = harness.context.web.clone();
        let stage = json!({
            "layout": "screen-people",
            "onStage": ["host:sh_abc", "g_0123456789abcdefghijkl"],
            "screen": "g_0123456789abcdefghijkl",
            "screens": ["g_0123456789abcdefghijkl", "host:sh_abc"],
            "hostShape": "rounded"
        });
        let status = harness
            .context
            .set_stage(serde_json::from_value(stage.clone()).unwrap())
            .await
            .unwrap();
        assert_eq!(web.managed.lock().unwrap().stages, vec![stage.clone()]);
        // The status carries the stage as sent; the strict renderer contract
        // reads `screens` as an array, never `null`.
        let wire = serde_json::to_value(status.room.unwrap().stage).unwrap();
        assert_eq!(wire, stage);
    }

    const GUEST: &str = "g_0123456789abcdefghijkl";

    /// A guests answer that lists `guests` (plan 254).
    fn guests_answer(guests: &[&str]) -> crate::cloud_talk::GuestsAnswer {
        crate::cloud_talk::GuestsAnswer {
            cursor: "2026-11-20T10:00:00Z".to_string(),
            declined_count: 0,
            guests: guests
                .iter()
                .map(|guest| crate::cloud_talk::CloudRoomGuest {
                    guest_id: guest.to_string(),
                    name: "Ada".to_string(),
                    joined_at: "2026-11-20T09:59:00Z".to_string(),
                    muted: false,
                    screen_share_allowed: true,
                })
                .collect(),
            requests: Vec::new(),
        }
    }

    fn guests_poll_generation(harness: &Harness) -> u64 {
        lock(&harness.context.slot)
            .talk
            .as_ref()
            .unwrap()
            .poll_generation
    }

    /// Plan 254 D1 (F1): a guest who leaves a managed show comes off the
    /// stage, the spotlight and the screens, and `PUT …/stage` gets the
    /// stage without them, once. The web lists a guest until a Leave, a
    /// Remove or a Ban, so a guest who only dropped is still listed and
    /// keeps their place ("Back in a moment", plan 249 D12).
    #[tokio::test(start_paused = true)]
    async fn a_guest_who_leaves_a_managed_show_comes_off_the_stage_once() {
        let harness = harness(true);
        managed_room(&harness).await;
        let web = harness.context.web.clone();
        let context = harness.context.clone();
        let generation = guests_poll_generation(&harness);
        assert!(
            context
                .take_guests_answer(generation, guests_answer(&[GUEST]))
                .await
        );
        let stage = json!({
            "layout": "screen-people",
            "onStage": ["host:sh_abc", GUEST],
            "spotlight": GUEST,
            "screen": GUEST,
            "screens": [GUEST, "host:sh_abc"],
            "hostShape": "rounded"
        });
        context
            .set_stage(serde_json::from_value(stage.clone()).unwrap())
            .await
            .unwrap();
        // Still listed (their connection may have dropped; the managed
        // state lists the host alone): nothing is sent, the stage stays.
        assert!(
            context
                .take_guests_answer(generation, guests_answer(&[GUEST]))
                .await
        );
        assert_eq!(web.managed.lock().unwrap().stages, vec![stage.clone()]);
        assert_eq!(
            lock(&context.slot).status().room.unwrap().stage.on_stage,
            vec!["host:sh_abc".to_string(), GUEST.to_string()]
        );
        // Gone from the list: they left. One PUT, naming the host alone,
        // with the host's screen as the one screen.
        let emitted = harness.emitted.lock().unwrap().len();
        assert!(
            context
                .take_guests_answer(generation, guests_answer(&[]))
                .await
        );
        let left = json!({
            "layout": "screen-people",
            "onStage": ["host:sh_abc"],
            "screen": "host:sh_abc",
            "hostShape": "rounded"
        });
        assert_eq!(
            web.managed.lock().unwrap().stages,
            vec![stage.clone(), left.clone()]
        );
        assert!(harness.emitted.lock().unwrap().len() > emitted);
        let room = lock(&context.slot).status().room.unwrap();
        assert!(room.guests.is_empty());
        room.stage.validate().unwrap();
        assert_eq!(serde_json::to_value(&room.stage).unwrap(), left);
        // The answers after it send nothing more.
        for _ in 0..2 {
            assert!(
                context
                    .take_guests_answer(generation, guests_answer(&[]))
                    .await
            );
        }
        assert_eq!(web.managed.lock().unwrap().stages.len(), 2);
        // An answer for a room that is no longer this one changes nothing.
        assert!(
            !context
                .take_guests_answer(generation + 1, guests_answer(&[]))
                .await
        );
    }

    /// Plan 254 D1, the #1554 known-room rule: the first guests answer of a
    /// room (a restart, a resume) has no answer before it, so nobody has
    /// left yet, even when it lists nobody. Only a guest an answer listed
    /// can leave.
    #[tokio::test(start_paused = true)]
    async fn the_first_guests_answer_after_a_restart_takes_nobody_off_the_stage() {
        let harness = harness(true);
        managed_room(&harness).await;
        let web = harness.context.web.clone();
        let context = harness.context.clone();
        let generation = guests_poll_generation(&harness);
        context.set_stage(stage_with_a_guest()).await.unwrap();
        for _ in 0..2 {
            assert!(
                context
                    .take_guests_answer(generation, guests_answer(&[]))
                    .await
            );
        }
        assert_eq!(web.managed.lock().unwrap().stages.len(), 1);
        let talk = lock(&context.slot).talk.clone().unwrap();
        assert_eq!(talk.stage, stage_with_a_guest());
        assert!(talk.departed_guests.is_empty());
    }

    /// Plan 254 D1: a stage the cloud did not take after a guest left is
    /// owed, and goes again with the next guests answer; a guest who comes
    /// back may be brought on again.
    #[tokio::test(start_paused = true)]
    async fn a_stage_refused_after_a_guest_left_goes_again_with_the_next_answer() {
        let node = harness(true);
        let mut runner =
            crate::cloud_talk::open_talk_show_for_tests(&node.context.slot, "sh_talk", true);
        let context = node.context.clone();
        let generation = guests_poll_generation(&node);
        let with_guest: crate::cloud_talk::CloudStage = serde_json::from_value(json!({
            "layout": "spotlight",
            "onStage": ["host:sh_talk", GUEST, "g_bo"],
            "spotlight": GUEST
        }))
        .unwrap();
        assert!(
            context
                .take_guests_answer(generation, guests_answer(&[GUEST, "g_bo"]))
                .await
        );
        {
            let mut runtime = lock(&context.slot);
            let talk = runtime.talk.as_mut().unwrap();
            talk.stage = with_guest.clone();
            talk.stage_sent = true;
        }
        // Nobody left: no frame.
        assert!(runner.try_recv().is_err());
        // The guest leaves; the runner refuses the stage.
        let (taken, frame) = tokio::join!(
            context.take_guests_answer(generation, guests_answer(&["g_bo"])),
            async {
                runner
                    .recv()
                    .await
                    .expect("the stage")
                    .answer_for_tests(Some("busy"))
            }
        );
        assert!(taken);
        assert_eq!(frame["kind"], "stage.set");
        assert_eq!(frame["onStage"], json!(["host:sh_talk", "g_bo"]));
        assert!(frame.get("spotlight").is_none());
        assert!(
            lock(&context.slot)
                .talk
                .as_ref()
                .unwrap()
                .departed_stage_owed
        );
        // The next answer sends it again, and then it is settled.
        let (_, frame) = tokio::join!(
            context.take_guests_answer(generation, guests_answer(&["g_bo"])),
            async {
                runner
                    .recv()
                    .await
                    .expect("the stage again")
                    .answer_for_tests(None)
            }
        );
        assert_eq!(frame["onStage"], json!(["host:sh_talk", "g_bo"]));
        assert!(
            context
                .take_guests_answer(generation, guests_answer(&["g_bo"]))
                .await
        );
        assert!(runner.try_recv().is_err());
        // The guest is let in again: back on the list, and a stage that
        // names them stays as the host set it.
        assert!(
            context
                .take_guests_answer(generation, guests_answer(&[GUEST, "g_bo"]))
                .await
        );
        lock(&context.slot).talk.as_mut().unwrap().stage = with_guest.clone();
        assert!(
            context
                .take_guests_answer(generation, guests_answer(&[GUEST, "g_bo"]))
                .await
        );
        assert!(runner.try_recv().is_err());
        assert_eq!(lock(&context.slot).talk.as_ref().unwrap().stage, with_guest);
    }

    #[tokio::test(start_paused = true)]
    async fn a_managed_talk_show_opens_sets_its_stage_goes_live_and_ends_the_livestream() {
        let harness = harness(true);
        managed_room(&harness).await;
        let web = harness.context.web.clone();
        // The room is the show's: the camera was lent, nothing was fed, and
        // the create asked for a talk show.
        assert_eq!(
            web.create_kinds.lock().unwrap().as_slice(),
            &["talk".to_string()]
        );
        assert!(harness.camera.lock().unwrap()[0] == crate::cloud_talk::CameraHandover::Lend);
        {
            let status = lock(&harness.context.slot).status();
            assert_eq!(status.show.as_ref().unwrap().node_id, "livekit");
            assert_eq!(status.session_id, None);
            let room = status.room.unwrap();
            assert!(room.connected);
            assert!(!room.return_enabled);
            assert_eq!(room.participants.len(), 1);
        }

        // The stage: `PUT …/stage` with the frame's fields and nothing of
        // the frame itself.
        harness
            .context
            .set_stage(stage_with_a_guest())
            .await
            .unwrap();
        assert_eq!(
            web.managed.lock().unwrap().stages,
            vec![json!({
                "layout": "side-by-side",
                "onStage": ["host:sh_abc", "g_0123456789abcdefghijkl"],
                "hostShape": "rounded"
            })]
        );

        // Go Live: the destinations, with `replace`, and no local session.
        let status = harness
            .context
            .talk_go_live(
                Some("bearer".to_string()),
                destinations(),
                vec!["youtube".to_string(), "twitch".to_string()],
            )
            .await
            .unwrap();
        assert!(status.room.as_ref().unwrap().live);
        let bodies = web.destination_bodies();
        assert_eq!(bodies.len(), 1);
        assert_eq!(bodies[0]["replace"], true);
        assert_eq!(bodies[0]["destinations"].as_array().unwrap().len(), 2);
        web.set_state(managed_talk_state(live_legs(), true, 1));
        wait_until(|| lock(&harness.context.slot).status().legs.len() == 2).await;
        // The web has the stage, so it is not sent again.
        assert_eq!(web.managed.lock().unwrap().stages.len(), 1);

        // End livestream: `POST …/legs/end` with the addresses this
        // computer holds, cleared only after the answer. The room stays.
        let status = harness.context.legs_end_of(None).await.unwrap().status;
        assert_eq!(
            web.managed.lock().unwrap().legs_ends,
            vec![json!({ "destinations": [
                { "id": "youtube-main", "url": format!("rtmps://a.rtmp.youtube.com/live2/{YOUTUBE_KEY}") },
                { "id": "twitch-main", "url": format!("rtmp://live.twitch.tv/app/{TWITCH_KEY}") }
            ] })]
        );
        let room = status.room.unwrap();
        assert!(!room.live);
        assert_eq!(room.phase, crate::cloud_talk::CloudRoomPhase::Open);
        assert!(
            lock(&harness.context.slot)
                .show
                .as_ref()
                .unwrap()
                .destinations
                .is_empty()
        );
        // The state after it: no legs, and `destinationsSet` still true by
        // the host's choice. Nothing is sent again.
        let mut ended = managed_talk_state(json!([]), true, 1);
        ended["destinationsSet"] = json!(true);
        web.set_state(ended);
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(web.destination_bodies().len(), 1);
        assert_eq!(lock(&harness.context.slot).status().restart, None);

        // A second End livestream has nothing to name, and the web's refusal
        // reads as the runner's would.
        web.managed
            .lock()
            .unwrap()
            .route_errors
            .push_back(web_error(409, "cloud-legs-end-solo"));
        let error = harness.context.legs_end_of(None).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "Couldn't end the livestream: legs.end is for talk shows; a solo show ends with show.end. Try again, or close the room."
        );
        assert_eq!(web.managed.lock().unwrap().legs_ends[1], json!({}));

        // Close the room: `POST …/end`, and the camera comes back.
        harness
            .context
            .close_room(Some("bearer".to_string()))
            .await
            .unwrap();
        assert_eq!(*web.end_calls.lock().unwrap(), vec!["sh_abc".to_string()]);
        assert!(
            harness.camera.lock().unwrap().last()
                == Some(&crate::cloud_talk::CameraHandover::Return)
        );
        assert_eq!(lock(&harness.context.slot).phase(), CloudPhase::Off);
        // No key left the two bodies that carry them.
        for status in harness.emitted.lock().unwrap().iter() {
            let json = serde_json::to_string(status).unwrap();
            assert!(!json.contains(YOUTUBE_KEY) && !json.contains(TWITCH_KEY));
        }
    }

    // Plan 265: a stop named for a show that is no longer the room's sends
    // nothing and answers the status; the room's own show stops.
    #[tokio::test(start_paused = true)]
    async fn a_recording_stop_for_another_show_sends_nothing() {
        let harness = harness(true);
        managed_room(&harness).await;
        let web = harness.context.web.clone();
        harness.context.recording_start().await.unwrap();
        let status = harness
            .context
            .recording_stop_of(Some("sh_other"), None)
            .await
            .unwrap();
        assert_eq!(web.managed.lock().unwrap().recordings, vec![true]);
        assert_eq!(
            status.show.as_ref().map(|show| show.id.as_str()),
            Some("sh_abc")
        );
        harness
            .context
            .recording_stop_of(Some("sh_abc"), None)
            .await
            .unwrap();
        assert_eq!(web.managed.lock().unwrap().recordings, vec![true, false]);

        // The room closed before a named stop arrived: its show is gone, so
        // the status, not "The room is closed".
        harness
            .context
            .close_room(Some("bearer".to_string()))
            .await
            .unwrap();
        let status = harness
            .context
            .recording_stop_of(Some("sh_abc"), None)
            .await
            .unwrap();
        assert!(status.show.is_none());
        assert_eq!(web.managed.lock().unwrap().recordings, vec![true, false]);
        // Unnamed, a closed room is still refused.
        assert_eq!(
            harness
                .context
                .recording_stop_of(None, None)
                .await
                .unwrap_err()
                .to_string(),
            "The room is closed."
        );
    }

    // Plan 265: the room records again by the time a stop for its earlier
    // recording arrives. Nothing is sent; the running one's own stop works.
    #[tokio::test(start_paused = true)]
    async fn a_recording_stop_for_an_earlier_recording_sends_nothing() {
        let harness = harness(true);
        managed_room(&harness).await;
        let web = harness.context.web.clone();
        let run = || {
            lock(&harness.context.slot)
                .status()
                .recording
                .and_then(|recording| recording.run)
        };
        let heard = async |active: bool, expected: Option<u64>| {
            let mut state = managed_talk_state(json!([]), false, 0);
            state["recording"] = json!({ "active": active, "seconds": 1 });
            web.set_state(state);
            tokio::time::timeout(Duration::from_secs(60), async {
                while run().map(|run| run.number) != expected {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .expect("the room's recording is read");
        };
        heard(true, Some(1)).await;
        let earlier = run();
        heard(false, None).await;
        heard(true, Some(2)).await;

        let stop = |run| harness.context.recording_stop_of(Some("sh_abc"), run);
        let status = stop(earlier).await.unwrap();
        assert_eq!(status.recording.and_then(|recording| recording.run), run());
        assert!(web.managed.lock().unwrap().recordings.is_empty());
        stop(run()).await.unwrap();
        assert_eq!(web.managed.lock().unwrap().recordings, vec![false]);
    }

    /// A managed room on air to two platforms.
    async fn managed_room_on_air(harness: &Harness) {
        managed_room(harness).await;
        harness
            .context
            .talk_go_live(
                Some("bearer".to_string()),
                destinations(),
                vec!["youtube".to_string(), "twitch".to_string()],
            )
            .await
            .unwrap();
    }

    // Plan 265: End livestream answered for a show that is no longer the
    // room's sends nothing and leaves the one on air as it is.
    #[tokio::test(start_paused = true)]
    async fn ending_another_shows_livestream_sends_nothing() {
        let harness = harness(true);
        managed_room_on_air(&harness).await;
        let web = harness.context.web.clone();
        let generation = lock(&harness.context.slot)
            .destinations_generation
            .current();
        let end = harness.context.legs_end_of(Some("sh_other")).await.unwrap();
        assert_eq!(end.ended, None);
        let sent = serde_json::to_value(&end).unwrap();
        assert_eq!(sent.get("endedShowId"), None);
        assert!(end.status.room.as_ref().unwrap().live);
        assert!(web.managed.lock().unwrap().legs_ends.is_empty());
        {
            let runtime = lock(&harness.context.slot);
            assert_eq!(runtime.show.as_ref().unwrap().destinations.len(), 2);
            assert_eq!(
                runtime.destinations_generation.current(),
                generation,
                "its recovery is not stopped either"
            );
        }

        // Its own show ends as any End livestream does.
        let end = harness.context.legs_end_of(Some("sh_abc")).await.unwrap();
        assert_eq!(end.ended.as_deref(), Some("sh_abc"));
        let sent = serde_json::to_value(&end).unwrap();
        assert_eq!(sent["endedShowId"], "sh_abc");
        assert_eq!(sent["show"]["id"], "sh_abc", "beside the status's fields");
        assert!(!end.status.room.as_ref().unwrap().live);
        assert_eq!(web.managed.lock().unwrap().legs_ends.len(), 1);

        // The room closed first: the status, not "The room is closed".
        harness
            .context
            .close_room(Some("bearer".to_string()))
            .await
            .unwrap();
        let end = harness.context.legs_end_of(Some("sh_abc")).await.unwrap();
        assert_eq!(end.ended, None);
        assert_eq!(web.managed.lock().unwrap().legs_ends.len(), 1);
        assert_eq!(
            harness
                .context
                .legs_end_of(None)
                .await
                .unwrap_err()
                .to_string(),
            "The room is closed."
        );
    }

    // The room's show is replaced while End livestream is on the wire: the
    // answer, good or bad, settles nothing of the show that took its place.
    #[tokio::test(start_paused = true)]
    async fn the_answer_to_an_ended_livestream_never_settles_the_next_show() {
        for refused in [false, true] {
            let harness = harness(true);
            managed_room_on_air(&harness).await;
            let slot = harness.context.slot.clone();
            {
                let mut managed = harness.context.web.managed.lock().unwrap();
                managed.during_legs_end = Some(Box::new(move || {
                    lock(&slot).show.as_mut().unwrap().record.id = "sh_next".to_string();
                }));
                if refused {
                    managed
                        .route_errors
                        .push_back(web_error(409, "cloud-legs-end-solo"));
                }
            }
            let end = harness.context.legs_end_of(Some("sh_abc")).await;
            match end {
                Ok(end) => {
                    assert!(!refused);
                    assert_eq!(end.ended.as_deref(), Some("sh_abc"));
                    let sent = serde_json::to_value(&end).unwrap();
                    assert_eq!(sent["endedShowId"], "sh_abc");
                    assert_eq!(sent["show"]["id"], "sh_next");
                }
                Err(_) => assert!(refused),
            }
            let runtime = lock(&harness.context.slot);
            assert_eq!(runtime.show.as_ref().unwrap().destinations.len(), 2);
            let room = runtime.status().room.unwrap();
            assert!(room.live, "the next show stays on air");
            assert_eq!(room.message, None);
        }
    }

    // Wire section 2.6: Record is `POST …/recording`, and each refusal
    // reads as the node path's does for the same case (the runner acks
    // `recording.start` with its `problem`).
    #[tokio::test(start_paused = true)]
    async fn a_managed_talk_shows_record_maps_each_refusal_to_the_nodes_words() {
        let harness = harness(true);
        managed_room(&harness).await;
        let web = harness.context.web.clone();
        harness.context.recording_start().await.unwrap();
        harness.context.recording_stop_of(None, None).await.unwrap();
        assert_eq!(web.managed.lock().unwrap().recordings, vec![true, false]);

        let refuse =
            |error: CloudApiError| web.managed.lock().unwrap().route_errors.push_back(error);
        refuse(web_error(409, "cloud-recording-no-target"));
        assert_eq!(
            harness
                .context
                .recording_start()
                .await
                .unwrap_err()
                .to_string(),
            "Videorc Cloud did not start the recording: no-target"
        );
        refuse(web_error(409, "cloud-recording-solo"));
        assert_eq!(
            harness
                .context
                .recording_start()
                .await
                .unwrap_err()
                .to_string(),
            "Videorc Cloud did not start the recording: the cloud recording is for talk shows"
        );
        refuse(web_error(409, "cloud-recording-on-air"));
        assert_eq!(
            harness
                .context
                .recording_stop_of(None, None)
                .await
                .unwrap_err()
                .to_string(),
            "Videorc Cloud did not stop the recording: the recording shares the livestream's output; end the livestream first"
        );
        // A 503 is tried once more, 1 s later, then said by its code.
        let before = web.managed.lock().unwrap().recordings.len();
        refuse(web_error(503, "cloud-media-unavailable"));
        refuse(web_error(503, "cloud-media-unavailable"));
        assert_eq!(
            harness
                .context
                .recording_start()
                .await
                .unwrap_err()
                .to_string(),
            "Videorc Cloud did not start the recording: videorc.com answered 503 cloud-media-unavailable"
        );
        assert_eq!(web.managed.lock().unwrap().recordings.len(), before + 2);
        refuse(CloudApiError::Full);
        refuse(CloudApiError::Full);
        assert!(
            harness
                .context
                .recording_start()
                .await
                .unwrap_err()
                .to_string()
                .ends_with("Videorc Cloud is full right now.")
        );
        // The stage route's refusal is said by its code, never the web's words.
        refuse(web_error(422, "invalid-stage"));
        assert_eq!(
            harness
                .context
                .set_stage(stage_with_a_guest())
                .await
                .unwrap_err()
                .to_string(),
            "Videorc Cloud did not take the stage: videorc.com answered 422 invalid-stage"
        );
        // The state's recording block reaches the status as a node's does.
        let mut recording = managed_talk_state(json!([]), true, 0);
        recording["recording"] = json!({
            "active": true, "since": "2026-11-13T20:00:00.000Z", "seconds": 12, "bytes": 0,
            "orientations": ["horizontal"]
        });
        web.set_state(recording);
        wait_until(|| lock(&harness.context.slot).status().recording.is_some()).await;
        assert!(
            lock(&harness.context.slot)
                .status()
                .recording
                .unwrap()
                .active
        );
    }

    #[tokio::test(start_paused = true)]
    async fn managed_go_live_and_platform_patch_share_one_rpc_budget() {
        let harness = harness(true);
        managed_room(&harness).await;
        harness
            .context
            .web
            .destinations_delay_ms
            .store(18_000, Ordering::SeqCst);
        harness
            .context
            .web
            .patch_delay_ms
            .store(8_000, Ordering::SeqCst);
        let started = tokio::time::Instant::now();
        harness
            .context
            .talk_go_live(
                Some("bearer".to_string()),
                destinations(),
                vec!["youtube".to_string()],
            )
            .await
            .unwrap();
        assert!(started.elapsed() <= crate::cloud_control_web::CONTROL_INTENT_BUDGET);
        assert!(
            lock(&harness.context.slot)
                .show
                .as_ref()
                .unwrap()
                .handed_over
        );
    }

    fn overlay_png(width: u32, height: u32) -> String {
        use base64::Engine as _;
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(width, height, image::Rgba([200, 30, 30, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(png.into_inner())
    }

    /// The `set` events since `from`, as (slot, orientation, ttl, image id).
    fn overlay_sets(harness: &Harness, from: usize) -> Vec<(String, String, Option<u64>, String)> {
        harness.overlays.lock().unwrap()[from..]
            .iter()
            .filter_map(|event| {
                let json = serde_json::to_value(event).unwrap();
                (json["op"] == "set").then(|| {
                    (
                        json["slot"].as_str().unwrap().to_string(),
                        json["orientation"].as_str().unwrap().to_string(),
                        json["ttlSeconds"].as_u64(),
                        json["imageId"].as_str().unwrap().to_string(),
                    )
                })
            })
            .collect()
    }

    // Wire section 6.3: on a managed talk show an overlay is not an intent.
    // The backend hands it to the host's renderer (one small event, the
    // bytes by id), and hands the untimed ones over again when a program
    // page joins or the renderer's room connection comes up. A card with a
    // `ttl` is never sent twice, and a node show sends none of this.
    #[tokio::test(start_paused = true)]
    async fn a_managed_talk_shows_overlays_go_to_the_renderer_and_again_when_a_page_joins() {
        use crate::cloud_talk::{CloudOverlayOrientation, CloudOverlayRect, CloudOverlaySlot};
        let harness = harness(true);
        managed_room(&harness).await;
        let web = harness.context.web.clone();
        let context = &harness.context;
        let card_rect = CloudOverlayRect {
            x: 0.05,
            y: 0.7,
            w: 0.5,
            h: 0.2,
        };

        // A comment card, ten seconds: one event, with the facts of 6.3 and
        // no bytes. The bytes are there by its id.
        context
            .set_overlay(
                CloudOverlaySlot::Card,
                CloudOverlayOrientation::H,
                &overlay_png(64, 16),
                card_rect,
                Some(10),
            )
            .await
            .unwrap();
        {
            let events = harness.overlays.lock().unwrap();
            assert_eq!(events.len(), 1);
            let event = serde_json::to_value(&events[0]).unwrap();
            assert_eq!(event["op"], "set");
            assert_eq!(event["showId"], "sh_abc");
            assert_eq!(event["slot"], "card");
            assert_eq!(event["orientation"], "h");
            assert_eq!(
                event["rect"],
                json!({ "x": 0.05, "y": 0.7, "w": 0.5, "h": 0.2 })
            );
            assert_eq!(event["ttlSeconds"], 10);
            assert_eq!(event["mimeType"], "image/png");
            let image_id = event["imageId"].as_str().unwrap();
            assert!(!image_id.is_empty());
            assert_eq!(event.as_object().unwrap().len(), 8, "{event}");
            let (mime, bytes) = lock(&context.slot)
                .overlay_image(image_id)
                .expect("the card's bytes are held");
            assert_eq!(mime, "image/png");
            assert!(bytes.starts_with(b"\x89PNG"));
            assert!(lock(&context.slot).overlay_image("nope").is_none());
        }

        // A takeover, per output, untimed: no `ttlSeconds` key at all.
        for orientation in [CloudOverlayOrientation::H, CloudOverlayOrientation::V] {
            context
                .set_overlay(
                    CloudOverlaySlot::Takeover,
                    orientation,
                    &overlay_png(96, 54),
                    CloudOverlayRect::FULL,
                    None,
                )
                .await
                .unwrap();
        }
        let takeover = overlay_sets(&harness, 1);
        assert_eq!(takeover.len(), 2);
        assert_eq!(takeover[0].0, "takeover");
        assert_eq!(takeover[0].2, None);
        let untimed = serde_json::to_value(&harness.overlays.lock().unwrap()[1]).unwrap();
        assert!(untimed.get("ttlSeconds").is_none(), "{untimed}");
        // Nothing of it was an intent: no route was called.
        assert!(web.destination_bodies().is_empty());
        assert!(web.managed.lock().unwrap().stages.is_empty());

        // A program page joins: the takeover goes again, by the same ids,
        // and the card does not.
        let sent = harness.overlays.lock().unwrap().len();
        web.set_state(managed_talk_state(json!([]), false, 1));
        wait_until(|| harness.overlays.lock().unwrap().len() == sent + 5).await;
        assert_eq!(overlay_sets(&harness, sent), takeover);
        // The same count again says nothing new.
        web.set_state(managed_talk_state(json!([]), true, 1));
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!(harness.overlays.lock().unwrap().len(), sent + 5);

        // The renderer's room connection comes up (a reconnect): again.
        let sent = harness.overlays.lock().unwrap().len();
        context.report_client(crate::cloud_talk::RoomClientReportParams {
            state: crate::cloud_talk::CloudRoomClientState::Connected,
            detail: None,
        });
        assert_eq!(overlay_sets(&harness, sent), takeover);
        // Any other report sends nothing.
        let sent = harness.overlays.lock().unwrap().len();
        context.report_client(crate::cloud_talk::RoomClientReportParams {
            state: crate::cloud_talk::CloudRoomClientState::Reconnecting,
            detail: None,
        });
        assert_eq!(harness.overlays.lock().unwrap().len(), sent);

        // The takeover comes down on one output: a clear, its bytes gone,
        // and the next page to join gets the other output's alone.
        context
            .clear_overlay(CloudOverlaySlot::Takeover, CloudOverlayOrientation::H)
            .await
            .unwrap();
        let cleared =
            serde_json::to_value(harness.overlays.lock().unwrap().last().unwrap()).unwrap();
        assert_eq!(
            cleared,
            json!({ "op": "clear", "showId": "sh_abc", "slot": "takeover", "orientation": "h" })
        );
        assert!(lock(&context.slot).overlay_image(&takeover[0].3).is_none());
        let sent = harness.overlays.lock().unwrap().len();
        web.set_state(managed_talk_state(json!([]), true, 2));
        wait_until(|| harness.overlays.lock().unwrap().len() == sent + 5).await;
        assert_eq!(overlay_sets(&harness, sent), vec![takeover[1].clone()]);
        assert!(
            harness.overlays.lock().unwrap()[sent..]
                .iter()
                .any(|event| {
                    let event = serde_json::to_value(event).unwrap();
                    event["op"] == "clear"
                        && event["slot"] == "takeover"
                        && event["orientation"] == "h"
                }),
            "replay repairs a Hide that the page never received"
        );

        // An image over the page's 2 MiB: a full-frame picture with no
        // transparency leaves as a JPEG at its own size.
        use base64::Engine as _;
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let noise = image::RgbaImage::from_fn(1280, 720, |_, _| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let bytes = seed.to_le_bytes();
            image::Rgba([bytes[0], bytes[1], bytes[2], 255])
        });
        let mut heavy = std::io::Cursor::new(Vec::new());
        noise.write_to(&mut heavy, image::ImageFormat::Png).unwrap();
        let heavy = heavy.into_inner();
        assert!(heavy.len() > crate::cloud_talk::OVERLAY_MAX_BYTES);
        let sent = harness.overlays.lock().unwrap().len();
        context
            .set_overlay(
                CloudOverlaySlot::Takeover,
                CloudOverlayOrientation::H,
                &base64::engine::general_purpose::STANDARD.encode(heavy),
                CloudOverlayRect::FULL,
                None,
            )
            .await
            .unwrap();
        let fitted = serde_json::to_value(&harness.overlays.lock().unwrap()[sent]).unwrap();
        assert_eq!(fitted["mimeType"], "image/jpeg");
        let (_, bytes) = lock(&context.slot)
            .overlay_image(fitted["imageId"].as_str().unwrap())
            .unwrap();
        assert!(bytes.len() <= crate::cloud_talk::OVERLAY_MAX_BYTES);
        let decoded = image::load_from_memory(&bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1280, 720));

        // Closing the room drops what was up.
        context
            .close_room(Some("bearer".to_string()))
            .await
            .unwrap();
        assert!(lock(&context.slot).overlay_image(&takeover[1].3).is_none());

        // A node talk show: the socket's frame, and no event at all.
        let node = harness_remembering(true, None);
        let mut runner =
            crate::cloud_talk::open_talk_show_for_tests(&node.context.slot, "sh_talk", true);
        let set = node.context.set_overlay(
            CloudOverlaySlot::Takeover,
            CloudOverlayOrientation::H,
            "iVBORw0KGgo=",
            CloudOverlayRect::FULL,
            None,
        );
        let answer = async {
            let intent = runner.recv().await.expect("the runner's intent");
            intent.answer_for_tests(None)
        };
        let (sent, frame) = tokio::join!(set, answer);
        sent.unwrap();
        assert_eq!(frame["kind"], "overlay.set");
        node.context
            .report_client(crate::cloud_talk::RoomClientReportParams {
                state: crate::cloud_talk::CloudRoomClientState::Connected,
                detail: None,
            });
        assert!(node.overlays.lock().unwrap().is_empty());
    }

    // A managed talk show after a relaunch (wire sections 2.1 and 6.2): the
    // launch check holds it, Resume opens the room on web control with no
    // destination sent, and a web that reports no stage while this desktop
    // holds one gets it again.
    #[tokio::test(start_paused = true)]
    async fn a_managed_talk_show_is_resumed_and_its_stage_goes_again_when_the_web_lost_it() {
        let harness = harness(true);
        lock(&harness.context.slot).entitlement = talk_entitlement();
        let web = harness.context.web.clone();
        web.set_state(managed_talk_state(live_legs(), true, 1));
        let held = || {
            let created = created_managed_talk();
            CurrentShowResponse {
                on_air: None,
                show: Some(ShowRecord {
                    output_profile: None,
                    status: "live".to_string(),
                    ..created.show
                }),
                control: Some(created.control),
                ingest: Some(Vec::new()),
            }
        };
        web.current.lock().unwrap().push_back(Ok(held()));
        let status = harness.context.detect_current_show("bearer").await.unwrap();
        let show = status.show.as_ref().unwrap();
        assert_eq!(show.kind.as_deref(), Some("talk"));
        assert!(show.resumable);
        assert!(status.room.is_none());

        let status = harness
            .context
            .resume_room(Some("bearer".to_string()))
            .await
            .expect("the managed room resumes");
        let room = status.room.expect("the room is open again");
        assert_eq!(room.phase, crate::cloud_talk::CloudRoomPhase::Open);
        // The egress still pushes: on air, with its legs, and nothing sent.
        assert!(room.live);
        assert_eq!(status.legs.len(), 2);
        assert!(web.destination_bodies().is_empty());
        assert!(web.managed.lock().unwrap().stages.is_empty());
        assert_eq!(harness.context.connector.connects.load(Ordering::SeqCst), 0);
        assert!(harness.camera.lock().unwrap()[0] == crate::cloud_talk::CameraHandover::Lend);

        // The host sets a stage; the web has it.
        harness
            .context
            .set_stage(stage_with_a_guest())
            .await
            .unwrap();
        assert_eq!(web.managed.lock().unwrap().stages.len(), 1);
        web.set_state(managed_talk_state(live_legs(), true, 1));
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!(web.managed.lock().unwrap().stages.len(), 1);
        // The web reports no stage (its room was made again): it goes again.
        web.set_state(managed_talk_state(live_legs(), false, 1));
        wait_until(|| web.managed.lock().unwrap().stages.len() == 2).await;
        let stages = web.managed.lock().unwrap().stages.clone();
        assert_eq!(stages[0], stages[1]);
        // The return stays off on this show, whatever the room.
        let error = harness.context.set_return(true).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "The program return is not available on this show."
        );
    }

    // Wire section 13.2 (D10): a managed recording is segments and a
    // playlist of presigned URLs. The desktop fetches the playlist, writes
    // it to a private temporary file, remuxes with `-c copy`, and removes
    // the file however the remux ends. No URL reaches an error or a log
    // line, and nothing of the list's answer carries one to the renderer.
    #[tokio::test]
    async fn a_managed_recording_is_fetched_remuxed_and_its_playlist_removed() {
        use crate::cloud_control_web::{
            REMUX_PROTOCOL_WHITELIST, RemuxOutcome, download_segments_recording,
        };
        const SIGNATURE: &str = "X-Amz-Signature=presignedSECRETsignature";
        let playlist = format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n#EXTINF:2.0,\nhttps://storage.test/talk/u/sh_abc/h/tk_1/seg_00000.ts?{SIGNATURE}\n#EXT-X-ENDLIST\n"
        );
        let harness = harness(true);
        let web = harness.context.web.clone();
        {
            let mut managed = web.managed.lock().unwrap();
            managed.recording_list = json!({ "recordings": [
                { "id": "rec_managed", "showId": "sh_abc", "orientation": "h",
                  "startedAt": "2026-11-13T20:04:09.000Z", "expiresAt": "2099-12-13T20:04:09.000Z",
                  "seconds": 1800, "bytes": 123456789, "format": "segments",
                  "downloadUrl": "", "playlistUrl": format!("https://www.videorc.test/x?{SIGNATURE}") },
                { "id": "rec_node", "showId": "sh_old", "orientation": "v",
                  "startedAt": "2026-11-08T12:04:00.000Z", "expiresAt": "2099-12-08T12:04:00.000Z",
                  "seconds": 600, "bytes": 1000, "format": "mp4",
                  "downloadUrl": format!("https://www.videorc.test/d?{SIGNATURE}") }
            ] });
            managed
                .playlists
                .insert("rec_managed".to_string(), playlist.clone());
            managed
                .playlists
                .insert("rec_html".to_string(), "<html>sign in</html>".to_string());
        }
        // The list: the facts, and no URL of any kind.
        let recordings = harness
            .context
            .cloud_recordings(Some("bearer".to_string()))
            .await
            .unwrap();
        assert_eq!(recordings.len(), 2);
        assert_eq!(recordings[0].format.as_deref(), Some("segments"));
        let listed = serde_json::to_string(&recordings).unwrap();
        assert!(
            !listed.contains("Url") && !listed.contains(SIGNATURE),
            "{listed}"
        );
        assert_eq!(recordings[0].file_name(), "talk-2026-11-13-2004-h.mp4");
        assert_eq!(recordings[1].file_name(), "talk-2026-11-08-1204-v.mp4");

        let folder =
            std::env::temp_dir().join(format!("videorc-recording-test-{}", uuid::Uuid::new_v4()));
        let seen_playlist = Arc::new(StdMutex::new(None::<std::path::PathBuf>));

        // 1. A remux that works.
        let saved = {
            let seen = seen_playlist.clone();
            let expected = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n#EXTINF:2.0,\nsegment-000000.ts\n#EXT-X-ENDLIST\n".to_string();
            download_segments_recording(
                web.as_ref(),
                "bearer",
                &recordings[0],
                &folder,
                |args| async move {
                    let args: Vec<String> = args
                        .iter()
                        .map(|arg| arg.to_string_lossy().into_owned())
                        .collect();
                    // Streams copied, HTTPS segments allowed from a local
                    // playlist, nothing overwritten, and no URL in sight.
                    assert_eq!(
                        &args[..8],
                        [
                            "-hide_banner",
                            "-loglevel",
                            "error",
                            "-nostdin",
                            "-y",
                            "-protocol_whitelist",
                            REMUX_PROTOCOL_WHITELIST,
                            "-i"
                        ]
                    );
                    assert_eq!(&args[9..13], ["-c", "copy", "-movflags", "+faststart"]);
                    assert_eq!(&args[13..15], ["-f", "mp4"]);
                    assert_eq!(args.len(), 16);
                    assert!(args.iter().all(|arg| !arg.contains("://")), "{args:?}");
                    let playlist_path = std::path::PathBuf::from(&args[8]);
                    assert_eq!(std::fs::read_to_string(&playlist_path).unwrap(), expected);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt as _;
                        let mode = std::fs::metadata(&playlist_path)
                            .unwrap()
                            .permissions()
                            .mode();
                        assert_eq!(mode & 0o777, 0o600, "only this user reads the playlist");
                    }
                    *seen.lock().unwrap() = Some(playlist_path);
                    std::fs::write(args.last().unwrap(), b"mp4").unwrap();
                    Ok(RemuxOutcome {
                        success: true,
                        stderr: String::new(),
                    })
                },
            )
            .await
            .unwrap()
        };
        assert_eq!(saved, folder.join("talk-2026-11-13-2004-h.mp4"));
        assert_eq!(std::fs::read(&saved).unwrap(), b"mp4");
        let temporary = seen_playlist.lock().unwrap().take().unwrap();
        assert!(!temporary.exists(), "the playlist is removed on success");
        assert_eq!(
            web.managed.lock().unwrap().playlist_calls,
            vec!["rec_managed".to_string()]
        );

        // 2. A remux that fails, and names a presigned URL as it does: the
        //    playlist and the half-written MP4 are gone, and the error has
        //    no URL in it. The name already taken is not overwritten.
        let seen = seen_playlist.clone();
        let error = download_segments_recording(
            web.as_ref(),
            "bearer",
            &recordings[0],
            &folder,
            |args| async move {
                *seen.lock().unwrap() = Some(std::path::PathBuf::from(&args[8]));
                assert!(args.last().unwrap().to_string_lossy().ends_with(".part"));
                std::fs::write(args.last().unwrap(), b"half").unwrap();
                Ok(RemuxOutcome {
                    success: false,
                    stderr: format!(
                        "[https @ 0x1] HTTP error 403 Forbidden\n[hls @ 0x2] Failed to open segment 0 of playlist 0: https://storage.test/talk/u/sh_abc/h/tk_1/seg_00000.ts?{SIGNATURE}\nError opening input files: Server returned 403 Forbidden (access denied)\n"
                    ),
                })
            },
        )
        .await
        .unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("FFmpeg could not make the MP4"), "{text}");
        assert!(text.contains("403 Forbidden"), "{text}");
        assert!(
            !text.contains(SIGNATURE) && !text.contains("storage.test"),
            "{text}"
        );
        let temporary = seen_playlist.lock().unwrap().take().unwrap();
        assert!(!temporary.exists(), "the playlist is removed on failure");
        assert!(!folder.join("talk-2026-11-13-2004-h (2).mp4").exists());
        assert_eq!(std::fs::read(&saved).unwrap(), b"mp4");

        // 3. An answer that is not a playlist: nothing is written or run.
        let html = crate::cloud_control_web::CloudRecordingItem {
            id: "rec_html".to_string(),
            ..recordings[0].clone()
        };
        let error = download_segments_recording(
            web.as_ref(),
            "bearer",
            &html,
            &folder,
            |_args| async move {
                Err::<RemuxOutcome, std::io::Error>(std::io::Error::other("nothing to remux"))
            },
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("playlist"), "{error}");

        // 4. Through the RPC's own path: a node recording is not remuxed
        //    here, an id that left the account is said, a signed-out
        //    desktop is refused, and an FFmpeg that is not there leaves no
        //    playlist behind.
        let (_held, cancelled) = watch::channel(false);
        let download = |id: &'static str, bearer: Option<&'static str>| {
            harness.context.perform_cloud_recording_download(
                bearer.map(str::to_string),
                id,
                "videorc-ffmpeg-that-is-not-here".to_string(),
                folder.clone(),
                crate::cloud_control_web::DownloadControl {
                    job_id: uuid::Uuid::new_v4().to_string(),
                    cancelled: cancelled.clone(),
                    progress: Arc::new(|_, _| {}),
                },
                crate::storage::Database::open_in_memory_for_tests(),
            )
        };
        let error = download("rec_node", Some("bearer")).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "This recording downloads from your account on videorc.com."
        );
        assert!(download("rec_gone", Some("bearer")).await.is_err());
        assert!(download("rec_managed", None).await.is_err());
        let error = download("rec_managed", Some("bearer")).await.unwrap_err();
        assert!(
            error.to_string().contains("FFmpeg could not be started"),
            "{error}"
        );
        let leftovers: Vec<_> = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("videorc-recording-")
                    && entry.file_name().to_string_lossy().ends_with(".m3u8")
            })
            .filter(|entry| {
                std::fs::read_to_string(entry.path()).is_ok_and(|text| text.contains(SIGNATURE))
            })
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = std::fs::remove_dir_all(&folder);
    }
}

#[cfg(test)]
mod external_talk_end_tests {
    use super::external_talk_end_reason;
    #[test]
    fn external_end_is_distinct_from_this_apps_end() {
        assert_eq!(
            external_talk_end_reason(Some("host-ended".into()), true, false).as_deref(),
            Some("ended-elsewhere")
        );
        assert_eq!(
            external_talk_end_reason(Some("host-ended".into()), true, true).as_deref(),
            Some("host-ended")
        );
        assert_eq!(
            external_talk_end_reason(Some("max-show".into()), true, false).as_deref(),
            Some("max-show")
        );
    }
}
