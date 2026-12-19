//! Plan 220 S3.5a: the Livestream page's rules (`components/tabs/streaming-tab.tsx`
//! and `components/streaming/`), as data the app hands the window.
//!
//! - [`copy`]: the page's words, byte for byte.
//! - [`accounts`]: the platform accounts on the wire, the account's one
//!   status, the permissions row and the connect scopes.
//! - [`targets`]: the destinations in the capture config, the renderer's
//!   patch rules, readiness and the stream quality.
//! - [`setup`]: Setup as a view (the notices, each destination card, the
//!   key fields, the sign-in, Output quality) and the questions it asks.
//! - [`chat_commands`] (S3.2f): plan 226's chat commands, the editor's rules
//!   and the Stream Manager's `!` rules.
//! - [`on_air`]: the destinations' facts on air (each leg's word, the
//!   stream's health, the quality line), which the Studio's Session section
//!   reads, with Videorc Cloud's show and the stream [`watchdog`]'s top
//!   alert.
//!
//! - [`plan`]: the stream output plan (each leg's quality, the shared or
//!   separate encode) and the output check's request.
//! - [`ready`]: Ready to go live, the Go Live panel's checklist.
//! - [`details`]: Stream details' draft and its checks.
//! - [`discord`]: Destinations → Discord.
//! - [`golive`]: the Go Live dialog as data and its confirm gate, with
//!   [`go_live_copy`]'s words, [`go_live_privacy`]'s privacy step and
//!   [`captions_preflight`]'s captions rules.
//! - [`lifecycle`]: each platform's prepare, start and end steps, with
//!   [`lifecycle_copy`]'s status lines; [`platform_owner`]: who owns the
//!   cleanup; [`cloud_provider`]: the cloud's leg as Go Live and the
//!   cleanup wait for it.
//! - [`watchdog_section`]: Destinations → Watchdog, the checks and where
//!   alerts reach you.
//! - [`stream_report`]: Destinations → After the stream, the stream report
//!   email and the saved streams.
//!
//! Plan 260 S1.6c lands this area in parts, caught up with Electron: the
//! destinations; the Go Live dialog, the output plan, Ready to go live and
//! Stream details (this part); then Upcoming and the schedule, the Studio's
//! drivers, and Videorc Cloud.
//!
//! The platform accounts themselves live in the Studio
//! ([`crate::studio::Studio::platforms`]), which reads them on each
//! connection and on `platformAccounts.changed`, and runs every action
//! (connect, disconnect, the stream key through the backend's secrets).

pub mod accounts;
pub mod captions_preflight;
pub mod chat_commands;
pub mod cloud_outputs;
pub mod cloud_provider;
pub mod cloud_show;
pub mod cloud_status;
pub mod cloud_view;
pub mod copy;
pub mod details;
pub mod discord;
pub mod format;
pub mod go_live_copy;
pub mod go_live_output;
pub mod go_live_privacy;
pub mod golive;
pub mod lifecycle;
pub mod lifecycle_copy;
pub mod on_air;
pub mod plan;
pub mod platform_owner;
pub mod ready;
pub mod scheduled;
pub mod scheduled_copy;
pub mod session_output;
pub mod setup;
pub mod start_notices;
pub mod stream_report;
pub mod talk_show_outputs;
pub mod targets;
pub mod time_zones;
pub mod watchdog;
pub mod watchdog_history;
pub mod watchdog_notify;
pub mod watchdog_section;
pub mod x_categories;
pub mod x_live_edit;

use accounts::{
    AccountValidation, PlatformAccount, ProviderCredentials, XCapability, YouTubeChannel,
};

/// `platformAccounts.changed`: the whole list.
pub const ACCOUNTS_CHANGED_EVENT: &str = "platformAccounts.changed";
/// S3.5c: a provider sign-in's answer (`platformAccounts.oauth.callback`).
pub const OAUTH_CALLBACK_EVENT: &str = "platformAccounts.oauth.callback";
/// S3.5c: YouTube's shared quota (`youtube.quota`, plan 094).
pub const YOUTUBE_QUOTA_EVENT: &str = "youtube.quota";

/// The backend methods the page calls.
pub mod methods {
    pub const ACCOUNTS_LIST: &str = "platformAccounts.list";
    pub const ACCOUNTS_VALIDATE: &str = "platformAccounts.validate";
    pub const PROVIDER_CREDENTIALS: &str = "platformAccounts.oauth.providerCredentials";
    pub const OAUTH_START_PROVIDER: &str = "platformAccounts.oauth.startProvider";
    pub const DISCONNECT: &str = "platformAccounts.disconnect";
    pub const YOUTUBE_CHANNELS: &str = "platformAccounts.youtube.channels";
    pub const YOUTUBE_SELECT_CHANNEL: &str = "platformAccounts.youtube.selectChannel";
    pub const X_CAPABILITY: &str = "streamTargets.x.capability";
    /// X's live categories for the Stream details picker (plan 260 L2).
    pub const X_LIVE_CATEGORIES: &str = "streamTargets.x.liveCategories";
    /// Live on X: a new title or category for the broadcast on air.
    pub const X_UPDATE_BROADCAST: &str = "streamTargets.x.updateBroadcast";
    pub const X_START_LIVE_AUTHORIZATION: &str = "streamTargets.x.startLiveAuthorization";
    pub const MANUAL_KEY_STORE: &str = "streamTargets.manualKey.store";
    pub const MANUAL_KEY_RESTORE: &str = "streamTargets.manualKey.restorePrevious";
    pub const MANUAL_KEY_INSPECT: &str = "streamTargets.manualKey.inspect";
    pub const METADATA_GET: &str = "streamTargets.metadata.get";
    pub const METADATA_UPDATE: &str = "streamTargets.metadata.update";
    pub const METADATA_VALIDATE: &str = "streamTargets.metadata.validate";
    pub const TWITCH_SEARCH_CATEGORIES: &str = "streamTargets.twitch.searchCategories";
    pub const KICK_SEARCH_CATEGORIES: &str = "streamTargets.kick.searchCategories";
    pub const TOPOLOGY_PROBE: &str = "stream.output.topology.probe";
    // S3.5c: Go Live.
    pub const CONFIRMATION_VALIDATE: &str = "streamTargets.confirmation.validate";
    pub const YOUTUBE_PREPARE: &str = "streamTargets.youtube.prepare";
    pub const YOUTUBE_STREAM_STATUS: &str = "streamTargets.youtube.streamStatus";
    pub const YOUTUBE_TRANSITION: &str = "streamTargets.youtube.transition";
    pub const TWITCH_PREPARE: &str = "streamTargets.twitch.prepare";
    pub const KICK_PREPARE: &str = "streamTargets.kick.prepare";
    pub const TWITCH_APPLY_METADATA: &str = "streamTargets.twitch.applyMetadata";
    pub const KICK_APPLY_METADATA: &str = "streamTargets.kick.applyMetadata";
    pub const X_PREPARE: &str = "streamTargets.x.prepare";
    pub const X_PUBLISH: &str = "streamTargets.x.publish";
    pub const X_END: &str = "streamTargets.x.end";
    pub const SCHEDULED_GET: &str = "scheduledStreams.get";
    pub const YOUTUBE_QUOTA_STATUS: &str = "youtube.quota.status";
    pub const SCHEDULED_OPERATION: &str = "scheduledStreams.operation";
    /// S3.2f: X chat after the X broadcast goes live (`liveChat.x.start`).
    pub const X_CHAT_START: &str = "liveChat.x.start";
}

/// The platform accounts and what the cards read beside them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlatformsState {
    pub accounts: Vec<PlatformAccount>,
    pub validations: Vec<AccountValidation>,
    pub credentials: Vec<ProviderCredentials>,
    pub youtube_channels: Vec<YouTubeChannel>,
    pub youtube_channels_loading: bool,
    pub x_capability: Option<XCapability>,
    pub x_capability_loading: bool,
    /// X's live categories once X Live can go live (`loadXLiveCategories`).
    pub x_live_categories: Vec<x_categories::XLiveCategory>,
    pub x_live_categories_status: x_categories::XLiveCategoriesStatus,
    /// The list has been read on this connection.
    pub loaded: bool,
    /// The saved keys whose hint was asked for on this connection
    /// (`streamTargets.manualKey.inspect`, once each).
    pub hints_asked: Vec<String>,
    /// S3.5c: YouTube's API is paused until then (`youtube.quota`'s
    /// `pausedUntil`, plan 094).
    pub youtube_quota_paused_until: Option<String>,
}

impl PlatformsState {
    pub fn account(&self, platform: &str) -> Option<&PlatformAccount> {
        self.accounts.iter().find(|a| a.platform == platform)
    }
    pub fn validation(&self, platform: &str) -> Option<&AccountValidation> {
        self.validations.iter().find(|v| v.platform == platform)
    }
    pub fn credentials(&self, platform: &str) -> Option<&ProviderCredentials> {
        self.credentials.iter().find(|c| c.platform == platform)
    }
}

/// Debug-only smoke seed for deterministic category search responses
/// (`studio-destinations-parity-seed`, `P753`-`P757`).
#[cfg(debug_assertions)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SmokeCategorySearchSeed {
    /// When true, `search_categories` stays pending ("Searching…").
    pub pending: bool,
    /// Candidate `(id, name)` pairs filtered case-insensitively by query.
    pub results: Vec<(String, String)>,
}

/// Debug-only smoke seed for deterministic Discord announcements states
/// (`studio-discord-parity-seed`, `P877`-`P895`).
#[cfg(debug_assertions)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SmokeDiscordParityOverride {
    /// Intercepts Discord save/remove/test/update locally so no real webhook
    /// network traffic is ever sent.
    pub mock_actions: bool,
    /// Forces the `"Changes apply to your next stream."` live notice (`P894`).
    pub session_active: bool,
    /// Forces the `"Connecting…"` pending label on Connect (`P880`).
    pub connecting: bool,
}

/// Debug-only smoke seed for deterministic Live on X and X Category parity
/// states (`studio-destinations-parity-seed`, `P1560`-`P1561`, `P1563`-`P1566`).
#[cfg(debug_assertions)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SmokeXLiveParityOverride {
    pub broadcast_id: String,
    pub account_id: Option<String>,
    /// Forces the `"Updating…"` pending state (`P1563`).
    pub pending: bool,
    /// Forces a failure line (`P1566`).
    pub failure: Option<String>,
    /// Local response for `update_x_broadcast` so no real X API call runs.
    pub update_result: Option<Result<x_live_edit::XBroadcastUpdated, String>>,
    /// Local response for `load_x_live_categories` ("Try again" button, `P1561`).
    pub retry_categories: Option<Vec<x_categories::XLiveCategory>>,
}

/// One platform's category search: its results (id, name), whether it is
/// still running, and what was searched.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CategorySearch {
    pub results: Vec<(String, String)>,
    pub pending: bool,
    pub searched: Option<String>,
}

impl DetailsState {
    /// `platform`'s category search, empty when it has none yet.
    pub fn category_search(&self, platform: &str) -> CategorySearch {
        self.category_searches
            .get(platform)
            .cloned()
            .unwrap_or_default()
    }
}

/// S3.5b: Stream details, the output check and Discord, apart from the
/// snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DetailsState {
    /// The draft as edited (the backend's until the first edit).
    pub draft: Option<details::MetadataDraft>,
    pub validation: Option<details::Validation>,
    pub save_pending: bool,
    /// Each platform's category search (Twitch and Kick each own one, so
    /// both pickers can be open in "Details for each destination").
    pub category_searches: std::collections::BTreeMap<String, CategorySearch>,
    /// The output check (`stream.output.topology.probe`): the request's
    /// key, and its answer or failure.
    pub topology: ready::Topology,
    pub discord: Option<discord::Snapshot>,
    pub discord_preview: Option<discord::Preview>,
    pub discord_error: Option<String>,
    /// The announcement failure already toasted (`discordFailureToastedAt`).
    pub discord_toasted_at: Option<String>,
    #[cfg(debug_assertions)]
    pub smoke_category_search: Option<SmokeCategorySearchSeed>,
    #[cfg(debug_assertions)]
    pub smoke_thumbnail_error: Option<String>,
    #[cfg(debug_assertions)]
    pub smoke_discord: Option<SmokeDiscordParityOverride>,
    #[cfg(debug_assertions)]
    pub smoke_x_live: Option<SmokeXLiveParityOverride>,
    /// Debug-only parity seed (`livestreamingLocked`): the plan Destinations
    /// reads, Basic with Livestreaming off, so P684's lock can be proven.
    #[cfg(debug_assertions)]
    pub smoke_entitlements: Option<videorc_protocol::EntitlementsSnapshot>,
    /// A fake sign-in page `start_platform_sign_in` answers without the
    /// backend (first run's browser wait, P1484): no provider is asked.
    #[cfg(debug_assertions)]
    pub smoke_oauth_url: Option<String>,
}
