//! The Studio's state and view-models without a UI (plan 260 S1.6a, L7),
//! from `videorc-rust`'s app-core Studio, caught up with today's
//! `apps/desktop/src/renderer/src/hooks/use-studio.tsx`.
//!
//! S1.6a lands this area in parts:
//!
//! - [`session`]: the session state machine (idle, starting, recording,
//!   live, stopping, failed), the start and stop flows' pure halves, the
//!   stop door and the failure notices.
//! - [`latency`]: the record click-to-status samples.
//! - [`settings`]: the persisted UI settings (`UiSettingsCache`, the write
//!   journal, `StudioSettings` from `videorc.settings`), with
//!   [`capture_config`] (`lib/capture.ts`'s loader, repairs and writer),
//!   [`families`] (every other key family), [`camera_background`] (plan
//!   258's normalizers), [`js_value`] (JavaScript's value rules the loaders
//!   need) and [`ui_local`] (this device's conveniences). The wire shapes
//!   are `videorc_protocol::ui_settings`.
//! - [`health`] and [`health_page`]: `health.ping`, the health events and
//!   the Health page's telemetry, checks, verdict and metric groups, with
//!   [`virtual_camera`] (Videorc Camera's words) and [`timecode`]
//!   (`shared/timecode.ts`).
//! - [`start_blocked_copy`] and [`support_bundle_copy`]: the start's and
//!   the support bundle's words. The session's toasts are
//!   [`crate::notices`], a failed action's words [`crate::user_error`].
//! - [`preview_scene`]: the scene reload rule L1's preview feed reads (S1.6s,
//!   L4), and its Studio half (`preview_scene_request`, the camera's look
//!   on the layout).
//! - [`sources`]: the devices and the committed scene as the backend reports
//!   them; [`source_selection`] the pickers, the builders and the reconcile;
//!   [`live_sources`] and [`source_actions`] (S1.6b part 5a) a pick, idle or
//!   inside a session, on plan 231's scenes; [`sources_section`] (the
//!   Studio's Sources mirror), [`sources_page`] and [`camera_low_light`]
//!   (part 5b) their views; [`audio_section`], [`sources_audio`],
//!   [`audio_mixer`], [`audio_actions`], [`audio_levels`] and
//!   [`takeover_microphone`] (part 5c) the microphone and System audio,
//!   with [`live_audio`] (part 5d) the running session's live audio sync.
//! - The Session section (part 6a): [`transport`] (the status words, the
//!   status bar's clock, Record's and Go Live's states, the stop control),
//!   [`inspector`] (why a start waits and where it is fixed, the Session
//!   facts and notices) and [`captions_readiness`] (a Go Live's captions);
//!   [`recordings_folder`] (part 6b) where recordings go, whose capability
//!   every start carries; [`clips`] and [`clips_ring`] (part 5) the Clips
//!   ring's rules and controller, which `clips_actions` (part 6c) drives
//!   from here (the snapshot's [`clips_ring::ClipsView`]).
//! - [`scenes`] (S1.6b): plan 231's scene library as the Studio holds it,
//!   read once the settings snapshot is in (the #1706 repair, the v1
//!   migration, the working setup over the capture config, the scene on
//!   stream), named on the main display, and its edits; [`scene_switch`]
//!   (part 3b) switches them (`requestLayoutTransaction`, the saved scene
//!   apply, a layout on the scene on stream, the delete flow).
//! - [`backend`]: the requests the Studio makes, as a trait, so the driver
//!   runs against a scripted fake in tests and the typed client in the app.
//! - [`Studio`]: the driver. It takes the typed client's events, runs the
//!   renderer's bootstrap on every connection (health, devices, status,
//!   scene and settings in parallel, then the recovery of a session that ran
//!   while the Studio was away, then Health's reads), applies events to the
//!   state, and offers the user's intents (Record, Go Live, Stop with its
//!   question, the microphone mute, settings writes, Hide from stream's
//!   capture filter, the support bundle). The whole state is one
//!   [`StudioSnapshot`] behind a `watch`; what the UI must *do* arrives as
//!   [`SessionEffect`]s, and the toasts as [`NoticeCommand`]s.
//!
//! The other areas join the driver as they land (S1.6b to S1.6e): each adds
//! its state to the snapshot, its events to [`STUDIO_EVENTS`] and its reads
//! to the bootstrap. Nothing here knows the UI framework.

pub mod agent;
pub(crate) mod agent_camera;
mod agent_go_live;
pub(crate) mod agent_notes;
mod agent_prepare;
mod agent_scene;
pub(crate) mod agent_scene_edit;
mod agent_settings;
pub mod agent_surface;
mod agent_tools;
pub mod audio_actions;
pub mod audio_levels;
pub mod audio_mixer;
pub mod audio_section;
pub mod backend;
pub mod backgrounds;
pub mod blind_spots;
pub mod camera_background;
pub mod camera_background_art;
pub mod camera_background_frames;
pub mod camera_background_migration;
pub mod camera_background_view;
pub mod camera_frame_rate;
pub mod camera_low_light;
pub mod camera_sync;
pub mod cameras;
pub mod captions_readiness;
pub mod capture_config;
pub mod chat_commands_store;
pub mod chat_overlay;
pub mod clips;
mod clips_actions;
pub mod clips_ring;
pub mod cloud;
pub mod cloud_clips;
pub mod cloud_iso;
pub mod cloud_program_health;
pub mod dashboard;
mod entitlements_feed;
pub mod families;
pub mod fixed_picture;
pub mod focus_zoom;
pub mod follow_runner;
pub mod gallery_show_stage;
pub mod go_live;
pub mod health;
pub mod health_page;
pub mod inspector;
pub mod js_value;
pub mod latency;
pub mod launch_captures;
pub mod linux_desktop;
pub mod live_audio;
pub mod live_chat;
pub mod live_sources;
pub mod local_storage_import;
pub mod models;
pub mod moderation;
pub mod output_quality;
pub mod owed_check;
pub mod performance_check;
mod platform_lifecycle;
mod platforms;
pub mod point;
pub mod preview_scene;
pub mod preview_startup;
pub mod program_avatar;
pub mod program_graphics;
pub mod recordings_folder;
mod recordings_folder_actions;
pub mod remote;
mod remote_actions;
pub mod remote_app;
pub mod remote_lists;
pub mod remote_room;
pub mod remote_screens;
pub mod room_background;
pub mod room_frames;
pub mod room_media;
pub mod room_presentation;
pub mod room_scene;
pub mod room_screen_source;
pub mod scene_editor;
pub mod scene_on_stream;
pub mod scene_switch;
pub mod scenes;
pub mod scenes_section;
pub mod scheduled;
pub mod screen_privacy_press;
pub mod screen_views;
pub mod session;
mod session_camera;
pub mod settings;
pub mod source_actions;
pub mod source_selection;
pub mod sources;
pub mod sources_audio;
pub mod sources_page;
pub mod sources_section;
pub mod srt_input;
mod stream_details;
mod talk_show_start;
pub mod warm_microphone;
#[cfg(debug_assertions)]
pub use stream_details::{SmokeDestinationsParitySeed, SmokeDiscordParitySeed};
pub mod countdown;
pub mod stream_report_store;
pub mod takeover_microphone;
pub mod takeover_mute;
#[cfg(test)]
pub(crate) mod test_support;
pub mod timecode;
pub mod transport;
pub mod ui_local;
mod vertical_leg;
pub mod vertical_stream;
pub mod video_takeover;
pub mod virtual_camera;
pub mod watchdog_alerts;
pub mod watchdog_settings;

pub use platforms::BROWSER_APPROVAL_TOAST_ID;
pub use stream_details::{DISCORD_FAILURE_ID, METADATA_CHANGED_EVENT};

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast, watch};
use videorc_protocol::streaming::StreamingSettings;
use videorc_protocol::{
    ClipMarkedEvent, LayoutSettings, OutputSettings, PreviewScreenStartParams, PreviewScreenState,
    PreviewScreenStatus, RecordingFinalizationEvent, RecordingState, RecordingStatus,
    ReplaySaveFailedEvent, ReplaySavedEvent, ReplayStateEvent, SessionDetailListParams,
    SessionListParams, SessionPurpose, SessionStopParams, SourceSelection, StartSessionParams,
    VideoSettings,
};

use videorc_protocol::ui_settings::{UiSettingsGetParams, UiSettingsSnapshot};

pub use backend::StudioBackend;
pub use capture_config::CaptureConfigView;
pub use families::UiFamilies;
pub use health::{
    HealthSummary, HealthTelemetry, HealthTone, RECORDING_STOP_FINALIZE_OVERRUN_CODE,
};
pub use latency::{LatencyKind, RecordLatency};
pub use recordings_folder_actions::OutputAuthorizer;
pub use session::{
    RecordingFailedNotice, SessionActivity, SessionEffect, SessionPhase, SessionStartFailure,
    SessionStartFailureKind, SessionStartIntent, SessionState, StopConfirmation, StopExit,
    StopOrigin, StopRequest, StopTarget, session_is_replay_only,
};
pub use settings::{
    CaptureConfig, SettingWrite, SettingsJournal, StudioSettings, UiSettingsCache, keys,
};
pub use sources::{SelectionProblem, SourcesState};

use crate::client::{BackendEvent, RpcError};
use crate::log::Logger;
use crate::notices::{
    self, MicrophoneNotice, NoticeCommand, RuntimeRecovery, SessionContext, SessionNotices,
    StreamTargetsSnapshot,
};

/// `lib/start-blocked-copy.ts`: why a start waits, in the streamer's words
/// (plan 174 B-22).
pub mod start_blocked_copy {
    /// `connectionBlockedReason('waiting' | 'connecting')`.
    pub const ENGINE_STARTING: &str = "Starting Videorc's capture engine…";
    /// `connectionBlockedReason` for every other non-connected status.
    pub const RECONNECTING: &str = "Videorc is reconnecting. Try again in a moment.";
    /// `START_BLOCKED_COPY.sessionRunning`.
    pub const SESSION_RUNNING: &str = "A recording or livestream is already running.";
    /// `START_BLOCKED_COPY.noOutput`.
    pub const NO_OUTPUT: &str = "Turn on Save local recording in Output, or go live.";
    /// `START_BLOCKED_COPY.destinationSetup` (#1357: the page is
    /// Destinations): a destination on that is not ready to start.
    pub const DESTINATION_SETUP: &str =
        "Finish setting up your destination in Destinations before you go live.";
    /// `START_BLOCKED_COPY.noDestination`: a livestream with no destination
    /// turned on.
    pub const NO_DESTINATION: &str = "Turn on a destination in Destinations before you go live.";
    /// `START_BLOCKED_COPY.checkingRecorder`.
    pub const CHECKING_RECORDER: &str = "Checking the recorder…";
    /// `START_BLOCKED_COPY.recorderMissing`.
    pub const RECORDER_MISSING: &str =
        "Videorc's recorder isn't available. Export a support bundle from Health.";
    /// W50: camera and screen both off. Record makes a voice take; Go Live
    /// waits, and this line under the buttons says both.
    pub const VOICE_TAKE_NO_LIVE: &str = "Camera and screen are off, so Record saves your voice only. Choose a camera or a screen in Sources to go live.";
    /// W50: camera, screen and microphone all off: nothing to record.
    pub const NOTHING_TO_RECORD: &str = "Camera, screen and microphone are all off. Choose a microphone in Sources to record your voice.";
}

/// The support bundle's words (`exportSupportBundle` in `use-studio.tsx`,
/// and `reportError`'s `userErrorMessage` for its failures: `couldNotTitle`
/// and `UNKNOWN_REASON` in `lib/user-error.ts`).
pub mod support_bundle_copy {
    pub const EXPORTED: &str = "Support bundle exported";
    pub const EXPORT_FAILED: &str = "Couldn't export a support bundle";
    pub const REVEAL_FAILED: &str = "Couldn't show the support bundle";
    /// `UNKNOWN_REASON`: the next step when Videorc doesn't know why.
    pub const UNKNOWN_REASON: &str =
        "Try again. If it keeps happening, export a support bundle from Health.";
}

const EFFECT_CHANNEL_CAPACITY: usize = 64;

const NOTICE_CHANNEL_CAPACITY: usize = 64;

/// The events the Studio reads: the include list for its client socket
/// (`backend.ready` always arrives, before any filter). The other areas add
/// theirs as they land (S1.6b to S1.6e).
pub const STUDIO_EVENTS: [&str; 60] = [
    crate::client::names::RECORDING_STATUS,
    crate::client::names::SCENE_CHANGED,
    crate::client::names::DEVICES_CHANGED,
    crate::client::names::HEALTH_EVENT,
    videorc_protocol::ui_settings::UI_SETTINGS_CHANGED_EVENT,
    crate::client::names::RECORDING_FINALIZATION,
    // A remote's key press, for the Studio to run and ack (`remote`).
    crate::client::names::REMOTE_INTENT,
    // Chat on stream follows the overlay layout's chat switches and rect
    // (`chat_overlay`).
    crate::chat::overlay::LAYOUT_EVENT,
    // The takeover on air mutes the microphone (`takeover_mute`).
    takeover_mute::ACTIVE_CHANGED_EVENT,
    // Plan 268: where the video takeover on air is (the Takeover section).
    video_takeover::PLAYBACK_EVENT,
    // Plan 268: the countdown's clock, and the scene to show at 0:00.
    countdown::CHANGED_EVENT,
    countdown::FINISHED_EVENT,
    // The remotes' lists: the takeovers, the banners, the sounds and Hide
    // screen (`remote_lists`).
    remote_lists::TAKEOVERS_CHANGED_EVENT,
    remote_lists::BANNERS_CHANGED_EVENT,
    remote_lists::SOUNDS_CHANGED_EVENT,
    remote_lists::SOUNDS_PLAYBACK_EVENT,
    scene_on_stream::SCREEN_PRIVACY_CHANGED_EVENT,
    // The highlight card on stream, for the empty Preview (review of #3227).
    remote_lists::HIGHLIGHT_STATUS_EVENT,
    // The toasts' news.
    crate::client::names::STREAM_TARGETS,
    crate::client::names::REPLAY_STATE,
    crate::client::names::REPLAY_SAVED,
    crate::client::names::REPLAY_SAVE_FAILED,
    crate::client::names::CLIP_MARKED,
    // What the Health page reads.
    health::DIAGNOSTICS_STATS_EVENT,
    health::STREAM_HEALTH_EVENT,
    health::PREVIEW_LIVE_STATUS_EVENT,
    health::PREVIEW_CAMERA_STATUS_EVENT,
    health::PREVIEW_SCREEN_STATUS_EVENT,
    health::PREVIEW_SURFACE_STATUS_EVENT,
    // The mic sliver's bars (its view lands with the Session section).
    AUDIO_LEVELS_EVENT,
    // S1.6b part 5a: the session's sources changed; read them again.
    live_sources::SOURCES_CHANGED_EVENT,
    // S1.6b part 5b: the Captions row's word.
    sources_section::CAPTIONS_STATUS_EVENT,
    // S1.6c: the platform accounts (`platforms`).
    crate::livestream::ACCOUNTS_CHANGED_EVENT,
    crate::livestream::OAUTH_CALLBACK_EVENT,
    crate::livestream::YOUTUBE_QUOTA_EVENT,
    // S1.6c: Stream details and Discord (`stream_details`).
    stream_details::METADATA_CHANGED_EVENT,
    crate::livestream::discord::CHANGED_EVENT,
    // S1.6c: plan 226's chat commands (`chat_commands_store`).
    crate::livestream::chat_commands::CHANGED_EVENT,
    crate::livestream::chat_commands::REPLY_FAILED_EVENT,
    // S1.6c: Upcoming (`scheduled`).
    scheduled::CHANGED_EVENT,
    // S1.6c: X's playback check (`go_live`).
    go_live::X_PLAYBACK_EVENT,
    // S1.6c: Videorc Cloud's status (`cloud`).
    cloud::CHANGED_EVENT,
    // S1.6g: the stream watchdog's alerts (`watchdog_alerts`).
    watchdog_alerts::CHANGED_EVENT,
    // The Stream Manager's live dashboard (Electron's live-dashboard-relay).
    dashboard::VIEWERS_EVENT,
    dashboard::AUDIENCE_EVENT,
    dashboard::CHAT_TOTALS_EVENT,
    crate::client::names::EVENTS_LAGGED,
    // Live chat for the Stream Manager.
    live_chat::MESSAGE_EVENT,
    live_chat::SNAPSHOT_EVENT,
    live_chat::CLEARED_EVENT,
    live_chat::PROVIDER_EVENT,
    moderation::OPERATION_EVENT,
    // The Output page's performance check (it holds the Clips ring).
    performance_check::PROGRESS_EVENT,
    performance_check::COMPLETED_EVENT,
    // Destinations' Watchdog phones and After the stream read afresh when
    // the Videorc account changes.
    crate::accounts::methods::CHANGED_EVENT,
    // The plan changed (Record's and Go Live's entitlement gates).
    crate::captions::methods::ENTITLEMENTS_EVENT,
    // Plan 209 S6: agents enabled/disabled state and activity (`rename_recording`).
    crate::client::names::AGENTS_STATUS,
    crate::client::names::AGENTS_ACTIVITY,
    // The SRT Camera's signal, for the Go Live ask (`srt_input`).
    srt_input::CHANGED_EVENT,
    // Settings' On-device models (plan 278 F3b).
    models::CHANGED_EVENT,
];

/// `agents.stop`, the Session line's Stop.
pub const AGENTS_STOP_METHOD: &str = "agents.stop";
/// The bus's levels, about 20 a second (`audio.levels`). The real client
/// takes them off the broadcast into its own channel
/// ([`crate::client::BackendClient::levels`]); the Studio still reads one
/// that arrives as an untyped event (a test backend, or a payload the client
/// could not type).
pub const AUDIO_LEVELS_EVENT: &str = crate::client::AUDIO_LEVELS_EVENT;

/// `requestRemoteMicrophoneMute`'s mode: a deck key's explicit mute or
/// unmute, or its toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicrophoneMode {
    Mute,
    Unmute,
    Toggle,
}

/// How the Studio is set up.
#[derive(Clone)]
pub struct StudioConfig {
    pub logger: Logger,
    /// This window's id on `ui.settings.set`, so its own echo is skipped.
    pub writer_id: String,
    /// S3.0d: where settings writes the store has not confirmed wait, so
    /// they land after a restart too (`AppPaths::ui_settings_journal_file`).
    /// `None` keeps them in memory only.
    pub settings_journal: Option<PathBuf>,
    /// Electron's `localStorage` folder in this profile
    /// ([`settings::electron_local_storage_dir`]). While it is there and the
    /// store was never filled from it, the Studio fills the store from it
    /// before reading the scenes ([`local_storage_import`]); until that
    /// finishes, settings writes stay in memory
    /// ([`settings::holds_writes_for_electron_migration`]). `None`: never
    /// read, never held.
    pub electron_local_storage: Option<PathBuf>,
    /// S3.0d: `new Date().toISOString()`, for the timestamps the capture
    /// config's loader gives the default stream cards (tests pin it).
    pub clock: fn() -> String,
    /// S3.0g: the app's version, for the support bundle (`appVersion`;
    /// `None` lets the backend name its own).
    pub app_version: Option<String>,
    /// S3.1c: the reconcile picks no first device for a slot nobody chose
    /// ([`source_selection::ReconcileOptions`]). On by default, so a test or
    /// a harness never opens a real device on its own; the app turns it off
    /// except under the smoke command server.
    pub withhold_device_defaults: bool,
    /// #2786: with defaults withheld, the reconcile still picks the first
    /// display ([`source_selection::ReconcileOptions::allow_default_screen`]).
    /// Off by default; the app turns it on where a display needs no OS
    /// grant (Windows).
    pub allow_default_screen: bool,
}

impl Default for StudioConfig {
    fn default() -> Self {
        Self {
            logger: Logger::silent(),
            writer_id: format!("studio:{}", uuid::Uuid::new_v4()),
            settings_journal: None,
            electron_local_storage: None,
            clock: now_iso,
            app_version: None,
            withhold_device_defaults: true,
            allow_default_screen: false,
        }
    }
}

/// S3.0d: a settings write the store will not take: the snapshot is not in
/// (a window that rendered past the hydrate deadline read the defaults, and
/// must never write them over the profile).
pub const SETTINGS_NOT_HYDRATED: &str = "ui-settings-not-hydrated";

/// S3.0d: a settings write past the store's limits (`migrationRefusal`).
pub const SETTINGS_REFUSED: &str = "ui-settings-refused";

/// S3.0d: the write is kept and journaled; the engine is away, so it is sent
/// once Videorc answers again.
pub const SETTINGS_PENDING: &str = "ui-settings-pending";

/// Whether a failed settings write still holds: it waits in the journal and
/// lands later (every failure but a refusal or a missing snapshot).
pub fn settings_write_kept(error: &RpcError) -> bool {
    error.code != SETTINGS_NOT_HYDRATED && error.code != SETTINGS_REFUSED
}

/// The connection as the Studio sees it (`wsStatus`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connection {
    /// No backend yet.
    Waiting,
    Connected {
        pid: u32,
    },
    Disconnected {
        reason: String,
    },
}

/// The session, for the UI.
#[derive(Debug, Clone)]
pub struct SessionView {
    pub phase: SessionPhase,
    pub status: RecordingStatus,
    /// What the running session does, or what the last one did.
    pub activity: SessionActivity,
    pub intent: Option<SessionStartIntent>,
    /// `startRequestPending`: Record and Go Live are disabled.
    pub start_pending: bool,
    /// What the start in flight asked for ([`SessionState::pending_intent`]).
    pub pending_intent: Option<SessionStartIntent>,
    /// `stopRequestPending`.
    pub stop_pending: bool,
    /// What a Stop shown now is for ([`SessionState::stop_target`]).
    pub stop_target: Option<StopTarget>,
    pub stop_overrun: bool,
    pub stop_overrun_message: Option<String>,
    /// The End livestream question, while it waits.
    pub stop_confirmation: Option<StopConfirmation>,
    /// The refused start, until the next attempt or a dismiss.
    pub start_failure: Option<SessionStartFailure>,
    /// The persistent "stopped unexpectedly" notice.
    pub notice: Option<RecordingFailedNotice>,
    /// S3.0f: the microphone notice (`microphone-input-lost`), while it is
    /// up; the failure outranks it.
    pub microphone_notice: Option<MicrophoneNotice>,
    /// The last `recording.finalization` for the last session: the MP4
    /// export's progress after a stop.
    pub finalization: Option<RecordingFinalizationEvent>,
    /// S3.1a: the destinations the last livestream start went to (the Go
    /// live sheet's are not saved), for the Session section's Livestream row.
    pub live_streaming: Option<StreamingSettings>,
}

impl SessionView {
    /// `sessionOwnsTransport`: a recording or livestream runs. The Clips
    /// ring that runs by default (`replay_only`, plan 181) is no session.
    pub fn owns_transport(&self) -> bool {
        self.phase.is_active() && !self.status.replay_only
    }

    /// Electron's `isSessionActive`: what the pages that lock "while you
    /// record or stream" read. A recording or livestream, or Record, Go Live
    /// or Stop pressed and not yet answered; never the Clips ring alone.
    /// (Electron's talk-show room counts too; the pages that care read the
    /// room themselves.) `phase.is_active()` stays for what the ring's
    /// capture really holds (the audio bus).
    pub fn is_session_active(&self) -> bool {
        self.owns_transport() || self.start_pending || self.stop_pending
    }
}

/// The persisted settings, as the pages read them (S3.0d).
#[derive(Debug, Clone)]
pub struct SettingsView {
    /// `ui.settings.get` has answered. Before that every value is a default
    /// and no write is taken.
    pub hydrated: bool,
    pub revision: u64,
    pub studio: StudioSettings,
    /// The capture config, typed (the test pattern is this run's switch).
    pub capture: CaptureConfig,
    /// The capture config as the Studio holds it: Electron's `captureConfig`
    /// state, loaded then edited ([`capture_config`]).
    pub capture_doc: Value,
    /// The sections of the capture config that read as their defaults.
    pub capture_issues: Vec<String>,
    /// `videorc.theme` as stored (`dark`, `light`, `system`), `None` for
    /// the default.
    pub theme: Option<String>,
    /// Every other key family.
    pub families: UiFamilies,
    /// Keys with a write the store has not confirmed yet.
    pub pending: Vec<String>,
}

impl Default for SettingsView {
    /// Before the snapshot: every value a default.
    fn default() -> Self {
        let capture = CaptureMemory::new(now_iso);
        Self {
            hydrated: false,
            revision: 0,
            studio: StudioSettings::default(),
            capture: capture.view.config,
            capture_doc: capture.config,
            capture_issues: Vec::new(),
            theme: None,
            families: UiFamilies::default(),
            pending: Vec::new(),
        }
    }
}

/// Plan 220 S2.6c: the backend's capture filter as the Studio drives it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CaptureExclusionView {
    /// The window ids to leave out of Videorc's own captures, as the app's
    /// windows say right now (sorted, no repeats).
    pub wanted: Vec<u32>,
    /// The last list sent with `preview.screen.start`, and the answer.
    pub last: Option<CaptureExclusionAnswer>,
}

/// One `preview.screen.start` that carried the exclusion list.
#[derive(Debug, Clone, PartialEq)]
pub struct CaptureExclusionAnswer {
    pub ids: Vec<u32>,
    /// Why it was sent: `"session-start"` (the capture a session is about to
    /// use starts with the list), `"in-session"` (a running capture takes
    /// the new list in place), `"screen-pick"` (an idle Screen pick moved
    /// the capture to the picked screen or window) or `"idle"` (the idle
    /// capture takes a changed list in place, plan 263 R3).
    pub reason: &'static str,
    /// The capture's state after it, or `None` when the request failed.
    pub screen_state: Option<PreviewScreenState>,
    /// The backend's message (it says when the list was applied to the
    /// running capture in place), or the request's error.
    pub message: Option<String>,
}

/// Debug-only parity seed (`studio-avatar-parity-seed`) for Avatar onboarding
/// (`P1077`-`P1093`) and Alive creator (`P1133`-`P1149`) with zero AI spend.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SmokeAvatarParitySeed {
    pub clear: bool,
    pub signed_in: Option<bool>,
    pub entitled: Option<bool>,
    pub consented: Option<bool>,
    pub capabilities: Option<Value>,
    pub onboarding: Option<Value>,
    pub creator: Option<Value>,
}

/// Debug-only parity seed (`studio-scene-banners-parity-seed`) for Scene
/// inspector, Camera Background, Overlay inspector, and Banners/Images
/// (`P543`-`P615`) edge states.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SmokeSceneBannersParitySeed {
    pub clear: bool,
    pub offline: Option<bool>,
    /// `"loading"` or `"empty"` for Scene & Images banners lists.
    pub banners_mode: Option<String>,
    /// Inject a synthetic Screen source with 1920x1080 picture aspect so
    /// P551/P552/P553/P554 can be proven without Screen Recording TCC.
    pub screen_source: Option<bool>,
    /// Optional initial left crop fraction (0.0..0.45) for the synthetic Screen
    /// source so P554 "Reset crop" is proven in its enabled state.
    pub screen_crop_left: Option<f64>,
    /// Clear scene sources and selection so P543 Empty "Inspector" renders.
    pub empty_scene: Option<bool>,
    /// `"locked"` (accepts_live_scene_edits = None), `"unavailable"`
    /// (Some(false)), or `"live"` (Some(true)) while simulating an active
    /// session (P542, P548).
    pub live_edit_mode: Option<String>,
    /// Keep camera source on scene while clearing camera_id so P573/P580
    /// "Choose a camera..." disabled reasons render.
    pub camera_missing: Option<bool>,
    /// Empty the Choose an image dialog list so P586 empty state renders.
    pub choose_image_empty: Option<bool>,
    /// Seed 10 background slots and open the "Replace which background?"
    /// dialog on ImagesPanel without blocking on the OS file picker (P588).
    pub open_replace_background: Option<bool>,
    /// Plan 279: the scene's sources, for a scene with several cameras before
    /// a backend builds one.
    pub sources: Option<Vec<videorc_protocol::SceneSource>>,
}

/// Everything the Studio knows, as one value. The other areas add their
/// state as they land (S1.6b to S1.6e).
#[derive(Debug, Clone)]
pub struct StudioSnapshot {
    pub connection: Connection,
    /// How many times `backend.ready` arrived. A new number is a new
    /// connection, whose backend holds nothing published on the last one.
    pub connection_generation: u64,
    /// The bootstrap reads finished on this connection.
    pub bootstrapped: bool,
    pub session: SessionView,
    pub sources: SourcesState,
    pub health: HealthSummary,
    pub settings: SettingsView,
    /// `lastError`: the last request that failed, as a sentence.
    pub last_error: Option<String>,
    /// A settings read or write failed and its retry is scheduled
    /// (`scheduleRetry`). Before the first read lands this is the settings
    /// read itself failing, unlike `last_error`, which any request sets.
    pub settings_retry_pending: bool,
    /// Hide from stream through the backend's capture filter.
    pub capture_exclusion: CaptureExclusionView,
    /// The last click-to-status samples (Health's Start and stop).
    pub record_latency: RecordLatency,
    /// S1.6b: the scene library and the scene on stream.
    pub scenes: scenes::ScenesView,
    /// S1.6b part 5a: a source change while a session runs
    /// (`sourceSelectionState`).
    pub live_sources: live_sources::LiveSourcesView,
    /// S1.6b part 5a: why each picker waits (`sourceSwitchReason`): capture,
    /// camera and microphone.
    pub source_reasons: [Option<String>; 3],
    /// S1.6b part 5b: the caption service's status (`captions.status`), for
    /// the Captions row; `None` until it is read.
    pub captions_status: Option<Value>,
    /// "Go live without captions this time" (`suppressCaptionsForSession`):
    /// chosen in the Go Live dialog, or by an agent's `go_live` with
    /// `withoutCaptions`, for the next start and the session it starts. The
    /// captions runtime stays off for it; the saved switch never changes.
    /// Off again once that session has ended.
    pub captions_suppressed_for_session: bool,
    /// The plan as the backend last said it (`entitlements.get`, then
    /// `entitlements.updated`): the entitlement gates of Record and Go Live
    /// read it. `None` until read, which gates as Basic.
    pub entitlements: Option<videorc_protocol::EntitlementsSnapshot>,
    /// S1.6b part 5b: the camera's low-light compensation (issue #1066).
    pub camera_low_light: camera_low_light::CameraLowLightView,
    /// Plan 255: the SRT input setting and its camera's status.
    pub srt_input: srt_input::SrtInputView,
    /// Plan 278 F3b: the on-device models; `None` until the backend answers.
    pub models: Option<videorc_protocol::ModelsState>,
    /// The standing-by microphone's last answer (`audio.mic.arm`), while a
    /// meter page wants it: the Sources page's idle "Live level
    /// unavailable" line reads its failed open (P436).
    pub warm_microphone: Option<videorc_protocol::WarmMicrophoneStatus>,
    /// S1.6b part 5c: what the running session mixes for System audio, its
    /// issue, and its join.
    pub system_audio: audio_actions::SystemAudioFacts,
    /// S1.6b part 5c: the takeover's mute ownership as stored
    /// (`loadScreenTakeoverMuteOwnership`), for "Muted for takeover".
    pub takeover_mute_ownership: Option<takeover_microphone::TakeoverMuteOwnership>,
    /// S1.6a part 6b: the chosen recordings folder, and its facts once a
    /// page read them.
    pub recordings_folder: recordings_folder::RecordingsFolderState,
    /// S1.6a part 6c: the Output page's Clips section (the switch, the
    /// ring's state, why it waits).
    pub clips: clips_ring::ClipsView,
    /// S1.6b part 5e: the Scene page's canvas editor is open
    /// (`sceneEditMode`). The scene editor holds the idle scene reload
    /// (`shouldReloadSceneFromCaptureConfig`), so an idle screen or camera
    /// pick made while it is open loads the scene itself.
    pub scene_edit_mode: bool,
    /// How many times `banners.changed` arrived on any connection: a page
    /// that reads `banners.list` reads it again when this moves (a banner
    /// added in the Stream Manager or by a remote while the Scene page is
    /// open shows on its stage).
    pub banners_revision: u64,
    /// The Output page's performance check: its state, the rung it is on,
    /// and the hold a check this app started puts on the ring and preview.
    pub performance: performance_check::PerformanceView,
    /// The persisted 10-slot background library (`videorc.backgroundAssets`).
    pub background_registry: crate::assets::background_registry::BackgroundAssetRegistry,
    #[cfg(debug_assertions)]
    pub smoke_empty_takeovers: bool,
    #[cfg(debug_assertions)]
    pub smoke_screen_privacy: Option<videorc_protocol::ScreenPrivacy>,
    #[cfg(debug_assertions)]
    pub smoke_room_screen_privacy: Option<scene_on_stream::RoomScreenPrivacy>,
}

/// What a start did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartOutcome {
    /// The session runs.
    Started,
    /// The backend refused or the request failed; the reason is in the
    /// snapshot (the status message, or `start_failure`).
    Refused { message: String },
    /// A session is active or a start is in flight.
    Busy,
    /// Stop ended it while it still waited for the last session: nothing
    /// was sent, and there is nothing to say.
    Cancelled,
}

/// How a start's wait for the last session ended
/// ([`Studio::wait_for_last_session`]).
enum LastSession {
    Ended,
    /// Still not over after [`LAST_SESSION_WAIT`]; the backend's words.
    StillFinishing(String),
    StopAsked,
}

/// How long a start waits for the last session to end. A slow disk held one
/// for 9.5 s (2026-12-22).
const LAST_SESSION_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
/// How often it asks, and looks for a Stop: at once at first, so a session
/// about to end costs Record nothing, then less often.
const LAST_SESSION_FIRST_POLL: std::time::Duration = std::time::Duration::from_millis(5);
const LAST_SESSION_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// `SessionStartRpc`: the request a start goes out as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum StartRpc {
    /// `session.start`: Record and Go Live.
    #[default]
    SessionStart,
    /// `cloud.show.resume` (plan 184 C5b): the same start bound to the solo
    /// show that is live on Videorc Cloud. Its destinations are the
    /// runner's: no platform owner, no cleanup, success or not.
    CloudShowResume,
}

/// How a start goes out, beside its intent and destinations.
#[derive(Debug, Clone, Default)]
pub(crate) struct StartVia {
    pub(crate) rpc: StartRpc,
    /// Go Live's prepared destinations. The session's platform owner is
    /// installed with them from the start's answer, before the start lets a
    /// waiting stop run (`platformLifecycleOwnerRef.current = { sessionId,
    /// streaming }` in `runStartSession`).
    pub(crate) owner: Option<Value>,
    /// The recording profile Go Live settled for this session (P833, plan
    /// 090): the stream's one shared encode, or the stepped-down profile.
    /// `None` records at the saved Output (`sessionCaptureConfig.video`).
    pub(crate) output_video: Option<VideoSettings>,
    /// Plan 255 D15 (`GoLiveStartGate`): the refusal a start gives, quietly,
    /// when the SRT Camera it streams has no signal right before the
    /// request. `None` skips the check ("Go live anyway").
    pub(crate) srt_refusal: Option<&'static str>,
    /// The caller shows a refusal itself (the menu bar's start-blocked
    /// dialog): the Studio adds no "Couldn't start" card or toast for it.
    pub(crate) caller_shows_refusal: bool,
}

/// "Go live without captions this time": for the next start, then for the
/// session that start began (by its id), so it ends with that session.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CaptionsSkip {
    NextStart,
    Session(String),
}

/// S3.1a: a start on its way, and how a second caller hears its answer.
struct InFlightStart {
    intent: SessionStartIntent,
    streaming: Option<StreamingSettings>,
    rpc: StartRpc,
    answer: watch::Receiver<Option<StartOutcome>>,
}

/// How a stop ended, for the callers that joined it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StopAnswer {
    /// The stop answered: `ok` is false when the request failed. `stopped`
    /// is what it was sent for, none when nothing was running.
    Answered {
        ok: bool,
        stopped: Option<StopTarget>,
    },
    /// What it was held to no longer ran, so it stopped nothing.
    StoodDown,
}

impl StopAnswer {
    const NOTHING_RAN: Self = Self::Answered {
        ok: true,
        stopped: None,
    };
}

/// What one caller of [`Studio::stop_of`] heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopHeard {
    /// The stop answered (false when it failed, or was dropped unanswered).
    Answered(bool),
    /// What it named had ended: it stopped nothing.
    StoodDown,
}

impl StopHeard {
    fn of(answer: &StopAnswer) -> Self {
        match answer {
            StopAnswer::Answered { ok, .. } => Self::Answered(*ok),
            StopAnswer::StoodDown => Self::StoodDown,
        }
    }

    /// [`Studio::stop_of`]'s answer: a stop that stood down did what it was
    /// asked, as nothing it named still ran.
    fn ok(self) -> bool {
        match self {
            Self::Answered(ok) => ok,
            Self::StoodDown => true,
        }
    }
}

/// A stop on its way ([`Studio::stop_of`]), and how a second caller hears
/// its answer.
struct InFlightStop {
    answer: watch::Receiver<Option<StopAnswer>>,
}

/// Clears the start (or stop) in flight when it ends.
struct ClearInFlight<'a, T>(&'a Mutex<Option<T>>);

impl<T> Drop for ClearInFlight<'_, T> {
    fn drop(&mut self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// S1.6b part 5d: `liveAudioProcessingStartRequestInFlightRef` back to
/// false when the start's request ends, a dropped future included. Dropped
/// with the Studio's lock free.
struct LiveAudioStartInFlight<'a>(&'a Mutex<Inner>);

impl Drop for LiveAudioStartInFlight<'_> {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .live_audio_start_in_flight = false;
    }
}

/// A start's optimistic `starting`, ended when its future is dropped before
/// the answer or the refusal (a dropped GPUI task, a timeout around the
/// call). Electron's start promise can't be dropped; here every later
/// Record or Go Live would be busy for good. Each answered way out clears
/// `start_pending` first, so this does nothing then. Dropped with the
/// Studio's lock free.
struct AbandonStart<'a, B: StudioBackend>(&'a Studio<B>);

impl<B: StudioBackend> Drop for AbandonStart<'_, B> {
    fn drop(&mut self) {
        let abandoned = self.0.lock().session.abandon_start();
        if abandoned {
            self.0
                .config
                .logger
                .warn("Studio: a start was dropped before its answer; back to Idle.");
            self.0.publish();
        }
    }
}

/// A stop's `stop_pending` (set at the click, as Electron's
/// `stopRequestPending`), ended when its future is dropped before
/// `session.stop` answered, a wait for a start in flight included: the
/// session would read Stopping for good and every later stop would answer at
/// once without stopping. The answered ways out clear it first. Dropped with
/// the Studio's lock free.
struct AbandonStop<'a, B: StudioBackend>(&'a Studio<B>);

impl<B: StudioBackend> Drop for AbandonStop<'_, B> {
    fn drop(&mut self) {
        let abandoned = {
            let mut inner = self.0.lock();
            let pending = inner.session.stop_pending();
            if pending {
                inner.session.end_stop();
            }
            pending
        };
        if abandoned {
            self.0
                .config
                .logger
                .warn("Studio: a stop was dropped before its answer.");
            self.0.publish();
        }
    }
}

/// A settings batch whose future was dropped before the store answered: the
/// writes stay in the journal and the retry is scheduled, so they land. The
/// answered way out forgets it.
struct FlushDropped<'a, B: StudioBackend>(&'a Studio<B>);

impl<B: StudioBackend> Drop for FlushDropped<'_, B> {
    fn drop(&mut self) {
        let mut inner = self.0.lock();
        self.0.schedule_settings_retry(&mut inner);
    }
}

/// What a stop request did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopOutcome {
    /// `session.stop` ran; true when it answered.
    Stopped(bool),
    /// The session or show the caller named had already ended: nothing was
    /// stopped or asked about, and whatever runs now is left alone
    /// ([`Studio::request_stop_of`]).
    Stale,
    /// The hotkey is armed for a second press.
    Armed,
    /// The End livestream question waits in the snapshot.
    Confirm(StopConfirmation),
}

/// A snapshot on its way out ([`Studio::publish`]).
struct TakenSnapshot {
    order: u64,
    snapshot: StudioSnapshot,
    scene_notices: Vec<NoticeCommand>,
}

struct Inner {
    connection: Connection,
    /// How many snapshots were taken: their order.
    snapshots: u64,
    bootstrapped: bool,
    bootstrap_generation: u64,
    session: SessionState,
    sources: SourcesState,
    health: HealthSummary,
    settings: UiSettingsCache,
    /// The writes the store has not confirmed, and their retry.
    journal: SettingsJournal,
    settings_retry_step: usize,
    settings_retry_due: Option<Instant>,
    /// Electron's `localStorage` was on disk at start
    /// ([`StudioConfig::electron_local_storage`]).
    electron_local_storage: bool,
    /// The held-settings notice was shown this run.
    settings_hold_noticed: bool,
    /// The capture config as the Studio holds it.
    capture: CaptureMemory,
    /// The other settings views, read again only when the cache changed.
    views: Option<(u64, StudioSettings, UiFamilies)>,
    /// Reconciled `videorc.backgroundAssets`, cached per settings generation.
    backgrounds: Option<(
        u64,
        crate::assets::background_registry::BackgroundAssetRegistry,
    )>,
    finalization: Option<RecordingFinalizationEvent>,
    last_error: Option<String>,
    /// The destinations the last livestream start went to (the Go live
    /// sheet's destination is not saved to the capture config), so the End
    /// livestream question names them.
    live_streaming: Option<StreamingSettings>,
    /// The recording profile the last start sent (Go Live's settled output,
    /// P833), so a Retry re-runs the exact start (`runStartSession`'s
    /// `preparedOutput`) and never records at the saved Output beside a
    /// stepped-down or shared stream.
    live_output_video: Option<VideoSettings>,
    exclusion: Exclusion,
    /// The toasts' memory between events.
    notices: SessionNotices,
    /// The record click-to-status clock.
    latency: latency::LatencyTracker,
    /// The session the End livestream question was asked for, when its stop
    /// named one ([`Studio::request_stop_of`]).
    stop_question_target: Option<StopTarget>,
    /// S1.6b: the scenes' memory between events.
    scenes: scenes::ScenesCore,
    /// S1.6b part 5a: the live source switch, its proof timer (when, for
    /// which epoch, and whether it counts a proof read), why each picker
    /// waits, and the returned picks already offered (`kind:id`).
    live_sources: live_sources::LiveSources,
    #[cfg(debug_assertions)]
    smoke_live_sources_override: Option<live_sources::LiveSourcesView>,
    #[cfg(debug_assertions)]
    smoke_on_air_override: bool,
    #[cfg(debug_assertions)]
    smoke_runtime_notice_override: Option<RecordingFailedNotice>,
    #[cfg(debug_assertions)]
    smoke_microphone_notice_override: Option<MicrophoneNotice>,
    #[cfg(debug_assertions)]
    smoke_empty_takeovers_override: bool,
    #[cfg(debug_assertions)]
    smoke_screen_privacy_override: Option<videorc_protocol::ScreenPrivacy>,
    #[cfg(debug_assertions)]
    smoke_room_screen_privacy_override: Option<scene_on_stream::RoomScreenPrivacy>,
    #[cfg(debug_assertions)]
    smoke_devices_override: Option<(bool, Vec<videorc_protocol::Device>)>,
    #[cfg(debug_assertions)]
    smoke_clip_available_override: Option<bool>,
    live_due: Option<(Instant, u64, bool)>,
    source_reasons: [Option<String>; 3],
    #[cfg(debug_assertions)]
    smoke_camera_reason_override: Option<String>,
    /// Debug-only: the microphone's switch reason (`studio-camera-state-seed`).
    #[cfg(debug_assertions)]
    smoke_microphone_reason_override: Option<String>,
    announced_returns: Vec<String>,
    /// S1.6b part 5b: the caption service's status, and the camera's
    /// low-light compensation with its reads.
    captions_status: Option<Value>,
    /// [`StudioSnapshot::captions_suppressed_for_session`]'s choice.
    captions_skip: Option<CaptionsSkip>,
    entitlements: Option<videorc_protocol::EntitlementsSnapshot>,
    low_light: camera_low_light::LowLightCore,
    srt_input: srt_input::SrtInputCore,
    models: models::ModelsCore,
    /// The standing-by microphone's effect (`audio.mic.arm`).
    warm_mic: warm_microphone::WarmMicCore,
    /// S1.6b part 5c: System audio's issue (by session) and its join latch.
    system_audio_issue: Option<(String, audio_mixer::SystemAudioIssue)>,
    system_audio_join: Option<audio_mixer::SystemAudioJoin>,
    /// S1.6b part 5d: the live audio sync (plan 069) for the running
    /// session (`liveAudioProcessingSyncRef`), the audio the last start sent
    /// (`liveAudioProcessingStartSnapshotRef`) and whether that start is on
    /// its way, what the session last acknowledged
    /// (`liveAudioProcessingApplied`), the mutes waiting for it, and the
    /// syncs' tokens.
    live_audio: Option<live_audio::LiveAudioSync>,
    live_audio_start: Option<live_audio::StartSnapshot>,
    live_audio_start_in_flight: bool,
    live_audio_applied: Option<(String, live_audio::MicValues)>,
    live_audio_waiters: live_audio::MicrophoneWaiters,
    live_audio_tokens: u64,
    /// What the live queue sent and heard back, for the Windows live
    /// microphone smoke ([`Studio::live_audio_telemetry`]).
    live_audio_telemetry: live_audio::LiveAudioTelemetry,
    /// `smoke:rnnoise`'s hold (`studio-live-audio-hold`): while it holds,
    /// the live sync's requests are kept here, never sent
    /// ([`Studio::hold_live_audio`]). Debug builds only.
    #[cfg(debug_assertions)]
    live_audio_hold: Option<Vec<videorc_protocol::AudioProcessingUpdateParams>>,
    /// S1.6a part 6b: the facts last read, for the folder at that path.
    recordings_folder_facts: Option<(PathBuf, recordings_folder::DirectoryFacts)>,
    /// S1.6a part 6c: the Clips ring's controller, its timer and queue.
    clips: clips_actions::ClipsCore,
    /// S1.6b part 5e: the Scene page's canvas editor is open
    /// (`sceneEditMode`).
    scene_edit_mode: bool,
    /// [`StudioSnapshot::banners_revision`].
    banners_revision: u64,
    /// The Output page's performance check.
    performance: performance_check::PerformanceView,
    owed_check: owed_check::OwedCheck,
    /// S1.6b part 4c-2: the vertical stream's live sends.
    vertical_leg: vertical_leg::VerticalLeg,
    /// The backend was last told that the camera is off.
    ready_cameras_off: bool,
}

/// [`Studio::declare_protected_windows`]'s request.
pub const PROTECTED_WINDOWS_METHOD: &str = "screen.protectedWindows.set";
const PROTECTED_WINDOWS_ATTEMPTS: usize = 5;
const PROTECTED_WINDOWS_RETRY: std::time::Duration = std::time::Duration::from_millis(50);

/// S2.6c: the exclusion list's bookkeeping.
#[derive(Default)]
struct Exclusion {
    /// What `screen.protectedWindows.set` says: every window the capture must
    /// leave out, told to each backend generation before anything else.
    declared: Vec<u32>,
    wanted: Vec<u32>,
    /// The list each backend generation (by pid) holds from this Studio: its
    /// screen capture keeps the last list `preview.screen.start` carried and
    /// starts a session's capture with it. A backend that never had one
    /// holds none.
    sent: Option<(u32, Vec<u32>)>,
    /// The sources and video the current session's screen capture started
    /// with (`None` when it captures no screen or window).
    session_capture: Option<(SourceSelection, VideoSettings)>,
    /// W162: the current session records the screen to its own file, whatever
    /// its scene shows.
    session_screen_file: bool,
    /// The current session has a vertical stream beside its program.
    session_vertical_leg: bool,
    /// The current session's video, whatever it captures (plan 263 R3): a
    /// screen it switches to mid-session runs at it.
    session_video: Option<VideoSettings>,
    last: Option<CaptureExclusionAnswer>,
}

impl Exclusion {
    /// Plan 263 R3: a scene or source switch, or a capture that stopped,
    /// leaves the backend holding a list this cache never saw: forget it,
    /// so the next change is sent whatever it was.
    fn forget_sent(&mut self) {
        self.sent = None;
    }

    /// The list this backend generation holds from this Studio, or `None`
    /// when this cache can't say (never sent, a switch or a stopped capture
    /// since): then any list, an empty one included, is sent (Neon round 3).
    fn held_by(&self, pid: u32) -> Option<&[u32]> {
        match &self.sent {
            Some((sent_pid, ids)) if *sent_pid == pid => Some(ids),
            _ => None,
        }
    }
}

/// S3.0d: Electron's `captureConfig` state. Loaded from the store
/// ([`capture_config::load_capture_config`]) and reloaded whenever the
/// stored value changes under it (another writer, a smoke's seed); this
/// Studio's own edits change it in place and store
/// `persistableCaptureConfig` of it, so the edited object (an unclamped value
/// included, as in the renderer) stays what the pages read until the next
/// launch. The test pattern is this run's switch: never stored, it survives
/// a reload.
struct CaptureMemory {
    /// The stored value this config was loaded from or written as (`None`
    /// inside: the key was absent); `None` before the first load.
    seen: Option<Option<Value>>,
    config: Value,
    view: CaptureConfigView,
    clock: fn() -> String,
}

impl CaptureMemory {
    fn new(clock: fn() -> String) -> Self {
        let config = capture_config::load_capture_config(None, &clock());
        Self {
            seen: None,
            view: CaptureConfigView::from_loaded(&config),
            config,
            clock,
        }
    }

    /// Reloads when the stored value is not the one this config came from.
    fn sync(&mut self, stored: Option<&Value>) {
        if self.seen.as_ref().map(Option::as_ref) == Some(stored) {
            return;
        }
        let test_pattern = self.config["sources"]["testPattern"] == Value::Bool(true);
        let mut config = capture_config::load_capture_config(stored, &(self.clock)());
        if test_pattern {
            capture_config::set_path(&mut config, &["sources", "testPattern"], Some(json!(true)));
        }
        self.set(config, stored.cloned());
    }

    fn set(&mut self, config: Value, stored: Option<Value>) {
        self.view = CaptureConfigView::from_loaded(&config);
        self.config = config;
        self.seen = Some(stored);
    }

    /// S1.6b: the config as the Studio holds it, changed without a write
    /// (the working setup laid over it at launch, as the renderer's first
    /// state is): the stored value it came from stays the one it syncs on.
    fn replace_config(&mut self, config: Value) {
        self.view = CaptureConfigView::from_loaded(&config);
        self.config = config;
    }
}

impl Inner {
    /// The settings as the pages read them (the capture config synced with
    /// the store first).
    fn settings_view(&mut self) -> SettingsView {
        self.capture.sync(self.settings.get(keys::CAPTURE_CONFIG));
        // S1.6b: the library, read once the snapshot is in (the working
        // setup laid over the capture config with it).
        self.sync_scenes();
        let generation = self.settings.generation();
        if self.views.as_ref().map(|(seen, ..)| *seen) != Some(generation) {
            self.views = Some((
                generation,
                StudioSettings::load(self.settings.get(keys::SETTINGS)),
                UiFamilies::read(&self.settings),
            ));
        }
        let (_, studio, families) = self.views.clone().expect("set above");
        let studio = studio.with_camera_aliases_resolved(&self.sources.devices.devices);
        SettingsView {
            hydrated: self.settings.hydrated(),
            revision: self.settings.revision(),
            studio,
            capture: self.capture.view.config.clone(),
            capture_doc: self.capture.config.clone(),
            capture_issues: self.capture.view.issues.clone(),
            theme: families.theme.clone(),
            families,
            pending: self.journal.keys().into_iter().collect(),
        }
    }

    /// The Studio's settings with every linked twin camera's `alternate_id`
    /// pair resolved read-only in `cameraBackgrounds` and `cameraLooks`.
    pub(super) fn aligned_studio_settings(&self) -> StudioSettings {
        StudioSettings::load(self.settings.get(keys::SETTINGS))
            .with_camera_aliases_resolved(&self.sources.devices.devices)
    }

    /// The start's vertical leg (`buildSimulcastParams`): the 9:16 layout of
    /// the scene on stream over the start's own config (its flags, its
    /// destinations, the layout at the output boundary).
    fn start_simulcast(
        &self,
        view: &SettingsView,
        intent: SessionStartIntent,
        streaming: Option<Value>,
    ) -> Option<Value> {
        let session = vertical_stream::session_capture_config(
            &view.capture_doc,
            intent.record,
            intent.stream,
            streaming,
            camera_background::camera_output_layout(
                &view.capture_doc["layout"],
                view.capture.sources.camera_id.as_deref(),
                view.capture.camera_name.as_deref(),
                view.capture.camera_in_close_up,
                &view.studio,
                &self.sources.devices.devices,
            ),
        );
        let scene_on_stream = self
            .scenes
            .on_stream
            .clone()
            .and_then(|id| self.stored_scene(&id));
        let mut leg = vertical_stream::start_simulcast(&session, scene_on_stream.as_ref())?;
        let others = self.other_cameras_of(
            &leg["layout"],
            &view.capture_doc["sources"],
            scene_on_stream.as_ref(),
        );
        leg["layout"] = crate::cameras::options::with_camera_looks(
            &leg["layout"],
            &others,
            &view.studio,
            &self.sources.devices.devices,
        );
        Some(leg)
    }

    /// Stages `writes` (S3.0d): refused as a whole before the snapshot is in
    /// or when one is past the store's limits; otherwise each lands in the
    /// cache at once and waits in the journal until the store confirms it.
    fn stage_writes(&mut self, writes: &[SettingWrite], logger: &Logger) -> Result<(), RpcError> {
        if let Some(write) = writes.first()
            && !self.settings.hydrated()
        {
            return Err(RpcError::new(
                "ui.settings.set",
                SETTINGS_NOT_HYDRATED,
                format!(
                    "\"{}\" was not saved: the store has no snapshot yet, so this window's value may be a default.",
                    write.key()
                ),
            ));
        }
        for write in writes {
            let value = match write {
                SettingWrite::Put { value, .. } => Some(value),
                SettingWrite::Delete { .. } => None,
            };
            if let Some(reason) = settings::write_refusal(write.key(), value) {
                return Err(RpcError::new(
                    "ui.settings.set",
                    SETTINGS_REFUSED,
                    format!("UI setting \"{}\" was not saved: {reason}", write.key()),
                ));
            }
        }
        // Held: in the cache only, never journaled, so nothing reaches the
        // store this run or the next.
        let held = self.settings_held();
        for write in writes {
            match write {
                SettingWrite::Put { key, value } => {
                    self.settings.put_local(key, value.clone());
                    if !held {
                        self.journal.put(key, value.clone());
                    }
                }
                SettingWrite::Delete { key } => {
                    self.settings.delete_local(key);
                    if !held {
                        self.journal.delete(key);
                    }
                }
            }
        }
        if held {
            return Ok(());
        }
        if let Err(error) = self.journal.save() {
            logger.warn(format!(
                "Studio: could not journal the pending settings writes: {error}"
            ));
        }
        Ok(())
    }

    /// Settings writes stay in memory: the store was never filled from the
    /// Electron `localStorage` still on disk
    /// ([`settings::holds_writes_for_electron_migration`]).
    fn settings_held(&self) -> bool {
        self.settings.hydrated()
            && settings::holds_writes_for_electron_migration(
                self.settings.local_storage_migrated(),
                self.electron_local_storage,
            )
    }

    /// The held-settings notice, once a run.
    fn take_settings_hold_notice(&mut self) -> Option<NoticeCommand> {
        if self.settings_hold_noticed || !self.settings_held() {
            return None;
        }
        self.settings_hold_noticed = true;
        Some(NoticeCommand::Show(
            crate::notices::earlier_settings_not_carried_over(),
        ))
    }
}

/// `new Date().toISOString()`.
fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// A screen or window source: the capture the filter applies to.
fn captures_screen(sources: &SourceSelection) -> bool {
    sources.screen_id.is_some() || sources.window_id.is_some()
}

/// Screen is Off, or the scene in use hides it: no capture runs for it while
/// nothing records.
fn screen_is_put_away(config: &Value) -> bool {
    config["sources"]["captureOff"] == Value::Bool(true)
        || crate::scenes::v2::layout_hides_screen(&config["layout"])
}

/// No output of this start draws the screen, because its scene hides it. A
/// separate Screen file still records it.
fn session_hides_screen(params: &StartSessionParams) -> bool {
    let layout = |layout: &LayoutSettings| serde_json::to_value(layout).unwrap_or(Value::Null);
    !records_screen_file(params)
        && crate::scenes::v2::layout_hides_screen(&layout(&params.layout))
        && params
            .simulcast
            .as_ref()
            .is_none_or(|leg| !crate::scenes::v2::layout_draws_screen(&layout(&leg.layout)))
}

fn records_screen_file(params: &StartSessionParams) -> bool {
    params
        .output
        .separate_source_recordings
        .as_ref()
        .is_some_and(|separate| separate.enabled)
}

/// Whether the session's scene hides the screen in every output it has, so its
/// capture ended with the switch to that scene.
fn session_put_screen_away(inner: &Inner) -> bool {
    let vertical_shows_it = || {
        inner
            .scenes
            .on_stream
            .as_deref()
            .and_then(|id| inner.stored_scene(id))
            .is_some_and(|scene| crate::scenes::v2::layout_draws_screen(&scene.vertical))
    };
    crate::scenes::v2::layout_hides_screen(&inner.capture.config["layout"])
        && !inner.exclusion.session_screen_file
        && !(inner.exclusion.session_vertical_leg && vertical_shows_it())
}

/// The driver. See the module docs.
pub struct Studio<B: StudioBackend> {
    backend: Arc<B>,
    config: StudioConfig,
    inner: Mutex<Inner>,
    snapshot: watch::Sender<StudioSnapshot>,
    /// Which snapshot went out last ([`Inner::snapshots`]); held while one
    /// goes out.
    published: Mutex<u64>,
    effects: broadcast::Sender<SessionEffect>,
    /// The toasts, as they happen.
    notices: broadcast::Sender<NoticeCommand>,
    /// The Health page's telemetry. Apart from the snapshot:
    /// `diagnostics.stats` arrives four times a second, and only the Health
    /// page reads it.
    telemetry: watch::Sender<HealthTelemetry>,
    /// S1.6b part 5c: the bus's levels, apart from the snapshot (about 20
    /// a second).
    levels: watch::Sender<audio_levels::MicLevels>,
    /// One support bundle export at a time.
    support_bundle: tokio::sync::Mutex<()>,
    /// The start in flight, which a second caller asking for the same start
    /// joins (`sessionStartInFlightRef`).
    in_flight: Mutex<Option<InFlightStart>>,
    /// Held while a start runs; a stop waits for it (the renderer joins the
    /// in-flight start promise before stopping).
    start_lock: tokio::sync::Mutex<()>,
    /// One stop at a time.
    stop_lock: tokio::sync::Mutex<()>,
    /// The stop in flight, whose answer a second Stop gets
    /// (`stopSessionInFlightPromiseRef`).
    stop_in_flight: Mutex<Option<InFlightStop>>,
    /// One exclusion request at a time, each with the newest list.
    exclusion_lock: tokio::sync::Mutex<()>,
    /// Held while Screen Off's stop is on its way, and taken (after
    /// `exclusion_lock`) before any screen start: a late stop never ends the
    /// capture that On or a recording started after it.
    screen_stop_lock: tokio::sync::Mutex<()>,
    /// W162: held from a screen's Show or Hide until its scene landed, and
    /// while a start reads what it sends.
    screen_visibility_lock: tokio::sync::Mutex<()>,
    /// W133: held while a Show opens the screen's capture, before
    /// `screen_visibility_lock`. A start waits for it; a Hide never does.
    screen_show_lock: tokio::sync::Mutex<()>,
    /// The same for [`PROTECTED_WINDOWS_METHOD`], which never waits for a
    /// filter.
    protected_windows_lock: tokio::sync::Mutex<()>,
    /// Idle camera requests run in order, each reading the newest pick.
    camera_pick_lock: tokio::sync::Mutex<()>,
    /// Plan 279: cuts in the order they were pressed. Its own lock: a camera
    /// that is opening holds the one above for seconds.
    camera_cut_lock: tokio::sync::Mutex<()>,
    /// Plan 279: ready lists, each built and sent before the next.
    ready_list_lock: tokio::sync::Mutex<()>,
    /// Hide screen and Show screen go out in the order they were pressed.
    screen_privacy_presses: screen_privacy_press::ScreenPrivacyPresses,
    /// One settings batch in flight at a time.
    settings_flush: tokio::sync::Mutex<()>,
    /// The settings retry's deadline moved; the driver looks again.
    settings_retry: Notify,
    /// B11: one FFmpeg recheck `health.ping` at a time; a caller that waited
    /// shares the answer that came meanwhile instead of asking again.
    ffmpeg_ping: tokio::sync::Mutex<()>,
    /// B11: FFmpeg recheck answers so far, so a waiter knows one came.
    ffmpeg_answers: std::sync::atomic::AtomicU64,
    /// A live source read ended (or was dropped): a refresh that found it
    /// running waits for it, as Electron's `refresh()` returns the read in
    /// flight.
    live_read_done: Notify,
    /// S1.6b part 5d: the live audio queue has work nobody drains; the
    /// driver's drain takes it.
    live_audio_kick: Notify,
    /// S1.6b part 4c-2: the vertical stream's leg has a send (or its scene
    /// to put on again) nobody drains; the driver's drain takes it.
    vertical_leg_kick: Notify,
    /// A new connection found the talk show's room an earlier one held: the
    /// driver's rejoin runs beside the event receiver.
    talk_rejoin: Notify,
    /// S1.6a part 6b: the app's recordings folder capability issuer.
    output_authorizer: Mutex<Option<OutputAuthorizer>>,
    /// S1.6c: the bootstrap read Upcoming; the driver asks the platforms
    /// beside the event receiver.
    provider_refresh: Notify,
    /// S1.6c: the platform accounts, apart from the snapshot (`platforms`).
    platforms_tx: watch::Sender<crate::livestream::PlatformsState>,
    /// S1.6c: Stream details and Discord, apart from the snapshot.
    details_tx: watch::Sender<crate::livestream::DetailsState>,
    /// S1.6c: the chat commands, apart from the snapshot.
    chat_commands_tx: watch::Sender<chat_commands_store::ChatCommandsStore>,
    /// S1.6c: Upcoming, apart from the snapshot.
    scheduled_tx: watch::Sender<scheduled::ScheduledState>,
    /// S1.6c: the Go Live dialog, apart from the snapshot.
    go_live_tx: watch::Sender<go_live::GoLiveState>,
    /// P833: the split requests this backend rejected and the session-only
    /// output checks (`rejectedStreamOutputSplitKeys`, `sessionResults`).
    go_live_output: std::sync::Mutex<go_live::OutputMemory>,
    /// S1.6c: who owns the livestream's platform cleanup; the stop ends
    /// and completes it.
    platform: platform_lifecycle::PlatformLifecycle,
    /// S1.6c: Videorc Cloud's status, apart from the snapshot.
    cloud_tx: watch::Sender<cloud::CloudState>,
    /// S1.6g: the stream watchdog's alerts, apart from the snapshot (their
    /// titles carry a live clock).
    watchdog_tx: watch::Sender<watchdog_alerts::WatchdogState>,
    /// Destinations → Watchdog settings (`watchdog.settings.*`).
    watchdog_settings_tx: watch::Sender<watchdog_settings::WatchdogSettingsStore>,
    /// Destinations → After the stream (`streamReport.email.*`).
    stream_report_tx: watch::Sender<stream_report_store::StreamReportStore>,
    /// The Stream Manager's live dashboard, coalesced at most once a second.
    dashboard_tx: watch::Sender<crate::stream_manager::dashboard::LiveDashboard>,
    dashboard: Arc<Mutex<dashboard::DashboardInner>>,
    /// Live chat for the Stream Manager (and Studio's Chat section later).
    live_chat_tx: watch::Sender<crate::chat::LiveChat>,
    #[cfg(debug_assertions)]
    smoke_chat_highlight_tx: watch::Sender<Option<live_chat::SmokeChatHighlightSeed>>,
    #[cfg(debug_assertions)]
    smoke_library_cloud_tx: watch::Sender<Option<cloud_clips::SmokeLibraryCloudSeed>>,
    #[cfg(debug_assertions)]
    smoke_avatar_parity_tx: watch::Sender<Option<SmokeAvatarParitySeed>>,
    #[cfg(debug_assertions)]
    smoke_scene_banners_parity_tx: watch::Sender<Option<SmokeSceneBannersParitySeed>>,
    /// Chat removals (`liveChat.moderationOperation` ledger).
    moderation_tx: watch::Sender<Vec<crate::stream_manager::removal::ModerationOperation>>,
    /// The remote-control surface's publisher and the intents waiting
    /// (`remote`).
    remote: Mutex<remote::RemotePublisher>,
    /// Audit U20: [`remote::ProgramOverlays`], for the Preview's empty state.
    program_overlays_tx: watch::Sender<remote::ProgramOverlays>,
    /// The surface changed; the driver publishes it.
    remote_publish_kick: Notify,
    /// A remote intent waits; the driver runs it.
    remote_intent_kick: Notify,
    /// The remotes' lists want reading on this connection (`remote_lists`).
    remote_lists_kick: Notify,
    /// A new connection wants the SRT input read (`srt_input`).
    srt_input_kick: Notify,
    /// A new connection wants the on-device models read (`models`).
    models_kick: Notify,
    /// The takeover on air, for its microphone mute (`takeover_mute`).
    takeover_pending: Mutex<takeover_mute::TakeoverPending>,
    /// The takeover changed or wants reading; the driver commits it.
    takeover_kick: Notify,
    /// Serializes direct takeover actions (`remote_takeover_*`) with the
    /// background `screens.active.changed` mute driver so a delayed event
    /// never undoes a manual mute made after `screens.clear`.
    takeover_commit: tokio::sync::Mutex<()>,
    /// Chat on stream's driver memory (`chat_overlay`).
    chat_overlay: Mutex<chat_overlay::ChatOverlayState>,
    /// The overlay layout changed; chat on stream looks again.
    chat_overlay_kick: Notify,
    /// The Studio's agent-intent link, surface publisher, and FIFO lane (`agent`).
    agent: Mutex<agent::AgentLinkState>,
    /// The agent surface changed; the driver publishes it.
    agent_publish_kick: Notify,
    /// An agent intent waits on the FIFO agents lane; the driver runs it.
    agent_intent_kick: Notify,
    /// Plan 268: the scene to put on stream when the countdown ends.
    countdown_scene: Mutex<Option<String>>,
    countdown_kick: Notify,
    /// A new connection wants `agent.intent.listen` and `agents.status`.
    agent_connect_kick: Notify,
    /// The last `replay.state` the snapshot was published for: the backend
    /// re-sends an unchanged one every second, and each publish wakes every
    /// snapshot subscriber (Sidekick redraws the whole window for it).
    last_replay_state: Mutex<Option<Value>>,
}

impl<B: StudioBackend> Studio<B> {
    pub fn new(backend: Arc<B>, config: StudioConfig) -> Self {
        let mut inner = Inner {
            connection: Connection::Waiting,
            snapshots: 0,
            bootstrapped: false,
            bootstrap_generation: 0,
            session: SessionState::new(),
            sources: SourcesState::default(),
            health: HealthSummary::default(),
            settings: UiSettingsCache::new(),
            journal: SettingsJournal::open(config.settings_journal.clone()),
            settings_retry_step: 0,
            settings_retry_due: None,
            electron_local_storage: config
                .electron_local_storage
                .as_deref()
                .is_some_and(std::path::Path::is_dir),
            settings_hold_noticed: false,
            capture: CaptureMemory::new(config.clock),
            views: None,
            backgrounds: None,
            finalization: None,
            last_error: None,
            live_streaming: None,
            live_output_video: None,
            exclusion: Exclusion::default(),
            notices: SessionNotices::new(),
            latency: latency::LatencyTracker::new(),
            stop_question_target: None,
            scenes: scenes::ScenesCore::default(),
            live_sources: live_sources::LiveSources::default(),
            #[cfg(debug_assertions)]
            smoke_live_sources_override: None,
            #[cfg(debug_assertions)]
            smoke_on_air_override: false,
            #[cfg(debug_assertions)]
            smoke_runtime_notice_override: None,
            #[cfg(debug_assertions)]
            smoke_microphone_notice_override: None,
            #[cfg(debug_assertions)]
            smoke_empty_takeovers_override: false,
            #[cfg(debug_assertions)]
            smoke_screen_privacy_override: None,
            #[cfg(debug_assertions)]
            smoke_room_screen_privacy_override: None,
            #[cfg(debug_assertions)]
            smoke_devices_override: None,
            #[cfg(debug_assertions)]
            smoke_clip_available_override: None,
            live_due: None,
            source_reasons: [None, None, None],
            #[cfg(debug_assertions)]
            smoke_camera_reason_override: None,
            #[cfg(debug_assertions)]
            smoke_microphone_reason_override: None,
            announced_returns: Vec::new(),
            captions_status: None,
            captions_skip: None,
            entitlements: None,
            low_light: camera_low_light::LowLightCore::default(),
            srt_input: srt_input::SrtInputCore::default(),
            models: models::ModelsCore::default(),
            warm_mic: warm_microphone::WarmMicCore::default(),
            system_audio_issue: None,
            system_audio_join: None,
            live_audio: None,
            live_audio_start: None,
            live_audio_start_in_flight: false,
            live_audio_applied: None,
            live_audio_waiters: live_audio::MicrophoneWaiters::default(),
            live_audio_tokens: 0,
            live_audio_telemetry: live_audio::LiveAudioTelemetry::default(),
            #[cfg(debug_assertions)]
            live_audio_hold: None,
            recordings_folder_facts: None,
            clips: clips_actions::ClipsCore::default(),
            scene_edit_mode: false,
            banners_revision: 0,
            performance: Default::default(),
            owed_check: Default::default(),
            vertical_leg: vertical_leg::VerticalLeg::default(),
            ready_cameras_off: false,
        };
        // Writes a previous run journaled wait in the cache until the
        // snapshot is in; then they are sent.
        for (key, value) in inner.journal.puts().clone() {
            inner.settings.put_local(&key, value);
        }
        for key in inner.journal.deletes().clone() {
            inner.settings.delete_local(&key);
        }
        let (snapshot, _) = watch::channel(Self::snapshot_of(&mut inner));
        let (effects, _) = broadcast::channel(EFFECT_CHANNEL_CAPACITY);
        let (notices, _) = broadcast::channel(NOTICE_CHANNEL_CAPACITY);
        let (telemetry, _) = watch::channel(HealthTelemetry::default());
        let (levels, _) = watch::channel(audio_levels::MicLevels::default());
        let (platforms_tx, _) = watch::channel(crate::livestream::PlatformsState::default());
        let (details_tx, _) = watch::channel(crate::livestream::DetailsState::default());
        let (chat_commands_tx, _) =
            watch::channel(chat_commands_store::ChatCommandsStore::default());
        let (scheduled_tx, _) = watch::channel(scheduled::ScheduledState::default());
        let (go_live_tx, _) = watch::channel(go_live::GoLiveState::default());
        let (cloud_tx, _) = watch::channel(cloud::CloudState::default());
        let (watchdog_tx, _) = watch::channel(watchdog_alerts::WatchdogState::default());
        let (watchdog_settings_tx, _) =
            watch::channel(watchdog_settings::WatchdogSettingsStore::default());
        let (stream_report_tx, _) =
            watch::channel(stream_report_store::StreamReportStore::default());
        let (dashboard_tx, _) =
            watch::channel(crate::stream_manager::dashboard::LiveDashboard::default());
        let dashboard = Arc::new(Mutex::new(dashboard::DashboardInner::new(&now_iso())));
        let (live_chat_tx, _) = watch::channel(crate::chat::LiveChat::default());
        #[cfg(debug_assertions)]
        let (smoke_chat_highlight_tx, _) = watch::channel(None);
        #[cfg(debug_assertions)]
        let (smoke_library_cloud_tx, _) = watch::channel(None);
        #[cfg(debug_assertions)]
        let (smoke_avatar_parity_tx, _) = watch::channel(None);
        #[cfg(debug_assertions)]
        let (smoke_scene_banners_parity_tx, _) = watch::channel(None);
        let (moderation_tx, _) = watch::channel(Vec::new());
        Self {
            backend,
            config,
            inner: Mutex::new(inner),
            snapshot,
            published: Mutex::new(0),
            effects,
            notices,
            telemetry,
            levels,
            support_bundle: tokio::sync::Mutex::new(()),
            in_flight: Mutex::new(None),
            stop_in_flight: Mutex::new(None),
            start_lock: tokio::sync::Mutex::new(()),
            stop_lock: tokio::sync::Mutex::new(()),
            exclusion_lock: tokio::sync::Mutex::new(()),
            screen_stop_lock: tokio::sync::Mutex::new(()),
            screen_visibility_lock: tokio::sync::Mutex::new(()),
            screen_show_lock: tokio::sync::Mutex::new(()),
            protected_windows_lock: tokio::sync::Mutex::new(()),
            camera_pick_lock: tokio::sync::Mutex::new(()),
            camera_cut_lock: tokio::sync::Mutex::new(()),
            ready_list_lock: tokio::sync::Mutex::new(()),
            screen_privacy_presses: Default::default(),
            settings_flush: tokio::sync::Mutex::new(()),
            settings_retry: Notify::new(),
            ffmpeg_ping: tokio::sync::Mutex::new(()),
            ffmpeg_answers: std::sync::atomic::AtomicU64::new(0),
            live_read_done: Notify::new(),
            live_audio_kick: Notify::new(),
            vertical_leg_kick: Notify::new(),
            talk_rejoin: Notify::new(),
            output_authorizer: Mutex::new(None),
            provider_refresh: Notify::new(),
            platforms_tx,
            details_tx,
            chat_commands_tx,
            scheduled_tx,
            go_live_tx,
            go_live_output: std::sync::Mutex::default(),
            platform: platform_lifecycle::PlatformLifecycle::default(),
            cloud_tx,
            watchdog_tx,
            watchdog_settings_tx,
            stream_report_tx,
            dashboard_tx,
            dashboard,
            live_chat_tx,
            #[cfg(debug_assertions)]
            smoke_chat_highlight_tx,
            #[cfg(debug_assertions)]
            smoke_library_cloud_tx,
            #[cfg(debug_assertions)]
            smoke_avatar_parity_tx,
            #[cfg(debug_assertions)]
            smoke_scene_banners_parity_tx,
            moderation_tx,
            remote: Mutex::new(remote::RemotePublisher::default()),
            program_overlays_tx: watch::channel(remote::ProgramOverlays::default()).0,
            remote_publish_kick: Notify::new(),
            remote_intent_kick: Notify::new(),
            remote_lists_kick: Notify::new(),
            srt_input_kick: Notify::new(),
            models_kick: Notify::new(),
            takeover_pending: Mutex::new(takeover_mute::TakeoverPending::default()),
            takeover_kick: Notify::new(),
            takeover_commit: tokio::sync::Mutex::new(()),
            chat_overlay: Mutex::new(chat_overlay::ChatOverlayState::default()),
            chat_overlay_kick: Notify::new(),
            agent: Mutex::new(agent::AgentLinkState::default()),
            agent_publish_kick: Notify::new(),
            agent_intent_kick: Notify::new(),
            countdown_scene: Mutex::new(None),
            countdown_kick: Notify::new(),
            agent_connect_kick: Notify::new(),
            last_replay_state: Mutex::new(None),
        }
    }

    /// The state, as it changes.
    ///
    /// Make the receiver before the first look at the state, and before the
    /// task that waits on it: this one, [`Self::cloud`]'s and every other. A
    /// receiver counts all that came before it as seen. Made inside
    /// `cx.spawn(async move …)`, it misses what changes between the first look
    /// and the task's first turn, and with nothing after that the screen keeps
    /// showing what was (seen as an endless "Starting Videorc…", #3474). A task
    /// that looks first and waits then is fine as it is.
    pub fn watch(&self) -> watch::Receiver<StudioSnapshot> {
        self.snapshot.subscribe()
    }

    /// Debug-only watch channel for Avatar onboarding and Alive creator
    /// parity proofs (`studio-avatar-parity-seed`, `P1077`-`P1093`,
    /// `P1133`-`P1149`). Never triggers real cloud AI calls.
    #[cfg(debug_assertions)]
    pub fn smoke_avatar_parity(&self) -> watch::Receiver<Option<SmokeAvatarParitySeed>> {
        self.smoke_avatar_parity_tx.subscribe()
    }

    /// Debug-only current Avatar parity seed snapshot.
    #[cfg(debug_assertions)]
    pub fn smoke_avatar_parity_now(&self) -> Option<SmokeAvatarParitySeed> {
        self.smoke_avatar_parity_tx.borrow().clone()
    }

    /// Debug-only seam (`studio-avatar-parity-seed`): seeds or clears Avatar
    /// onboarding and Alive creator states locally with zero AI spend.
    #[cfg(debug_assertions)]
    pub fn seed_avatar_parity_for_smoke(&self, seed: SmokeAvatarParitySeed) {
        if seed.clear {
            self.smoke_avatar_parity_tx.send_replace(None);
        } else {
            self.smoke_avatar_parity_tx.send_replace(Some(seed));
        }
    }

    /// Debug-only watch channel for Scene inspector, Camera Background,
    /// Overlay inspector, and Banners/Images parity proofs (`P543`-`P615`).
    #[cfg(debug_assertions)]
    pub fn smoke_scene_banners_parity(
        &self,
    ) -> watch::Receiver<Option<SmokeSceneBannersParitySeed>> {
        self.smoke_scene_banners_parity_tx.subscribe()
    }

    /// Debug-only current Scene/Banners parity seed snapshot.
    #[cfg(debug_assertions)]
    pub fn smoke_scene_banners_parity_now(&self) -> Option<SmokeSceneBannersParitySeed> {
        self.smoke_scene_banners_parity_tx.borrow().clone()
    }

    /// Debug-only seam (`studio-scene-banners-parity-seed`): seeds or clears
    /// Scene/Banners edge states locally for parity proof.
    #[cfg(debug_assertions)]
    pub fn seed_scene_banners_parity_for_smoke(&self, seed: SmokeSceneBannersParitySeed) {
        if seed.clear {
            self.smoke_scene_banners_parity_tx.send_replace(None);
        } else {
            self.smoke_scene_banners_parity_tx.send_replace(Some(seed));
        }
    }

    pub fn snapshot(&self) -> StudioSnapshot {
        self.snapshot.borrow().clone()
    }

    /// What the UI must do, as it happens.
    pub fn effects(&self) -> broadcast::Receiver<SessionEffect> {
        self.effects.subscribe()
    }

    /// S3.0f: the toasts to show and dismiss, as they happen.
    pub fn notices(&self) -> broadcast::Receiver<NoticeCommand> {
        self.notices.subscribe()
    }

    pub fn backend(&self) -> &Arc<B> {
        &self.backend
    }

    /// S3.0g: the Health page's telemetry, as it changes.
    pub fn telemetry(&self) -> watch::Receiver<HealthTelemetry> {
        self.telemetry.subscribe()
    }

    /// S3.1a: the telemetry as it is now.
    pub fn telemetry_now(&self) -> HealthTelemetry {
        self.telemetry.borrow().clone()
    }

    /// S1.6b part 5c: the bus's levels, as each `audio.levels` arrives (the
    /// microphone and System audio meters read them).
    pub fn mic_levels(&self) -> watch::Receiver<audio_levels::MicLevels> {
        self.levels.subscribe()
    }

    /// Feeds the client's events until it closes, and runs the settings
    /// retries when they fall due. S1.6b part 5d: the live audio queue
    /// drains beside the events, so an `audio.processing.update` in flight
    /// never holds them up. S1.6b part 4c-2: the vertical stream's live
    /// sends the same. The remote surface's publishes and the remote
    /// intents run beside them too (`remote`), and chat on stream
    /// (`chat_overlay`).
    pub async fn drive(self: Arc<Self>, events: broadcast::Receiver<BackendEvent>) {
        tokio::select! {
            () = self.drive_events(events) => {}
            () = self.drive_levels() => {}
            () = self.drain_live_audio_when_kicked() => {}
            () = self.drain_vertical_leg_when_kicked() => {}
            () = self.publish_remote_surface_when_kicked() => {}
            () = self.run_remote_intents_when_kicked() => {}
            () = self.read_remote_lists_when_kicked() => {}
            () = self.read_srt_input_when_kicked() => {}
            () = self.read_models_when_kicked() => {}
            () = self.drive_takeover_mute() => {}
            () = self.drive_chat_overlay() => {}
            () = self.connect_agent_link_when_kicked() => {}
            () = self.publish_agent_surface_when_kicked() => {}
            () = self.run_agent_intents_when_kicked() => {}
            () = self.switch_after_countdown_when_kicked() => {}
        }
    }

    /// The meters from the client's own levels channel
    /// ([`StudioBackend::levels`]): the latest typed reading only, so a busy
    /// moment skips to the current level instead of working through old
    /// ones, and nothing else waits behind them. Never ends (a backend
    /// without the channel feeds the untyped arm in `drive_events`).
    async fn drive_levels(self: &Arc<Self>) {
        if let Some(mut levels) = self.backend.levels() {
            while levels.changed().await.is_ok() {
                let reading = levels.borrow_and_update().clone();
                if let Some(reading) = reading {
                    self.levels
                        .send_modify(|meters| meters.read_event(&reading.event, reading.at));
                }
            }
        }
        std::future::pending::<()>().await;
    }

    async fn drive_events(self: &Arc<Self>, mut events: broadcast::Receiver<BackendEvent>) {
        // Upcoming's provider check runs here beside the receiver, never
        // inside an event's handling; a reconnect's check replaces (drops)
        // the last one.
        let mut providers: Option<BoxFuture<'_, ()>> = None;
        // The talk show's rejoin after a backend restart runs here the same
        // way; a newer connection's attempt replaces (drops) the last one.
        let mut rejoin: Option<BoxFuture<'_, ()>> = None;
        loop {
            let (due, live_due, low_light_due, clips_due, warm_due, ffmpeg_due) = {
                let inner = self.lock();
                (
                    inner.settings_retry_due,
                    inner.live_due.map(|(at, ..)| at),
                    inner.low_light.due.as_ref().map(|read| read.at),
                    inner.clips.due,
                    inner.warm_mic.due.as_ref().map(|due| due.at),
                    inner.health.ffmpeg_recheck_due,
                )
            };
            // B11: a timed-out FFmpeg probe asked again.
            let ffmpeg_recheck = async move {
                match ffmpeg_due {
                    Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
                    None => std::future::pending().await,
                }
            };
            // The standing-by microphone's arm or disarm, and its retries.
            let warm_request = async move {
                match warm_due {
                    Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
                    None => std::future::pending().await,
                }
            };
            // S1.6a part 6c: the Clips ring's pass (`scheduleReplayReconcile`).
            let clips_pass = async move {
                match clips_due {
                    Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
                    None => std::future::pending().await,
                }
            };
            let retry = async move {
                match due {
                    Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
                    None => std::future::pending().await,
                }
            };
            // S1.6b part 5a: the live switch's 250 ms proof read, and a new
            // session's first read of its sources.
            let live_read = async move {
                match live_due {
                    Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
                    None => std::future::pending().await,
                }
            };
            // S1.6b part 5b: the camera's low-light read, and its retries.
            let low_light_read = async move {
                match low_light_due {
                    Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
                    None => std::future::pending().await,
                }
            };
            let asking = async {
                match providers.as_mut() {
                    Some(asking) => asking.await,
                    None => std::future::pending().await,
                }
            };
            let rejoining = async {
                match rejoin.as_mut() {
                    Some(rejoining) => rejoining.await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                received = events.recv() => match received {
                    Ok(event) => self.handle_event(event).await,
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        self.handle_event(BackendEvent::ClientLagged { skipped })
                            .await;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                () = asking => providers = None,
                () = rejoining => rejoin = None,
                () = self.talk_rejoin.notified() => {
                    rejoin = Some(self.rejoin_talk_room().boxed());
                }
                () = self.provider_refresh.notified() => {
                    let generation = self.lock().bootstrap_generation;
                    providers = Some(self.refresh_upcoming_providers(generation).boxed());
                }
                () = retry => self.retry_settings().await,
                () = live_read => self.live_sources_due().await,
                () = low_light_read => self.camera_low_light_due().await,
                () = warm_request => self.warm_microphone_due().await,
                () = clips_pass => self.spawn_clips_pass(),
                () = ffmpeg_recheck => self.spawn_ffmpeg_recheck(),
                () = self.settings_retry.notified() => {}
            }
        }
    }

    /// One event from the typed client.
    pub async fn handle_event(&self, event: BackendEvent) {
        match event {
            BackendEvent::Ready(connection) => {
                let generation = {
                    let mut inner = self.lock();
                    inner.connection = Connection::Connected {
                        pid: connection.pid,
                    };
                    inner.scenes.switch.follow_backend(connection.pid);
                    inner.bootstrapped = false;
                    // #2786: this backend's bootstrap reconciles again.
                    inner.sources.working_sources_reconciled = false;
                    inner.bootstrap_generation += 1;
                    inner.bootstrap_generation
                };
                // The new backend holds no remote surface: the bootstrap's
                // publish sends it again.
                self.forget_remote_connection();
                self.agent_lock().forget_connection();
                self.forget_chat_overlay_connection();
                // A new backend's first `replay.state` publishes, even when
                // it reads as the last one did before the reconnect.
                *self
                    .last_replay_state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                // P833: a reconnect may be a different backend build.
                self.forget_session_output_checks(false);
                self.publish();
                // Before anything can start a capture on this backend.
                self.tell_new_backend_protected_windows().await;
                self.bootstrap(generation).await;
                // The takeover on air on this backend: a relaunch reads none
                // and releases a mute the last run left (`takeover_mute`).
                self.read_takeover_after_bootstrap();
                // The remotes' lists on this backend, read once beside the
                // events (`remote_lists`).
                self.kick_remote_lists(false);
                self.srt_input_kick.notify_one();
                self.models_kick.notify_one();
                // Plan 209 S6: register this Studio socket as the agent-intent
                // listener (`agent.intent.listen`) and read `agents.status`.
                self.kick_agent_connect();
                // S1.6b part 5d: a session that runs on this connection.
                self.follow_live_audio().await;
                // The talk show's room an earlier connection held: back in
                // it by itself (the bootstrap read this backend's status).
                if self.talk_room_rejoin_due().is_some() {
                    self.talk_rejoin.notify_one();
                }
            }
            BackendEvent::RecordingStatus(status) => {
                let (effects, state_changed, clips_woke) = {
                    let mut inner = self.lock();
                    let previous = inner.session.status().state.clone();
                    let start_outlasts = inner.session.start_outlasts(&status);
                    let effects = inner
                        .session
                        .apply_reported_status(*status.clone(), Instant::now());
                    let state_changed = std::mem::discriminant(&previous)
                        != std::mem::discriminant(&inner.session.status().state);
                    // S1.6a part 6c: a session ended or began; the switch
                    // decides what the ring does next.
                    let heard = if start_outlasts {
                        *status.clone()
                    } else {
                        inner.session.status().clone()
                    };
                    let clips_woke = inner.clips_on_recording_status(&previous, &heard);
                    (effects, state_changed, clips_woke)
                };
                let _ = self.handle_dashboard_event(
                    crate::client::names::RECORDING_STATUS,
                    &serde_json::to_value(status.as_ref()).unwrap_or(Value::Null),
                );
                if clips_woke {
                    self.settings_retry.notify_one();
                }
                self.publish();
                self.emit_all(effects);
                // S1.6b part 5d: the live audio sync follows the session.
                self.follow_live_audio().await;
                // S1.6b part 5a: a returned pick is offered only while a
                // session runs.
                self.announce_returning_sources().await;
                // The working sources follow the session's state, as
                // Electron's reconcile effect depends on `recording.state`:
                // a camera or screen that went missing while a session ran
                // is reconciled once it ends (the reconcile's own guard
                // skips an active session or a start on its way).
                if state_changed {
                    self.reconcile_working_sources().await;
                }
            }
            BackendEvent::SceneChanged(scene) => {
                self.lock().land_scene(*scene);
                self.publish();
            }
            BackendEvent::DevicesChanged(devices) => {
                self.lock().sources.set_devices(*devices);
                self.publish();
                self.flush_scene_writes().await;
                // S1.6b part 5a: the working sources against the new list,
                // and a pick that came back.
                self.reconcile_working_sources().await;
                self.announce_returning_sources().await;
            }
            BackendEvent::HealthEvent(event) => {
                let commands = {
                    let mut guard = self.lock();
                    let inner = &mut *guard;
                    let commands = inner.notices.on_health_event(
                        &event,
                        session_context(&inner.session),
                        Instant::now(),
                    );
                    // S1.6b part 5c: System audio's issue for its session.
                    if let (Some(issue), Some(session_id)) = (
                        audio_mixer::system_audio_issue_from_code(&event.code),
                        event.session_id.clone(),
                    ) {
                        inner.system_audio_issue = Some((session_id, issue));
                    }
                    let overrun_message = event.message.clone();
                    if inner.health.push_event(*event) {
                        inner.session.note_stop_overrun_message(overrun_message);
                    }
                    commands
                };
                self.publish();
                self.post(commands);
            }
            BackendEvent::RecordingFinalization(event) => {
                let commands = {
                    let mut inner = self.lock();
                    let commands = inner.notices.on_finalization(&event);
                    inner.finalization = Some(*event);
                    commands
                };
                self.publish();
                self.post(commands);
            }
            BackendEvent::EventsLagged(_) | BackendEvent::ClientLagged { .. } => {
                // State built from events must be read again. The SRT signal
                // first: Go Live must not trust it while the rest reads.
                self.lock().srt_input.mark_stale();
                self.lock().models.mark_stale();
                self.publish();
                self.srt_input_kick.notify_one();
                self.models_kick.notify_one();
                let _ =
                    self.handle_dashboard_event(crate::client::names::EVENTS_LAGGED, &Value::Null);
                self.resync().await;
                self.follow_live_audio().await;
                self.kick_remote_lists(true);
            }
            BackendEvent::ConnectionClosed { reason } => {
                {
                    let mut inner = self.lock();
                    inner.connection = Connection::Disconnected { reason };
                    inner.bootstrapped = false;
                    inner.health.clear_backend();
                    inner.sources.forget_devices();
                    inner.srt_input.forget();
                    inner.models.forget();
                    inner.clips.forget_backend();
                }
                self.forget_remote_connection();
                self.agent_lock().forget_connection();
                self.forget_chat_overlay_connection();
                self.publish();
                // S1.6b part 5d: the engine is away: the live sync ends.
                self.follow_live_audio().await;
            }
            // A remote's key press: the driver runs it beside the events
            // (a Record start never holds them up) and acks it.
            BackendEvent::RemoteIntent(envelope) => self.queue_remote_intent(*envelope),
            BackendEvent::Untyped { event, payload } if event == srt_input::CHANGED_EVENT => {
                self.srt_input_changed(payload);
            }
            BackendEvent::Untyped { event, payload } if event == models::CHANGED_EVENT => {
                self.models_changed(payload);
            }
            // L2's S1.4 adds `ui.settings.changed`; the client passes it on
            // as JSON until the protocol names it.
            BackendEvent::Untyped { event, payload }
                if event == videorc_protocol::ui_settings::UI_SETTINGS_CHANGED_EVENT =>
            {
                match serde_json::from_value::<videorc_protocol::ui_settings::UiSettingsChange>(
                    payload,
                ) {
                    Ok(change) => {
                        let applied = {
                            let mut inner = self.lock();
                            let pending = inner.journal.keys();
                            inner.settings.apply_change_keeping(
                                &change,
                                Some(&self.config.writer_id),
                                &pending,
                            )
                        };
                        if applied {
                            self.publish();
                            // S1.6b part 5d: another window's audio edit
                            // reaches the session too.
                            self.follow_live_audio().await;
                        }
                    }
                    Err(error) => self
                        .config
                        .logger
                        .warn(format!("Studio: \"{event}\" did not read ({error}).")),
                }
            }
            // S1.6b part 5c: the microphone and System audio meters read
            // these (the Session line's sliver lands with its section).
            BackendEvent::Untyped { event, payload } if event == AUDIO_LEVELS_EVENT => {
                let now = Instant::now();
                self.levels.send_modify(|levels| levels.read(&payload, now));
            }
            // S1.6b part 5a: the session's whole source authority, read again.
            BackendEvent::Untyped { event, .. } if event == live_sources::SOURCES_CHANGED_EVENT => {
                self.kick_live_sources_read().await;
            }
            // Chat on stream reads the box's switches and rect from here.
            BackendEvent::Untyped { event, payload }
                if event == crate::chat::overlay::LAYOUT_EVENT =>
            {
                self.set_chat_overlay_layout(payload);
            }
            // Plan 268: the countdown ended on a scene; it goes on stream.
            BackendEvent::Untyped { event, payload } if event == countdown::FINISHED_EVENT => {
                self.countdown_finished(&payload);
            }
            // Plan 279 M8: Clips stay off while a Sync check runs.
            BackendEvent::Untyped { event, payload }
                if event == crate::cameras::sync::CHECK_CHANGED_EVENT =>
            {
                self.sync_check_changed(&payload);
            }
            // A takeover went on air or ended: its microphone mute follows.
            BackendEvent::Untyped { event, payload }
                if event == takeover_mute::ACTIVE_CHANGED_EVENT =>
            {
                self.follow_remote_takeover(&payload);
                self.takeover_changed(!payload.is_null());
            }
            // The remotes' lists (`remote_lists`).
            BackendEvent::Untyped { event, payload } if remote_lists::follows(&event) => {
                self.follow_remote_list(&event, &payload);
            }
            // S1.6b part 5b: the Captions row's word.
            BackendEvent::Untyped { event, payload }
                if event == sources_section::CAPTIONS_STATUS_EVENT =>
            {
                self.apply_captions_status(payload);
            }
            // The plan changed: Go Live's entitlement gates follow it.
            BackendEvent::Untyped { event, payload }
                if event == crate::captions::methods::ENTITLEMENTS_EVENT =>
            {
                self.apply_entitlements(&payload);
            }
            BackendEvent::Untyped { event, payload } => {
                // S1.6c: the live area's events are its own.
                // The dashboard folds several of the same events the other
                // stores do (`stream.targets`, `stream.health`); it never
                // owns the early return.
                let _ = self.handle_dashboard_event(&event, &payload);
                // Destinations' account-bound sections read afresh.
                self.handle_account_event(&event).await;
                if self.handle_agent_event(&event, &payload) {
                    return;
                }
                if self.handle_performance_event(&event, &payload).await
                    || self.handle_live_chat_event(&event, &payload)
                    || self.handle_moderation_event(&event, &payload)
                    || self.handle_chat_commands_event(&event, &payload)
                    || self.handle_watchdog_event(&event, &payload)
                    || self.handle_cloud_event(&event, &payload).await
                    || self.handle_platforms_event(&event, &payload).await
                    || self.handle_details_event(&event, &payload).await
                    || self.handle_scheduled_event(&event).await
                {
                    return;
                }
                if event == go_live::X_PLAYBACK_EVENT {
                    self.apply_x_playback(&payload).await;
                    return;
                }
                // The Health page's telemetry (`stream.targets` feeds both it
                // and the toasts).
                let generation = self.lock().bootstrap_generation;
                self.telemetry.send_if_modified(|telemetry| {
                    telemetry.apply_for_generation(
                        &event,
                        payload.clone(),
                        Instant::now(),
                        generation,
                    )
                });
                // S1.6a part 6c: the camera's live edge and first frame, and
                // Linux's portal share, for the Clips ring.
                if event == health::PREVIEW_CAMERA_STATUS_EVENT
                    || event == health::PREVIEW_SCREEN_STATUS_EVENT
                {
                    self.clips_preview_status(&event, &payload);
                }
                // An unchanged `replay.state` (sent every second) still reaches
                // the notices and the ring, but publishes nothing new.
                let replay = event == crate::client::names::REPLAY_STATE && {
                    let mut last = self
                        .last_replay_state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let changed = last.as_ref() != Some(&payload);
                    if changed {
                        *last = Some(payload.clone());
                    }
                    changed
                };
                let commands = self.untyped_notices(&event, payload);
                if !commands.is_empty() {
                    self.post(commands);
                }
                // The Output page's Clips section reads the ring's state.
                if replay {
                    self.publish();
                }
            }
            BackendEvent::PreviewSurfaceStatus(status) => {
                if let Ok(payload) = serde_json::to_value(&*status) {
                    self.telemetry.send_modify(|telemetry| {
                        telemetry.apply(
                            health::PREVIEW_SURFACE_STATUS_EVENT,
                            payload,
                            Instant::now(),
                        );
                    });
                }
            }
            // The preview lane (L1) reads these.
            BackendEvent::CompositorStatus(_)
            | BackendEvent::PreviewFrameReady(_)
            | BackendEvent::Unreadable { .. } => {}
        }
    }

    /// The toasts for the events the client does not type. A payload that
    /// does not read is logged and toasts nothing.
    fn untyped_notices(&self, event: &str, payload: Value) -> Vec<NoticeCommand> {
        use crate::client::names;
        fn read<T: serde::de::DeserializeOwned>(
            logger: &Logger,
            event: &str,
            payload: Value,
        ) -> Option<T> {
            match serde_json::from_value(payload) {
                Ok(value) => Some(value),
                Err(error) => {
                    logger.warn(format!(
                        "Studio: \"{event}\" did not read for its toast ({error})."
                    ));
                    None
                }
            }
        }
        let logger = &self.config.logger;
        match event {
            names::STREAM_TARGETS => read::<StreamTargetsSnapshot>(logger, event, payload)
                .map(|snapshot| self.lock().notices.on_stream_targets(&snapshot.targets))
                .unwrap_or_default(),
            names::REPLAY_STATE => read::<ReplayStateEvent>(logger, event, payload)
                .map(|state| {
                    let (commands, clips_woke) = {
                        let mut inner = self.lock();
                        // S1.6a part 6c: the ring's controller hears it too
                        // (a ring that died disarms until the next move).
                        let clips_woke = inner.clips_on_replay_state(&state);
                        (inner.notices.on_replay_state(&state), clips_woke)
                    };
                    if clips_woke {
                        self.settings_retry.notify_one();
                    }
                    commands
                })
                .unwrap_or_default(),
            names::REPLAY_SAVED => read::<ReplaySavedEvent>(logger, event, payload)
                .map(|saved| self.lock().notices.on_replay_saved(&saved))
                .unwrap_or_default(),
            names::REPLAY_SAVE_FAILED => read::<ReplaySaveFailedEvent>(logger, event, payload)
                .map(|failed| self.lock().notices.on_replay_save_failed(&failed))
                .unwrap_or_default(),
            names::CLIP_MARKED => read::<ClipMarkedEvent>(logger, event, payload)
                .map(|marked| {
                    let mut guard = self.lock();
                    let inner = &mut *guard;
                    inner.notices.on_clip_marked(
                        &marked,
                        inner.session.status(),
                        notices::OPEN_OUTPUT,
                    )
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// `recoverSessionRuntime`'s lookups: the Library's first page and,
    /// when a session needs them, its health events. A failed read is an
    /// empty one (the renderer's `catch(() => [])`).
    async fn recovery_lookups(
        &self,
        status: &RecordingStatus,
        prior: &session::PriorSession,
    ) -> Option<RuntimeRecovery> {
        let sessions = match self
            .backend
            .sessions_list(SessionListParams {
                cursor: None,
                limit: notices::SESSION_LIST_PAGE_LIMIT,
            })
            .await
        {
            Ok(page) => page.items,
            Err(error) => {
                self.config.logger.info(format!(
                    "Studio: the recovery read no Library rows ({}).",
                    error.message
                ));
                Vec::new()
            }
        };
        let plan = notices::session_runtime_recovery_plan(
            status,
            &sessions,
            prior.session_id.as_deref(),
            &prior.state,
        );
        let events = match &plan.health_session_id {
            Some(session_id) => self
                .backend
                .session_health_events(SessionDetailListParams {
                    session_id: session_id.clone(),
                    cursor: None,
                    limit: notices::SESSION_DETAIL_BUFFER_LIMIT,
                })
                .await
                .map(|page| page.events)
                .unwrap_or_default(),
            None => Vec::new(),
        };
        notices::complete_session_runtime_recovery(
            &plan,
            status,
            &events,
            &prior.state,
            prior.activity,
        )
    }

    /// The renderer's bootstrap effect: the reads in parallel, then the
    /// state in one go, then the recovery of what happened while away. A
    /// newer connection during the reads wins; these results are dropped.
    async fn bootstrap(&self, generation: u64) {
        let (health, devices, status, scene, settings) = tokio::join!(
            self.backend.health(),
            self.backend.devices(),
            self.backend.recording_status(),
            self.backend.scene(),
            self.settings_snapshot(),
        );
        let prior = self.lock().session.prior_session();
        let (effects, recover) = {
            let mut inner = self.lock();
            if inner.bootstrap_generation != generation {
                return;
            }
            let mut effects = Vec::new();
            let mut recover = None;
            // B11: this connection's rechecks start from the first wait.
            inner.health.reset_ffmpeg_recheck();
            match health {
                Ok(health) => inner.health.set_backend(health),
                Err(error) => {
                    self.note_error(&mut inner, "health.ping", &error);
                    // B11 review: with no answer Record reads "Checking the
                    // recorder…"; ask again rather than wait for a relaunch.
                    inner.health.advance_ffmpeg_recheck(Instant::now());
                }
            }
            match devices {
                Ok(devices) => inner.sources.set_devices(devices),
                Err(error) => self.note_error(&mut inner, "devices.list", &error),
            }
            match settings {
                Ok(snapshot) => {
                    let pending = inner.journal.keys();
                    inner.settings.hydrate_keeping(snapshot, &pending);
                    inner.settings_retry_step = 0;
                }
                Err(error) => {
                    self.note_error(&mut inner, "ui.settings.get", &error);
                    if !inner.settings.hydrated() {
                        self.schedule_settings_retry(&mut inner);
                    }
                }
            }
            // After the settings: they say by which ids the app knows the cameras.
            match scene {
                Ok(scene) => inner.land_scene(scene),
                Err(error) => self.note_error(&mut inner, "scene.get", &error),
            }
            match status {
                Ok(status) => {
                    // The renderer's bootstrap applies the status without the
                    // event handler's news: an Idle read after a reconnect
                    // never says "Recording saved" (a session that died
                    // while away comes back from the recovery below).
                    effects.extend(
                        inner
                            .session
                            .apply_reported_status(status.clone(), Instant::now())
                            .into_iter()
                            .filter(|effect| {
                                !matches!(
                                    effect,
                                    SessionEffect::SessionFinished { .. }
                                        | SessionEffect::RecordingSaved { .. }
                                )
                            }),
                    );
                    // A session ran, runs, or failed: what happened while the
                    // Studio was away is looked up below (S3.0f).
                    if prior.was_active
                        || matches!(
                            status.state,
                            RecordingState::Recording
                                | RecordingState::Streaming
                                | RecordingState::Failed
                        )
                    {
                        recover = Some(status);
                    }
                }
                Err(error) => self.note_error(&mut inner, "recording.status", &error),
            }
            (effects, recover)
        };
        // `recoverSessionRuntime`: the session that died while the Studio was
        // away (the status says so, or the Library row does), or the audio
        // input its session lost.
        let recovery = match &recover {
            Some(status) => self.recovery_lookups(status, &prior).await,
            None => None,
        };
        let (effects, commands) = {
            let mut guard = self.lock();
            if guard.bootstrap_generation != generation {
                return;
            }
            let inner = &mut *guard;
            let mut effects = effects;
            let mut commands = Vec::new();
            match recovery {
                Some(RuntimeRecovery::RecordingFailed { status, activity })
                    if !status.replay_only =>
                {
                    effects.extend(inner.session.recover_failure(
                        &status,
                        activity,
                        Instant::now(),
                    ));
                }
                Some(RuntimeRecovery::MicrophoneLost(event)) => {
                    commands.extend(
                        inner
                            .notices
                            .microphone_loss(&event, session_context(&inner.session)),
                    );
                }
                _ => {}
            }
            // B8: a session a Windows sign-out ended was reported above;
            // a later failure is Videorc's own again.
            inner.session.forget_ended_by_windows();
            commands.extend(inner.take_settings_hold_notice());
            inner.bootstrapped = true;
            (effects, commands)
        };
        self.publish();
        self.emit_all(effects);
        self.post(commands);
        // Health's reads, as the renderer's bootstrap makes them.
        self.read_telemetry(generation).await;
        if self.lock().bootstrap_generation != generation {
            return;
        }
        // Land journaled writes and the camera background migration before
        // allowing Preview to commit the first scene. The reconcile needs
        // camera telemetry to retain a disconnected pick, but must be ready
        // before account reads that can wait on the network.
        let _ = self.flush_settings().await;
        self.settle_camera_background_migration().await;
        if self.lock().bootstrap_generation != generation {
            return;
        }
        self.reconcile_working_sources().await;
        {
            let mut inner = self.lock();
            if inner.bootstrap_generation != generation {
                return;
            }
            // A reconcile that changed nothing (or was held) ends the wait.
            inner.sources.working_sources_reconciled = true;
        }
        self.publish();
        // S1.6b part 5b: the caption service's status, for the Captions row.
        self.read_captions_status(generation).await;
        // The plan, for Record's and Go Live's entitlement gates.
        self.read_entitlements(generation).await;
        // The Output page's performance check line.
        self.read_performance_check(generation).await;
        // S1.6a part 6c: the Clips ring's state, and the launch's arming.
        self.read_replay_status(generation).await;
        // S1.6c: the platform accounts, Stream details and Discord, the chat
        // commands, Upcoming, and Videorc Cloud.
        self.read_platforms().await;
        self.read_details().await;
        self.read_chat_commands().await;
        self.read_watchdog_settings().await;
        self.read_stream_report().await;
        self.read_scheduled().await;
        self.read_cloud().await;
        // S1.6g: the watchdog's open alerts (a relaunch mid-stream shows
        // the open card).
        self.read_watchdog().await;
        // The Stream Manager's live dashboard: seed a mid-show cloud room.
        self.read_dashboard().await;
        // Live chat for the Stream Manager.
        self.read_live_chat().await;
        // The other areas' first reads (the agents line, takeovers and the
        // soundboard, Sidekick, destinations, chat commands, scheduled
        // streams, the performance check, Hide screen and captions) land
        // with them (S1.6b to S1.6e).
    }

    /// S3.0g: `diagnostics.stats` and the four `preview.*.status` reads of
    /// the renderer's bootstrap, into the telemetry; the events keep them
    /// current after. A read that fails leaves the last value (a backend
    /// without them, a test fake, answers nothing).
    async fn read_telemetry(&self, generation: u64) {
        const READS: [&str; 5] = [
            health::DIAGNOSTICS_STATS_EVENT,
            health::PREVIEW_LIVE_STATUS_EVENT,
            health::PREVIEW_SURFACE_STATUS_EVENT,
            health::PREVIEW_CAMERA_STATUS_EVENT,
            health::PREVIEW_SCREEN_STATUS_EVENT,
        ];
        let (stats, live, surface, camera, screen) = tokio::join!(
            self.backend.telemetry_read(READS[0]),
            self.backend.telemetry_read(READS[1]),
            self.backend.telemetry_read(READS[2]),
            self.backend.telemetry_read(READS[3]),
            self.backend.telemetry_read(READS[4]),
        );
        if self.lock().bootstrap_generation != generation {
            return;
        }
        let now = Instant::now();
        self.telemetry.send_modify(|telemetry| {
            for (name, read) in READS
                .into_iter()
                .zip([stats, live, surface, camera, screen])
            {
                if let Ok(payload) = read {
                    telemetry.apply_for_generation(name, payload, now, generation);
                }
            }
        });
    }

    /// Videorc's engine answers now (S3.10b: Reports' offline state).
    pub fn is_connected(&self) -> bool {
        matches!(self.lock().connection, Connection::Connected { .. })
    }

    /// S3.1a: `noteRecordClick`: a person's Record, Space, stop button, End
    /// livestream confirm or remote key arms the latency clock.
    pub fn note_record_click(&self, kind: LatencyKind) {
        self.lock().latency.mark(
            kind,
            latency::LatencyOrigin::Click,
            Instant::now(),
            epoch_ms(),
        );
    }

    /// S3.0g: Health's recording log (`DiagnosticsTab`'s `logSession`): the
    /// current session, else the newest in the Library, and its log lines
    /// (`loadSessionDetails`'s `sessions.logs.list`).
    pub async fn recording_log(&self) -> health_page::RecordingLog {
        let current_id = self.lock().session.status().session_id.clone();
        let sessions = match self
            .backend
            .sessions_list(SessionListParams {
                cursor: None,
                limit: notices::SESSION_LIST_PAGE_LIMIT,
            })
            .await
        {
            Ok(page) => page.items,
            Err(_) => Vec::new(),
        };
        let current = current_id
            .as_deref()
            .and_then(|id| sessions.iter().find(|session| session.id == id));
        let Some(session) = current.or(sessions.first()) else {
            return health_page::RecordingLog::default();
        };
        let mut log = health_page::RecordingLog {
            session_id: Some(session.id.clone()),
            title: Some(session.title.clone()),
            log_count: session.session_log_count,
            current: current.is_some(),
            ..health_page::RecordingLog::default()
        };
        match self
            .backend
            .session_logs(SessionDetailListParams {
                session_id: session.id.clone(),
                cursor: None,
                limit: notices::SESSION_DETAIL_BUFFER_LIMIT,
            })
            .await
        {
            Ok(page) => log.entries = page.entries,
            Err(error) => {
                self.config.logger.info(format!(
                    "Studio: Health read no log for {} ({}).",
                    session.id, error.message
                ));
                log.failed = true;
            }
        }
        log
    }

    /// S3.0g: `exportSupportBundle`. Refused at once while the engine is
    /// away (`Couldn't export a support bundle`, the reconnecting words);
    /// one export at a time. The bundle's path, or the failure's toast.
    pub async fn export_support_bundle(
        &self,
        renderer_diagnostics: Value,
    ) -> Option<Result<String, NoticeCommand>> {
        if !matches!(self.lock().connection, Connection::Connected { .. }) {
            return Some(Err(notices::support_bundle_export_failed(true)));
        }
        let Ok(_one) = self.support_bundle.try_lock() else {
            return None;
        };
        let params = json!({
            "appVersion": self.config.app_version,
            "rendererDiagnostics": renderer_diagnostics,
        });
        Some(match self.backend.support_bundle_export(params).await {
            Ok(result) => match result.get("path").and_then(Value::as_str) {
                Some(path) => Ok(path.to_string()),
                None => Err(notices::support_bundle_export_failed(false)),
            },
            Err(error) => {
                self.config.logger.warn(format!(
                    "Studio: the support bundle was not exported ({}: {}).",
                    error.code, error.message
                ));
                Err(notices::support_bundle_export_failed(
                    error.code == crate::client::codes::NOT_CONNECTED,
                ))
            }
        })
    }

    /// Whether a support bundle export is running (`supportBundleExportPending`).
    pub fn support_bundle_pending(&self) -> bool {
        self.support_bundle.try_lock().is_err()
    }

    /// `ui.settings.get`, bounded by the renderer's hydrate deadline: past
    /// it the Studio carries on with the defaults (and takes no write) while
    /// the snapshot is retried. When the store was never filled from the
    /// Electron `localStorage` on disk (the hold), this app runs Electron's
    /// one-time migration first and answers the store as it is after it; a
    /// migration that does not finish leaves the hold (and its notice), and
    /// the log says why.
    async fn settings_snapshot(&self) -> Result<UiSettingsSnapshot, RpcError> {
        let snapshot = self.settings_snapshot_once().await?;
        let folder = match &self.config.electron_local_storage {
            Some(folder)
                if self.lock().electron_local_storage
                    && settings::holds_writes_for_electron_migration(
                        snapshot.local_storage_migrated,
                        true,
                    ) =>
            {
                folder.clone()
            }
            _ => return Ok(snapshot),
        };
        if let Err(reason) = self.import_local_storage(folder, &snapshot).await {
            self.config.logger.warn(format!(
                "Studio: Electron's settings were not carried over ({reason}); settings stay held this run"
            ));
        }
        // The store as the migration left it: marked migrated (the hold
        // lifts before the scenes are read), or still unmarked with the keys
        // that did copy.
        match self.settings_snapshot_once().await {
            Ok(after) => Ok(after),
            Err(error) => {
                self.config.logger.warn(format!(
                    "Studio: the settings store could not be read again after the migration ({}); settings stay held this run",
                    error.message
                ));
                Ok(snapshot)
            }
        }
    }

    /// The one-time `localStorage` migration Electron's renderer would run
    /// (`local_storage_import`): Electron's folder read without changing it,
    /// the keys the store lacks sent in its batches, the last marking the
    /// migration done. `Err` names why the store was not marked.
    async fn import_local_storage(
        &self,
        folder: PathBuf,
        snapshot: &UiSettingsSnapshot,
    ) -> Result<(), String> {
        let shown = folder.display().to_string();
        let storage =
            tokio::task::spawn_blocking(move || local_storage_import::read_local_storage(&folder))
                .await
                .map_err(|error| format!("the read of {shown} stopped: {error}"))?
                .map_err(|error| format!("{shown}: {error}"))?;
        let pending = self.lock().journal.keys();
        let plan = local_storage_import::plan_migration(&storage, |key| {
            snapshot.entries.contains_key(key) || pending.contains(key)
        });
        let mut copied = 0;
        for params in plan.sends(&self.config.writer_id) {
            let change = self.backend.settings_set(params).await.map_err(|error| {
                format!(
                    "the store refused a batch after {copied} keys: {}",
                    error.message
                )
            })?;
            copied += change.put.len();
        }
        let found = storage.entries.len() + storage.unreadable.len();
        if !plan.complete() {
            let left = plan
                .skipped
                .iter()
                .map(|(key, why)| format!("{key}: {why}"))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(format!(
                "{copied} of {found} keys copied; left in Electron's storage: {left}"
            ));
        }
        self.config.logger.info(format!(
            "Studio: carried over Electron's settings: {copied} of {found} keys copied, the rest already stored"
        ));
        Ok(())
    }

    /// One `ui.settings.get`, bounded by the hydrate deadline.
    async fn settings_snapshot_once(&self) -> Result<UiSettingsSnapshot, RpcError> {
        match tokio::time::timeout(
            settings::HYDRATE_TIMEOUT,
            self.backend.settings_get(UiSettingsGetParams::default()),
        )
        .await
        {
            Ok(answer) => answer,
            Err(_) => Err(RpcError::new(
                "ui.settings.get",
                "ui-settings-hydrate-timeout",
                format!(
                    "The engine did not answer within {} ms; still waiting.",
                    settings::HYDRATE_TIMEOUT.as_millis()
                ),
            )),
        }
    }

    /// After a lag: the state built from events, read again.
    pub async fn resync(&self) {
        let (status, devices, scene) = tokio::join!(
            self.backend.recording_status(),
            self.backend.devices(),
            self.backend.scene(),
        );
        let effects = {
            let mut inner = self.lock();
            let mut effects = Vec::new();
            match status {
                Ok(status) => {
                    effects.extend(inner.session.apply_reported_status(status, Instant::now()));
                }
                Err(error) => self.note_error(&mut inner, "recording.status", &error),
            }
            match devices {
                Ok(devices) => inner.sources.set_devices(devices),
                Err(error) => self.note_error(&mut inner, "devices.list", &error),
            }
            match scene {
                Ok(scene) => inner.land_scene(scene),
                Err(error) => self.note_error(&mut inner, "scene.get", &error),
            }
            effects
        };
        self.publish();
        self.emit_all(effects);
        self.flush_scene_writes().await;
        // S1.6b part 5a: the session's sources, and the working sources.
        self.kick_live_sources_read().await;
        self.reconcile_working_sources().await;
        // S1.6e: recover live chat after a lag (`recoverLiveChatSnapshot`).
        self.read_live_chat().await;
    }

    /// `refreshDevices` and the scene: the Sources page's Refresh. A Linux
    /// portal share whose dialog ended without a share (cancelled, closed
    /// unexpectedly, unanswered) is asked again once the devices are read
    /// (`screenShareNeedsAsking`, then `refreshPreview`'s screen start; P403):
    /// re-picking the same row changes nothing, so Refresh is the way back.
    pub async fn refresh_sources(&self) -> Result<(), RpcError> {
        // Judged before the read, as the renderer judges it at the click.
        let ask_again = self.screen_share_needs_asking();
        let (devices, scene) = tokio::join!(self.backend.devices(), self.backend.scene());
        let result = {
            let mut inner = self.lock();
            let devices = devices.map(|devices| inner.sources.set_devices(devices));
            let scene = scene.map(|scene| inner.land_scene(scene));
            if let Err(error) = &devices {
                self.note_error(&mut inner, "devices.list", error);
            }
            if let Err(error) = &scene {
                self.note_error(&mut inner, "scene.get", error);
            }
            devices.and(scene)
        };
        self.publish();
        self.flush_scene_writes().await;
        // S1.6b part 5a: the working sources against the list.
        self.reconcile_working_sources().await;
        if ask_again && result.is_ok() {
            self.ask_screen_share_again().await;
        }
        result
    }

    /// `screenShareNeedsAsking` for the selected screen or window (the
    /// window first, as `windowId ?? screenId`) and the screen's last status.
    fn screen_share_needs_asking(&self) -> bool {
        let selected = {
            let inner = self.lock();
            let sources = &inner.capture.config["sources"];
            sources["windowId"]
                .as_str()
                .or_else(|| sources["screenId"].as_str())
                .map(str::to_owned)
        };
        let state = self
            .telemetry_now()
            .preview_screen
            .as_ref()
            .and_then(|status| status.get("state"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        sources_page::screen_share_needs_asking(selected.as_deref(), state.as_deref())
    }

    /// Record: a local take, never a stream. While the talk-show room is
    /// open, the cloud recording instead (plan 224 D10): the backend refuses
    /// a local session then.
    pub async fn start_recording(&self) -> StartOutcome {
        self.start_recording_shown(false).await
    }

    /// [`Self::start_recording`] for a press of the Studio's Record button
    /// or Space at `pressed`: the latency clock and the request's
    /// `requestedAtMs` count from the press itself (W259).
    pub async fn record_pressed(&self, pressed: Instant) -> StartOutcome {
        if !self.talk_show_room_open() {
            let ago = u64::try_from(pressed.elapsed().as_millis()).unwrap_or(u64::MAX);
            self.lock().latency.mark(
                LatencyKind::Start,
                latency::LatencyOrigin::Click,
                pressed,
                epoch_ms().saturating_sub(ago),
            );
        }
        let outcome = self.start_recording().await;
        if matches!(
            outcome,
            StartOutcome::Refused { .. } | StartOutcome::Cancelled
        ) {
            self.lock().latency.forget_start_click();
        }
        outcome
    }

    /// [`Self::start_recording`] for a caller that shows a refusal in its
    /// own dialog (the menu bar item): the refusal reads once, there, never
    /// also as the Studio's "Couldn't start" card and toast. A start this
    /// one joins was asked for by another caller, which shows its own.
    pub async fn start_recording_for_dialog(&self) -> StartOutcome {
        self.start_recording_shown(true).await
    }

    async fn start_recording_shown(&self, caller_shows_refusal: bool) -> StartOutcome {
        if self.talk_show_room_open() {
            return self.start_cloud_recording(caller_shows_refusal).await;
        }
        self.start_via(
            SessionStartIntent::RECORD,
            None,
            StartVia {
                caller_shows_refusal,
                ..StartVia::default()
            },
        )
        .await
    }

    /// Go Live to `streaming`'s enabled destinations (or the saved ones),
    /// recording too when the Output page says so (D19).
    pub async fn start_livestream(&self, streaming: Option<StreamingSettings>) -> StartOutcome {
        let also_record = self.snapshot().settings.capture.record_enabled;
        self.start(SessionStartIntent::livestream(also_record), streaming)
            .await
    }

    /// `retrySessionStart`: the exact start that failed.
    pub async fn retry_start(&self) -> StartOutcome {
        let Some(failure) = self.snapshot().session.start_failure else {
            return StartOutcome::Busy;
        };
        // In an open talk-show room no local session starts: a refused Go
        // Live is asked again through its dialog (its prepared destinations
        // were settled when it failed), and a Record is the cloud's.
        if self.talk_show_room_open() && failure.kind != SessionStartFailureKind::Resume {
            if failure.intent.stream {
                self.open_go_live().await;
                return StartOutcome::Busy;
            }
            return self.start_cloud_recording(false).await;
        }
        // `runStartSession`'s retry re-runs the exact start: Go Live to the
        // destinations it went to, and the cloud's Resume as a resume again
        // (the same `rpc`). Go Live's preflight (which reopens the dialog)
        // arrives with S1.6c.
        // A Go Live's settled recording profile (P833) goes again with it.
        let (streaming, rpc, output_video) = {
            let inner = self.lock();
            match failure.kind {
                SessionStartFailureKind::Record => (None, StartRpc::SessionStart, None),
                SessionStartFailureKind::Live => (
                    inner.live_streaming.clone(),
                    StartRpc::SessionStart,
                    inner.live_output_video.clone(),
                ),
                SessionStartFailureKind::Resume => (
                    inner.live_streaming.clone(),
                    StartRpc::CloudShowResume,
                    inner.live_output_video.clone(),
                ),
            }
        };
        // Plan 255 D15: a Retry is the streamer's own start, never with "Go
        // live anyway"; refused, Go Live asks again without what it left out.
        let srt_refusal = Some(srt_input::copy::NO_SIGNAL);
        let sent = streaming
            .as_ref()
            .and_then(|streaming| serde_json::to_value(streaming).ok());
        let outcome = self
            .start_via(
                failure.intent,
                streaming,
                StartVia {
                    rpc,
                    output_video,
                    srt_refusal,
                    ..StartVia::default()
                },
            )
            .await;
        if srt_input::refused_by(&outcome, srt_refusal) {
            let saved = self.snapshot().settings.capture_doc;
            let left_out = sent
                .map(|sent| srt_input::targets_left_out(&saved["streaming"], &sent))
                .unwrap_or_default();
            self.ask_again_after_srt_refusal(left_out).await;
        }
        outcome
    }

    /// `runStartSession` (`use-studio.tsx`): the optimistic
    /// `starting`, the request, the reconciled answer; on a rejection the
    /// persistent failure and back to Idle. The Go Live preflight (the
    /// destination health checks, the topology probe, the platform
    /// broadcasts) is Phase 3.
    pub async fn start(
        &self,
        intent: SessionStartIntent,
        streaming: Option<StreamingSettings>,
    ) -> StartOutcome {
        self.start_via(intent, streaming, StartVia::default()).await
    }

    /// Why a Record can't start now (`startBlockedReasonFor(RECORD_INTENT)`
    /// over the gates the app holds), for [`Self::start_via`]. A start that
    /// streams has Go Live's preflight for this (`go_live_preflight`); a
    /// session that already holds the transport answers busy, as before; a
    /// talk show's room records in the cloud, which the scene's own sources
    /// never block.
    pub(super) fn record_start_blocked_reason(
        &self,
        intent: SessionStartIntent,
        rpc: StartRpc,
    ) -> Option<String> {
        if intent.stream || rpc != StartRpc::SessionStart || self.talk_show_room_open() {
            return None;
        }
        let snapshot = self.snapshot();
        let gates = inspector::StartGates::of_snapshot(&snapshot);
        inspector::start_blocked_reason_for(&snapshot, &gates, intent)
            .filter(|reason| reason != start_blocked_copy::SESSION_RUNNING)
    }

    /// "Go live without captions this time" (`setSuppressCaptionsForSession`):
    /// on for the next start and the session it begins; off clears it. The
    /// Go Live dialog's "Continue without captions" and an agent's
    /// `go_live` with `withoutCaptions` set it; a new Go Live check and a
    /// cancelled dialog clear it.
    pub fn set_captions_suppressed_for_session(&self, on: bool) {
        let changed = {
            let mut inner = self.lock();
            let next = on.then_some(CaptionsSkip::NextStart);
            let changed = inner.captions_skip != next;
            inner.captions_skip = next;
            changed
        };
        if changed {
            self.publish();
        }
    }

    /// A start that skipped captions hands the skip to the session it began,
    /// so it lasts that session and ends with it. A start that didn't begin
    /// one keeps it for the retry (`retrySessionStart` sends the same start).
    fn settle_captions_skip(&self, outcome: &StartOutcome) {
        let settled = {
            let mut inner = self.lock();
            let session_id = inner
                .session
                .status()
                .session_id
                .clone()
                .filter(|id| !id.is_empty());
            match (&inner.captions_skip, outcome, session_id) {
                (Some(CaptionsSkip::NextStart), StartOutcome::Started, Some(id)) => {
                    inner.captions_skip = Some(CaptionsSkip::Session(id));
                    true
                }
                _ => false,
            }
        };
        if settled {
            self.publish();
        }
    }

    /// [`Self::start`] as `via` sends it: `session.start`, with Go Live's
    /// prepared destinations for the session's platform owner, or the
    /// cloud's `cloud.show.resume` (`runStartSession`'s `rpc`).
    pub(crate) async fn start_via(
        &self,
        intent: SessionStartIntent,
        streaming: Option<StreamingSettings>,
        via: StartVia,
    ) -> StartOutcome {
        // S3.1a: a start already on its way answers a second caller asking
        // for the same start with its own answer (`sessionStartInFlightRef`);
        // any other start is busy at once (the renderer answers it false).
        // S1.6b part 3c (#1643): a scene change awaiting its proof has not
        // reached the capture config yet; started now, the session would
        // commit the scene it is leaving. The start waits for it, then holds
        // the scene it carries until its answer is applied, so a switch
        // asked for meanwhile waits and goes to the session it started.
        // B11: a recorder that read as missing is asked again first.
        self.recheck_ffmpeg_if_unavailable().await;
        let (answer, joined, scene_hold) = loop {
            self.wait_for_layout_proof().await;
            let blocked = self.record_start_blocked_reason(intent, via.rpc);
            let mut in_flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            match in_flight.as_ref() {
                Some(start)
                    if start.intent == intent
                        && start.streaming == streaming
                        && start.rpc == via.rpc =>
                {
                    break (None, Some(start.answer.clone()), None);
                }
                Some(_) => return StartOutcome::Busy,
                // `startWithIntent`'s `startBlockedReasonFor(intent)`: a
                // Record from any caller (the Studio, ⌘K, a hotkey, a phone
                // remote, an agent) is refused with its one fix before
                // anything starts, never sent to the backend with a scene
                // source off.
                None if blocked.is_some() => {
                    return StartOutcome::Refused {
                        message: blocked.expect("checked above"),
                    };
                }
                None => {
                    // A switch minted since the wait: wait for it too.
                    let Some(hold) = self.hold_start_scene() else {
                        continue;
                    };
                    let (answer, heard) = watch::channel(None);
                    *in_flight = Some(InFlightStart {
                        intent,
                        streaming: streaming.clone(),
                        rpc: via.rpc,
                        answer: heard,
                    });
                    break (Some(answer), None, Some(hold));
                }
            }
        };
        if let Some(mut heard) = joined {
            return match heard.wait_for(Option::is_some).await {
                Ok(outcome) => outcome.clone().unwrap_or(StartOutcome::Busy),
                Err(_) => StartOutcome::Busy,
            };
        }
        let answer = answer.expect("set above");
        // Cleared however this start ends, a dropped future included.
        let clear = ClearInFlight(&self.in_flight);
        let outcome = self.start_once(intent, streaming, via).await;
        self.settle_captions_skip(&outcome);
        // Every other way out (refused, failed, dropped) answers the hold.
        drop(scene_hold);
        drop(clear);
        answer.send_replace(Some(outcome.clone()));
        self.settle_screen_after_start(&outcome).await;
        outcome
    }

    /// Waits for the last session to end before a start is sent. The backend
    /// holds every command behind a running start, so waiting there would
    /// hold Hide screen, a takeover, a mute and this start's own Stop too;
    /// here nothing is sent yet, so they all go through, Stop ends the wait,
    /// and quitting leaves nothing behind.
    async fn wait_for_last_session(&self) -> LastSession {
        let asked_from = tokio::time::Instant::now();
        let ended = async {
            loop {
                // This start is somebody's press: a performance check that
                // runs makes way.
                let pressed = videorc_protocol::SessionStartReadyParams {
                    start_pressed: true,
                };
                let message = match self.backend.session_start_ready(pressed).await {
                    Ok(answer) if !answer.ready => answer.message,
                    // Ended, or a backend that can't say: the start's own
                    // answer tells the rest.
                    Ok(_) | Err(_) => return LastSession::Ended,
                };
                let waited = asked_from.elapsed();
                if waited >= LAST_SESSION_WAIT {
                    return message.map_or(LastSession::Ended, LastSession::StillFinishing);
                }
                let pause = (waited / 10).clamp(LAST_SESSION_FIRST_POLL, LAST_SESSION_POLL);
                tokio::time::sleep(pause).await;
            }
        };
        let stop_asked = async {
            while !self.lock().session.stop_pending() {
                tokio::time::sleep(LAST_SESSION_POLL).await;
            }
            LastSession::StopAsked
        };
        let waited = tokio::select! {
            ended = ended => ended,
            stopped = stop_asked => stopped,
        };
        let took = asked_from.elapsed();
        if took >= LAST_SESSION_FIRST_POLL {
            self.config.logger.info(format!(
                "Studio: the start waited {} ms for the last session.",
                took.as_millis()
            ));
        }
        waited
    }

    async fn start_once(
        &self,
        intent: SessionStartIntent,
        streaming: Option<StreamingSettings>,
        via: StartVia,
    ) -> StartOutcome {
        let _running = self.start_lock.lock().await;
        // `if (!isSessionActive && !(await settlePreviousPlatformLifecycle()))
        // return false`: before any start (Record too, #1888), the last
        // livestream's platform cleanup finishes, or the start is refused
        // (`LIVESTREAM_STILL_SETTLING`, said by the settle). Under the start
        // lock no stop runs, so no settlement of this Studio's stop is
        // waited for here.
        let session_active = {
            let inner = self.lock();
            (inner.session.is_active() && !session_is_replay_only(inner.session.status()))
                || inner.session.start_pending()
                || inner.session.stop_pending()
        };
        if !session_active && !self.settle_previous_platform_lifecycle().await {
            return StartOutcome::Refused {
                message: crate::livestream::lifecycle_copy::LIVESTREAM_STILL_SETTLING.to_string(),
            };
        }
        let resuming = via.rpc == StartRpc::CloudShowResume;
        let shown = via.caller_shows_refusal;
        let output_video = via.output_video.clone();
        let (attempted, requested_at_ms) = {
            let mut inner = self.lock();
            if !inner.session.begin_start(intent) {
                return StartOutcome::Busy;
            }
            if resuming {
                inner.session.mark_start_resumes();
            }
            // The session call arms the clock when no click did, and the
            // request carries the click's time (`requestedAtMs`).
            inner.latency.mark(
                LatencyKind::Start,
                latency::LatencyOrigin::SessionCall,
                Instant::now(),
                epoch_ms(),
            );
            // `noteSessionStartAttempt`: the last refusal's toast and the
            // runtime notices go.
            let attempted = inner.notices.start_attempted();
            inner.last_error = None;
            let requested_at_ms =
                inner
                    .latency
                    .take_click_epoch_ms(LatencyKind::Start, Instant::now(), epoch_ms());
            (attempted, requested_at_ms)
        };
        // From here every await may be the last one: a dropped start goes
        // back to Idle.
        let _abandon = AbandonStart(self);
        self.publish();
        self.post(attempted);
        // Before the request is built, so a mute or a source changed during
        // the wait is in it.
        let still_finishing = match self.wait_for_last_session().await {
            LastSession::Ended => None,
            LastSession::StillFinishing(message) => Some(message),
            LastSession::StopAsked => {
                self.lock().session.abandon_start();
                self.publish();
                return StartOutcome::Cancelled;
            }
        };
        // Issue #3322: a backend that just restarted.
        self.reload_stale_start_scene().await;
        // Issue #3418: a cold camera opens and sends its first frame before
        // the request is built, so a blur or a mute chosen during that wait
        // is in it.
        if still_finishing.is_none()
            && !self
                .start_session_camera(intent, streaming.as_ref(), output_video.as_ref())
                .await
        {
            self.lock().session.abandon_start();
            self.publish();
            return StartOutcome::Cancelled;
        }
        // W162: a Show or Hide on its way is in the request; a later one is
        // refused, so what the request says is what this start captures.
        drop(self.screen_show_lock.lock().await);
        let screen_settled = self.screen_visibility_lock.lock().await;
        let (params, start_sources) = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            // A Stop that came as the wait ended: the wait looks for one only
            // now and then, and nothing may be sent (or refused) after it.
            if inner.session.stop_pending() {
                inner.session.abandon_start();
                drop(guard);
                self.publish();
                return StartOutcome::Cancelled;
            }
            inner.session.mark_start_built();
            let view = inner.settings_view();
            let streaming = if intent.stream {
                streaming.or_else(|| view.capture.streaming.clone())
            } else {
                None
            };
            inner.live_streaming = streaming.clone();
            inner.live_output_video = output_video.clone();
            // #1643: read while this start holds its scene, so it is the
            // scene the last switch left, with that switch's background.
            let scene = inner.start_scene().unwrap_or_else(|error| {
                // The start goes on without the scene rather than with a
                // background the backend can't read.
                self.config.logger.warn(format!(
                    "[session-start] the working background isn't sendable: {error}"
                ));
                None
            });
            // Plan 231 D4 (S1.6b part 4c-2): the vertical stream starts on
            // the 9:16 layout of the scene on stream.
            inner.vertical_leg.cameras = None;
            inner.note_second_camera(intent.stream);
            let simulcast = inner
                .start_simulcast(
                    &view,
                    intent,
                    streaming
                        .as_ref()
                        .and_then(|streaming| serde_json::to_value(streaming).ok()),
                )
                .and_then(
                    |leg| match serde_json::from_value::<videorc_protocol::SimulcastParams>(leg) {
                        Ok(leg) => Some(leg),
                        Err(error) => {
                            // The start goes on without the leg; the backend
                            // names the refusal of a vertical destination.
                            self.config.logger.warn(format!(
                                "[session-start] the vertical stream's layout isn't sendable: {error}"
                            ));
                            None
                        }
                    },
                );
            (
                build_start_params(
                    &view.capture,
                    &view.studio,
                    &inner.sources.devices.devices,
                    intent,
                    streaming,
                )
                .map(|mut params| {
                    crate::cameras::ids::say_off_at_start(
                        &mut params.layout,
                        &view.capture.sources,
                        &inner.sources.devices.devices,
                        &view.studio,
                    );
                    // Go Live's settled output: the recording rides the
                    // stream's one encode, or the stepped-down profile.
                    if let Some(video) = output_video {
                        params.output.video = video;
                    }
                    params.requested_at_ms = Some(requested_at_ms);
                    params.scene = scene;
                    // Issue #3626: never the empty scene of a backend that
                    // just started. The backend builds it from these sources.
                    if clips::drop_scene_without_sources(&mut params) {
                        self.config.logger.warn(
                            "[session-start] the committed scene still has no source; starting with the selected ones, without the background",
                        );
                    }
                    // The session's sources serve both streams.
                    if let Some(leg) = &simulcast {
                        inner.add_vertical_cameras(&mut params.sources, &params.layout, leg);
                    }
                    params.simulcast = simulcast;
                    // Electron's replayArmed: the replacement session
                    // carries the ring when Record or Go Live takes over
                    // from buffer-only capture. The saved switch alone
                    // must not rearm a ring that failed or was disarmed.
                    params.replay = inner
                        .clips
                        .session_replay_params(view.capture.replay_buffer.explicit);
                    params
                }),
                // `sessionCaptureConfig.sources`: what the window rebind reads.
                view.capture_doc["sources"].clone(),
            )
        };
        drop(screen_settled);
        if let Some(message) = still_finishing {
            return self.refuse_start(message, shown);
        }
        let mut params = match params {
            Ok(params) => params,
            Err(message) => return self.refuse_start(message, shown),
        };
        // S1.6a part 6b: the chosen folder's capability
        // (`authorizeOutputDirectory`), or the start is refused by name.
        let folder = match self.recordings_folder_capability().await {
            Ok(folder) => folder,
            Err(message) => return self.refuse_start(message, shown),
        };
        // S1.6b part 5e (plan 219 S3): a picked window that is not already
        // live may have been closed and reopened under a new id. One
        // window-list read, only then; no match leaves the pick alone (never
        // a display or another window), and the backend names the refusal.
        if let Some(window_id) = self.rebind_window_before_start(&start_sources).await {
            params.sources.window_id = Some(window_id);
        }
        self.prepare_session_capture(&params).await;
        if self.lock().session.stop_pending() {
            self.lock().session.abandon_start();
            self.publish();
            return StartOutcome::Cancelled;
        }
        // Plan 255 D15: no await between this check and the request, so
        // what it reads is what goes live. A cloud resume picks up a show
        // already live: no Go Live to ask in. Refused quietly: the caller
        // answers with the refusal (`GoLiveStartRefused`).
        if !resuming
            && let Some(message) = via.srt_refusal
            && self.srt_camera_has_no_signal(&params)
        {
            self.lock().session.abandon_start();
            self.publish();
            return StartOutcome::Refused {
                message: message.to_string(),
            };
        }
        // S1.6b part 5d (plan 069): the audio this start sends seeds the
        // live sync of the session it starts (`startAudioSnapshot`); while
        // it is on its way the sync waits for it.
        let start_mic = live_audio::MicValues::of(&params.audio);
        let start_system = live_audio::SystemValues::of(&params.audio);
        {
            let mut inner = self.lock();
            inner.live_audio_start = None;
            inner.live_audio_start_in_flight = true;
            inner.session.mark_start_sent();
        }
        let start_in_flight = LiveAudioStartInFlight(&self.inner);
        let answer = match via.rpc {
            StartRpc::SessionStart => self.backend.session_start_into(params, folder).await,
            // Plan 184 C5b: the same start, bound to the live show.
            StartRpc::CloudShowResume => self.backend.cloud_show_resume_into(params, folder).await,
        };
        // The guard only covers a dropped future; an answered start clears
        // the flag under the lock that seeds the snapshot, so no status in
        // between makes a sync without it.
        std::mem::forget(start_in_flight);
        match answer {
            Ok(status) => {
                let (resolution, effects) = {
                    let mut inner = self.lock();
                    inner.live_audio_start_in_flight = false;
                    let (resolution, effects) = inner.session.finish_start(status, Instant::now());
                    inner.live_audio_start = match &resolution.status.session_id {
                        Some(session_id) if resolution.session_active => {
                            Some(live_audio::StartSnapshot {
                                session_id: session_id.clone(),
                                mic: start_mic,
                                system: Some(start_system),
                            })
                        }
                        _ => None,
                    };
                    (resolution, effects)
                };
                // The session's platform owner, from the answer and before
                // this start lets go of its lock: a stop that waited for the
                // start (`sessionStartInFlightRef`) then finds the owner to
                // claim. A resume never owns its destinations (R2 B-H1).
                if resolution.session_active
                    && !resuming
                    && let Some(streaming) = via.owner
                    && let Some(session_id) = resolution
                        .status
                        .session_id
                        .clone()
                        .filter(|id| !id.is_empty())
                {
                    self.platform
                        .install(crate::livestream::platform_owner::Owner {
                            session_id,
                            streaming,
                        });
                }
                self.publish();
                // #1643: the start's scene is committed and the session's
                // state known: a scene change held for it now goes to the
                // session it started.
                self.release_start_scene();
                self.emit_all(effects);
                // S1.6b part 5d: the live sync seeds the session it started.
                self.follow_live_audio().await;
                if resolution.session_active {
                    StartOutcome::Started
                } else {
                    StartOutcome::Refused {
                        message: resolution
                            .status
                            .message
                            .unwrap_or_else(|| "The session couldn't start.".to_string()),
                    }
                }
            }
            Err(error) => {
                {
                    let mut inner = self.lock();
                    inner.live_audio_start_in_flight = false;
                    if error.is_outcome_unknown() || resuming {
                        // A Stop that waited for this start still finds the
                        // session it became.
                        inner.session.adopt_started_session();
                    }
                }
                self.refuse_start(start_failure_message(&error), shown)
            }
        }
    }

    /// Tells the backend which windows its screen capture must leave out,
    /// before such a window is shown and whether or not a capture runs. From
    /// the answer on, no capture publishes a frame that could show one, even
    /// while its filter is still changing
    /// ([`Self::set_protected_overlay_window_ids`]). Answers whether a window
    /// may be shown now: `false` until a backend took the list. That includes
    /// a launch with no connection yet: the backend about to be adopted may
    /// still be recording from before a crash. Every new backend is told the
    /// list too.
    pub async fn declare_protected_windows(&self, ids: Vec<u32>) -> bool {
        let connected = {
            let mut inner = self.lock();
            inner.exclusion.declared = normalized_window_ids(ids);
            matches!(inner.connection, Connection::Connected { .. })
        };
        connected && self.send_protected_windows().await
    }

    /// A backend that was adopted holds the last app's list, and may be
    /// recording: it hears this one's, tried a few times, before the
    /// bootstrap goes on.
    async fn tell_new_backend_protected_windows(&self) {
        for attempt in 0..PROTECTED_WINDOWS_ATTEMPTS {
            if self.lock().exclusion.declared.is_empty() || self.send_protected_windows().await {
                return;
            }
            if attempt + 1 < PROTECTED_WINDOWS_ATTEMPTS {
                tokio::time::sleep(PROTECTED_WINDOWS_RETRY).await;
            }
        }
    }

    async fn send_protected_windows(&self) -> bool {
        let _one_at_a_time = self.protected_windows_lock.lock().await;
        // The newest list, whichever call waited longest.
        let ids = self.lock().exclusion.declared.clone();
        let answer = self
            .backend
            .scene_request(PROTECTED_WINDOWS_METHOD, json!({ "windowIds": ids }))
            .await;
        if let Err(error) = &answer {
            self.config.logger.warn(format!(
                "Studio: the windows to leave out of the capture weren't taken: {} ({})",
                error.message, error.code
            ));
        }
        answer.is_ok()
    }

    /// The window ids the backend's ScreenCaptureKit filter must leave out
    /// right now: the app's on-screen windows whose rule says so
    /// (`app_windows::protected_overlay_window_ids`). During a session that
    /// captures a screen or window, the running capture takes the new list
    /// in place (`preview.screen.start` with the session's own source, as
    /// the renderer re-sends it when the list changes); otherwise the list
    /// waits for the next start. Returns once the backend answered, or at
    /// once when nothing had to be sent.
    pub async fn set_protected_overlay_window_ids(&self, ids: Vec<u32>) {
        let ids = normalized_window_ids(ids);
        {
            let mut inner = self.lock();
            if inner.exclusion.wanted == ids {
                return;
            }
            inner.exclusion.wanted = ids;
        }
        self.publish();
        let _one_at_a_time = self.exclusion_lock.lock().await;
        drop(self.screen_stop_lock.lock().await);
        let session_holds_captures = self.session_holds_captures();
        // Plan 263 R3: whatever screen capture runs now (the Preview's,
        // which Clips records from, or a session's) takes a changed list in
        // place, on the source it runs: `preview.screen.status` names it,
        // never the source a session started on (a session may have started
        // on a camera, or switched screens since; Neon review 1). With no
        // capture running the list waits for the next start, which carries
        // it. Read before the Studio's lock.
        let running = self.telemetry.borrow().preview_screen.clone();
        let request = {
            let mut inner = self.lock();
            let Connection::Connected { pid } = inner.connection else {
                return;
            };
            let phase = inner.session.phase();
            if phase == SessionPhase::Stopping {
                return;
            }
            let in_session = matches!(
                phase,
                SessionPhase::Starting | SessionPhase::Recording | SessionPhase::Live
            );
            // The status that the capture ended comes a moment after Off (or
            // after the scene hid the screen): a "live" from before it must
            // not start the capture again.
            let off = !session_holds_captures && screen_is_put_away(&inner.capture.config);
            let running = running.filter(|_| !off);
            let Some(params) = running_screen_params(&inner, running.as_ref(), in_session && !off)
            else {
                // No capture runs: the next one starts from an explicit
                // list, never from what this cache last saw.
                inner.exclusion.forget_sent();
                return;
            };
            if inner.exclusion.held_by(pid) == Some(inner.exclusion.wanted.as_slice()) {
                return;
            }
            let reason = if in_session { "in-session" } else { "idle" };
            (pid, params, reason)
        };
        self.send_exclusion(request.0, request.1, request.2).await;
    }

    /// Before `session.start`: the renderer's screen preview start
    /// (`preview.screen.start` for the selected screen or window, with the
    /// list). The backend's session takes over the running capture and
    /// refuses to start on a screen that produced no frames, and the
    /// capture is built with the list, so a hidden window is out of the
    /// first frame. An already running capture of the same source is reused
    /// (and takes a changed list in place).
    ///
    /// W162: nothing opens for a screen the scene hides. A scene change in
    /// the session starts it when a scene shows it.
    async fn prepare_session_capture(&self, params: &StartSessionParams) {
        let (sources, video) = (&params.sources, &params.output.video);
        let _one_at_a_time = self.exclusion_lock.lock().await;
        drop(self.screen_stop_lock.lock().await);
        let request = {
            let mut inner = self.lock();
            inner.exclusion.session_video = Some(video.clone());
            inner.exclusion.session_screen_file = records_screen_file(params);
            inner.exclusion.session_vertical_leg = params.simulcast.is_some();
            if !captures_screen(sources) || session_hides_screen(params) {
                inner.exclusion.session_capture = None;
                return;
            }
            inner.exclusion.session_capture = Some((sources.clone(), video.clone()));
            let Connection::Connected { pid } = inner.connection else {
                return;
            };
            let params = PreviewScreenStartParams {
                sources: sources.clone(),
                video: video.clone(),
                protected_overlay_window_ids: inner.exclusion.wanted.clone(),
                ffmpeg_path: None,
            };
            (pid, params)
        };
        self.send_exclusion(request.0, request.1, "session-start")
            .await;
    }

    /// After an idle Screen pick: the renderer's `ensureNativePreviewScreen`
    /// (`preview.screen.start` for the picked screen or window, with the
    /// list). The idle scene reload (`scene.load_from_capture_config`) draws
    /// the new scene but starts no capture, so without this the preview kept
    /// showing the screen captured before the pick. Off ends the capture.
    /// So does a scene that hides its screen (W162), and showing it starts the
    /// same screen again.
    /// Nothing is sent for a layout that draws no screen: the running capture
    /// is left alone for the switch back (plan 231 D18). An already running
    /// capture of the same source is reused.
    pub(super) async fn start_picked_screen_capture(&self) {
        let _one_at_a_time = match self.exclusion_lock.try_lock() {
            Ok(guard) => guard,
            Err(_) => {
                // A start is on its way, and a share dialog can hold it for
                // as long as nobody answers: Off never waits for it. What
                // that start leaves behind is settled below.
                self.end_capture_when_off().await;
                self.exclusion_lock.lock().await
            }
        };
        if self.session_holds_captures() || self.end_capture_when_off().await {
            return;
        }
        self.start_selected_capture().await;
    }

    /// Refresh, for a Linux share that ended without a screen: asked again
    /// in a recording too, where no pick could (P403).
    async fn ask_screen_share_again(&self) {
        let _one_at_a_time = self.exclusion_lock.lock().await;
        drop(self.screen_stop_lock.lock().await);
        self.start_selected_capture().await;
    }

    /// The selected screen's or window's start, `exclusion_lock` in hand.
    async fn start_selected_capture(&self) {
        let request = {
            let inner = self.lock();
            let Connection::Connected { pid } = inner.connection else {
                return;
            };
            let Some(params) = idle_screen_params(&inner) else {
                return;
            };
            (pid, params)
        };
        self.send_exclusion(request.0, request.1, "screen-pick")
            .await;
    }

    /// A recording or stream runs or is on its way: its captures are its own,
    /// and no idle pick starts or ends one.
    fn session_holds_captures(&self) -> bool {
        self.session_owns_transport() || self.lock().session.start_pending()
    }

    /// Ends the screen or window capture when Screen is Off, or the scene
    /// hides it, and no recording or stream runs (a session ends its own once
    /// its switch is confirmed). Answers whether that was so.
    async fn end_capture_when_off(&self) -> bool {
        let _before_any_start = self.screen_stop_lock.lock().await;
        if self.session_holds_captures() {
            return false;
        }
        let off = {
            let inner = self.lock();
            matches!(inner.connection, Connection::Connected { .. })
                && screen_is_put_away(&inner.capture.config)
                && (inner.capture.config["sources"]["captureOff"] == Value::Bool(true)
                    || !inner.scenes.switch.opens_hidden_screen())
        };
        if off && let Err(error) = self.backend.preview_screen_stop().await {
            self.config.logger.warn(format!(
                "Studio: Screen is Off or hidden, but its capture did not end: {} ({})",
                error.message, error.code
            ));
        }
        off
    }

    async fn send_exclusion(
        &self,
        pid: u32,
        params: PreviewScreenStartParams,
        reason: &'static str,
    ) -> Option<PreviewScreenStatus> {
        let ids = params.protected_overlay_window_ids.clone();
        let answer = self.backend.preview_screen_start(params).await;
        let status = answer.as_ref().ok().cloned();
        {
            let mut inner = self.lock();
            let last = match answer {
                Ok(status) => {
                    self.config.logger.info(format!(
                        "Studio: capture exclusion {ids:?} ({reason}): {:?}, {}",
                        status.state,
                        status.message.as_deref().unwrap_or("no message")
                    ));
                    inner.exclusion.sent = Some((pid, ids.clone()));
                    CaptureExclusionAnswer {
                        ids,
                        reason,
                        screen_state: Some(status.state),
                        message: status.message,
                    }
                }
                Err(error) => {
                    // The backend keeps its previous list; the next change
                    // or start sends again.
                    self.config.logger.warn(format!(
                        "Studio: capture exclusion {ids:?} ({reason}) failed: {} ({})",
                        error.message, error.code
                    ));
                    CaptureExclusionAnswer {
                        ids,
                        reason,
                        screen_state: None,
                        message: Some(error.message),
                    }
                }
            };
            inner.exclusion.last = Some(last);
        }
        self.publish();
        status
    }

    /// A start refused once it ran: back to Idle, and the "Couldn't start"
    /// card and toast, unless `caller_shows_refusal` (its caller's dialog
    /// says it instead, [`Self::start_recording_for_dialog`]).
    fn refuse_start(&self, message: String, caller_shows_refusal: bool) -> StartOutcome {
        let effects = {
            let mut inner = self.lock();
            inner.last_error = Some(message.clone());
            let effects = inner.session.fail_start(message.clone(), Instant::now());
            if caller_shows_refusal {
                inner.session.dismiss_start_failure();
                Vec::new()
            } else {
                effects
            }
        };
        self.publish();
        self.emit_all(effects);
        StartOutcome::Refused { message }
    }

    /// `requestStopSession`: a recording stops now; a livestream asks (the
    /// confirmation lands in the snapshot) or arms the hotkey.
    pub async fn request_stop(&self, origin: StopOrigin) -> StopOutcome {
        self.request_stop_of(origin, None).await
    }

    /// [`Self::request_stop`] for `target`, when the caller saw one (the menu
    /// bar item's click): a stop that runs only after that one ended, and
    /// another began, never stops the new one ([`Self::stop_of`]). `None`
    /// stops whatever runs, as the Studio's button does.
    pub async fn request_stop_of(
        &self,
        origin: StopOrigin,
        target: Option<StopTarget>,
    ) -> StopOutcome {
        let talk_show_live = self.talk_show_stop_ends(target.as_ref());
        let request = {
            let mut inner = self.lock();
            // What it names is over: neither stopped nor asked about. Under
            // the lock the question is built under, so it never asks about
            // the next one.
            if talk_show_live.is_none()
                && target
                    .as_ref()
                    .is_some_and(|target| !inner.session.reaches(target))
            {
                return StopOutcome::Stale;
            }
            // `requestStopSession` names the saved destinations that are on
            // (`captureConfigRef.current.streaming`), as the question shows.
            let platforms: Vec<String> = inner
                .settings_view()
                .capture
                .streaming
                .map(|streaming| stop_destination_labels(&streaming))
                .unwrap_or_default();
            let request = inner.session.request_stop_with_talk_show(
                origin,
                platforms,
                talk_show_live,
                Instant::now(),
            );
            if matches!(request, StopRequest::Confirm(_)) {
                // Every question is asked here, so this is always its own.
                inner.stop_question_target = target.clone();
            }
            request
        };
        self.publish();
        self.post(SessionNotices::stop_requested(&request));
        match request {
            StopRequest::Stop => match self.stop_heard_of(target).await {
                StopHeard::Answered(ok) => StopOutcome::Stopped(ok),
                StopHeard::StoodDown => StopOutcome::Stale,
            },
            StopRequest::Armed => StopOutcome::Armed,
            StopRequest::Confirm(confirmation) => StopOutcome::Confirm(confirmation),
        }
    }

    /// `confirmStopSession`: "End livestream". Returns whether the stop
    /// answered and the exit the app continues with, if it was leaving. A
    /// question asked for a target ([`Self::request_stop_of`]) stops only
    /// that one.
    pub async fn confirm_stop(&self) -> (bool, Option<StopExit>) {
        let (exit, target) = {
            let mut inner = self.lock();
            let had_question = inner.session.stop_confirmation().is_some();
            let exit = inner.session.confirm_stop();
            if !had_question {
                return (false, None);
            }
            // The confirm is the person's stop: the clock arms here, not at
            // the click that only asked.
            inner.latency.mark(
                LatencyKind::Stop,
                latency::LatencyOrigin::Click,
                Instant::now(),
                epoch_ms(),
            );
            (exit, inner.stop_question_target.take())
        };
        self.publish();
        (self.stop_of(target).await, exit)
    }

    /// `cancelStopSession`: "Keep streaming".
    pub fn cancel_stop(&self) {
        self.lock().session.cancel_stop();
        self.publish();
    }

    /// Withdraws the question only while `origin` asked it
    /// (`Session::cancel_stop_from`); the dialog closes with it.
    pub fn cancel_stop_from(&self, origin: StopOrigin) -> bool {
        let withdrawn = self.lock().session.cancel_stop_from(origin);
        if withdrawn {
            self.publish();
        }
        withdrawn
    }

    /// `stopSession`: waits for a start in flight (which installs the
    /// session's platform owner from its answer, so the stop claims it),
    /// then `session.stop` unless the session already ended. True when the
    /// stop answered (or nothing was running), false when the request
    /// failed.
    pub async fn stop(&self) -> bool {
        self.stop_of(None).await
    }

    /// The live talk show a stop held to `target` ends: the live one for an
    /// unnamed stop, otherwise only the show `target` names.
    fn talk_show_stop_ends(&self, target: Option<&StopTarget>) -> Option<String> {
        cloud::talk_show_live_session_id(self.cloud_now().status.as_ref()).filter(|show| {
            match target {
                None => true,
                Some(StopTarget::Show(id)) => id == show,
                Some(StopTarget::Session(_) | StopTarget::Start(_)) => false,
            }
        })
    }

    /// What an unnamed stop would end now: the live talk show, then the
    /// local session.
    fn stop_target_now(&self) -> Option<StopTarget> {
        self.talk_show_stop_ends(None)
            .map(StopTarget::Show)
            .or_else(|| self.lock().session.stop_target())
    }

    /// [`Self::stop`], held to `target` when one is named: anything else is
    /// left alone, checked at the call, again once the stop has waited for
    /// any start in flight, and by the backend as it stops. A stop for one
    /// that ended answers true.
    pub async fn stop_of(&self, target: Option<StopTarget>) -> bool {
        self.stop_heard_of(target).await.ok()
    }

    /// [`Self::stop_of`], telling a stop that stood down (what it named had
    /// ended) from one that answered.
    async fn stop_heard_of(&self, target: Option<StopTarget>) -> StopHeard {
        let mut target = target;
        // What this stop is for, named or not: a stop on its way answers for
        // it only when it was sent for the same one.
        let meant = target.clone().or_else(|| self.stop_target_now());
        loop {
            // A Stop while one is on its way answers with that stop's answer,
            // never a fresh `session.stop` after it failed
            // (`stopSessionInFlightPromiseRef`).
            let joined = {
                let mut in_flight = self
                    .stop_in_flight
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                match in_flight.as_ref() {
                    Some(stop) => Ok(stop.answer.clone()),
                    None => {
                        let (answer, heard) = watch::channel(None);
                        *in_flight = Some(InFlightStop { answer: heard });
                        Err(answer)
                    }
                }
            };
            let mut heard = match joined {
                Ok(heard) => heard,
                Err(answer) => return self.run_stop(target.as_ref(), answer).await,
            };
            let heard = match heard.wait_for(Option::is_some).await {
                Ok(answer) => answer.clone(),
                Err(_) => None,
            };
            let Some(heard) = heard else {
                return StopHeard::Answered(false);
            };
            let Some(meant) = &meant else {
                // Nothing ran when this one was asked for.
                return StopHeard::of(&heard);
            };
            if let StopAnswer::Answered {
                ok,
                stopped: Some(stopped),
            } = &heard
            {
                let inner = self.lock();
                if inner.session.resolve_stop_target(meant)
                    == inner.session.resolve_stop_target(stopped)
                {
                    return StopHeard::Answered(*ok);
                }
            }
            // That stop was for another one, or stood down: this one runs
            // after it, for what it was asked for and nothing begun since.
            target = Some(meant.clone());
        }
    }

    /// The stop in flight: marks it, runs it, and answers the callers that
    /// joined it.
    async fn run_stop(
        &self,
        target: Option<&StopTarget>,
        answer: watch::Sender<Option<StopAnswer>>,
    ) -> StopHeard {
        // Cleared however this stop ends, a dropped future included.
        let clear = ClearInFlight(&self.stop_in_flight);
        let ends_show = self.talk_show_stop_ends(target).is_some();
        let marked = {
            let mut inner = self.lock();
            // Checked under the lock that marks the stop: one for a session
            // that ended never shows "Stopping…" on the next, nor takes its
            // Go Live's run.
            if !ends_show && target.is_some_and(|target| !inner.session.reaches(target)) {
                None
            } else {
                // Electron's `setStopRequestPending(true)` at the top of its
                // stop: the stop reads "Stopping…" from the click, also while
                // it waits below for a start in flight (a Record start's
                // "Stop recording", a Go Live's "Cancel livestream", B-16).
                // `stop_once` ends it on every answered way out,
                // `AbandonStop` on a dropped future.
                let marked = inner.session.begin_stop();
                if marked {
                    // Electron's `platformLifecycleRun.current += 1` at the
                    // top of its stop, before it joins a start in flight: a
                    // Go Live whose start this stop waits for installs its
                    // owner from the answer (the stop then claims it), but
                    // never activates a broadcast.
                    self.platform.next_run();
                }
                Some(marked)
            }
        };
        let outcome = match marked {
            None => StopAnswer::StoodDown,
            Some(false) => StopAnswer::NOTHING_RAN,
            Some(true) => {
                let _abandon = AbandonStop(self);
                self.publish();
                let answer = self.stop_once(target).await;
                // The show ended by itself while this stop ran, and the stop
                // did not complete it.
                self.settle_show_ended_meanwhile().await;
                answer
            }
        };
        drop(clear);
        let heard = StopHeard::of(&outcome);
        answer.send_replace(Some(outcome));
        heard
    }

    async fn stop_once(&self, target: Option<&StopTarget>) -> StopAnswer {
        let _after_start = self.start_lock.lock().await;
        let _one_at_a_time = self.stop_lock.lock().await;
        if let Some(show) = self.talk_show_stop_ends(target) {
            {
                let mut inner = self.lock();
                inner.end_live_audio();
                inner.last_error = None;
            }
            self.publish();
            // Held to its show to the end, the backend included.
            let end = self
                .end_talk_show_livestream(target.map(|_| show.as_str()))
                .await;
            self.lock().session.end_stop();
            self.publish();
            return match end {
                cloud::TalkShowEnd::Gone => StopAnswer::StoodDown,
                cloud::TalkShowEnd::Ended | cloud::TalkShowEnd::Failed => StopAnswer::Answered {
                    ok: end == cloud::TalkShowEnd::Ended,
                    stopped: Some(StopTarget::Show(show)),
                },
            };
        }
        let (requested_at_ms, session_id, named, stopped) = {
            let mut inner = self.lock();
            // Under the start lock every start has answered, so what runs
            // now is not `target` when it began after that one ended.
            let named = target.and_then(|target| match inner.session.resolve_stop_target(target) {
                StopTarget::Session(id) => Some(id),
                StopTarget::Start(_) | StopTarget::Show(_) => None,
            });
            // Nor does a named stop go out with no session to name: the
            // backend would end whatever runs by then.
            let unnamed = named.is_none() && inner.session.status().session_id.is_none();
            let stood_down = target.is_some_and(|target| unnamed || !inner.session.reaches(target));
            if stood_down || !inner.session.is_active() {
                // Nothing to stop (nothing runs, the start it waited for was
                // refused, or another one runs): the stop marked at the
                // click ends here.
                inner.session.end_stop();
                drop(inner);
                self.publish();
                return if stood_down {
                    StopAnswer::StoodDown
                } else {
                    StopAnswer::NOTHING_RAN
                };
            }
            // S1.6b part 5d: the stop drops the live audio queue (its reply
            // in flight is inert) and the mutes waiting on it.
            inner.end_live_audio();
            inner.last_error = None;
            inner.latency.mark(
                LatencyKind::Stop,
                latency::LatencyOrigin::SessionCall,
                Instant::now(),
                epoch_ms(),
            );
            let requested_at_ms =
                inner
                    .latency
                    .take_click_epoch_ms(LatencyKind::Stop, Instant::now(), epoch_ms());
            (
                requested_at_ms,
                inner.session.status().session_id.clone(),
                named,
                inner.session.stop_target(),
            )
        };
        self.publish();
        // A named stop is named to the backend too: another session may hold
        // its one slot by the time the request lands there.
        let expected = target.and(session_id.clone().or(named));
        let stops = expected.clone().or_else(|| session_id.clone());
        // X's broadcasts end before the stream does (S1.6c).
        let platforms = self.begin_platform_stop(session_id).await;
        let params = SessionStopParams {
            requested_at_ms: Some(requested_at_ms),
            expected_session_id: expected.clone(),
        };
        self.lock().session.mark_stop_sent(stops);
        let result = self.backend.session_stop(params).await;
        let (ok, stood_down, effects) = {
            let mut inner = self.lock();
            match result {
                Ok(status) => {
                    // The backend left another session running, and said
                    // which.
                    let stood_down = expected.is_some()
                        && status.session_id.is_some()
                        && status.session_id != expected
                        && session::is_active_state(&status.state);
                    let effects = inner.session.finish_stop(status, Instant::now());
                    (true, stood_down, effects)
                }
                Err(error) => {
                    inner.session.end_stop();
                    self.note_error(&mut inner, "session.stop", &error);
                    (false, false, Vec::new())
                }
            }
        };
        self.publish();
        self.emit_all(effects);
        // S1.6b part 5d: a stop that failed leaves the session running; its
        // live sync starts again.
        self.follow_live_audio().await;
        // YouTube's broadcasts complete once the stream stopped (S1.6c).
        self.finish_platform_stop(platforms, ok).await;
        if stood_down {
            return StopAnswer::StoodDown;
        }
        StopAnswer::Answered { ok, stopped }
    }

    pub fn dismiss_start_failure(&self) {
        self.lock().session.dismiss_start_failure();
        self.publish();
        self.post(SessionNotices::start_failure_dismissed());
    }

    /// `sessionOwnsTransport(recording)`: a session runs that is not the
    /// Clips ring alone. What a remote key's `sessionActive` reads.
    pub fn session_owns_transport(&self) -> bool {
        let inner = self.lock();
        inner.session.is_active() && !session_is_replay_only(inner.session.status())
    }

    pub fn dismiss_notice(&self) {
        let commands = {
            let mut inner = self.lock();
            #[cfg(debug_assertions)]
            {
                inner.smoke_runtime_notice_override = None;
                inner.smoke_microphone_notice_override = None;
            }
            inner.session.dismiss_runtime_notice();
            inner.notices.dismiss_runtime_notice()
        };
        self.publish();
        self.post(commands);
    }

    /// B8: Windows ended the backend because the person began to sign out
    /// (`BackendState::SessionEnding`). If they press Cancel, the session it
    /// ended is reported as Windows' doing once the backend is back, not as
    /// "stopped unexpectedly".
    pub fn note_backend_ended_by_windows(&self) {
        self.lock().session.note_ended_by_windows();
    }

    /// B8: follows the supervisor's state for as long as it runs: each
    /// `SessionEnding` marks the session Windows ended
    /// ([`Self::note_backend_ended_by_windows`]). Off Windows nothing ever
    /// publishes that state.
    pub async fn follow_session_end(
        self: Arc<Self>,
        mut state: watch::Receiver<crate::supervisor::BackendState>,
    ) {
        loop {
            let ending = matches!(
                &*state.borrow_and_update(),
                crate::supervisor::BackendState::SessionEnding { .. }
            );
            if ending {
                self.note_backend_ended_by_windows();
            }
            if state.changed().await.is_err() {
                return;
            }
        }
    }

    /// A read straight from the cache.
    pub fn setting(&self, key: &str) -> Option<Value> {
        self.lock().settings.get(key).cloned()
    }

    /// `setCaptureConfig(edit)`: `edit` changes the capture config as the
    /// Studio holds it (Electron's state: loaded, then edited, the test
    /// pattern in `sources`), and the store gets
    /// `persistableCaptureConfig` of the result. Ok once the store took it;
    /// an error with [`settings_write_kept`] means it waits in the journal
    /// (the config already holds it); otherwise nothing changed.
    pub async fn update_capture_config(
        &self,
        edit: impl FnOnce(&mut Value),
    ) -> Result<(), RpcError> {
        {
            let mut guard = self.lock();
            let inner = &mut *guard;
            self.stage_capture_config(inner, edit)?;
            // S1.6b part 5d (review of #1862): every writer reaches a running
            // session through the live sync, as Electron's sync effect hears
            // every `captureConfig.audio` change (a saved scene's System
            // audio among them). Its pin-back, if any, goes in this flush.
            self.stage_live_audio_and_kick(inner);
        }
        self.publish();
        self.flush_settings().await
    }

    /// `applyVideoPreset` / `patchVideo`: the streamer (or an agent acting
    /// for them) picked this output. It is marked chosen first
    /// (`markOutputChosenByUser`), so no later performance check moves it,
    /// then set in the layout's orientation.
    pub async fn choose_output_video(&self, video: Value) -> Result<(), RpcError> {
        // Storage refused: the check then only ever suggests (Electron's
        // `catch` in `markOutputChosenByUser`).
        let _ = self.stage_settings(&[families::mark_output_chosen_by_user()]);
        self.update_capture_config(move |config| set_output_video(config, &video))
            .await
    }

    /// [`Self::choose_output_video`]'s two writes under a lock the caller
    /// already holds (the bell's "Use …" judges and stages in one hold): the
    /// output is marked chosen, then set in the layout's orientation, and a
    /// running session hears it. Both writes wait in the journal.
    fn stage_output_choice(&self, inner: &mut Inner, video: &Value) -> Result<(), RpcError> {
        // Storage refused: the check then only ever suggests (as above).
        let _ = inner.stage_writes(
            &[families::mark_output_chosen_by_user()],
            &self.config.logger,
        );
        self.stage_capture_config(inner, |config| set_output_video(config, video))?;
        self.stage_live_audio_and_kick(inner);
        Ok(())
    }

    /// [`Self::update_capture_config`]'s half under the lock: the config as
    /// the Studio holds it changes and the store's write waits in the
    /// journal ([`Self::flush_settings`] sends it). S1.6b part 5d: the live
    /// audio sync's rollback checks what the controls show and writes in
    /// one step, as `setCaptureConfig(current => ...)` does.
    fn stage_capture_config(
        &self,
        inner: &mut Inner,
        edit: impl FnOnce(&mut Value),
    ) -> Result<(), RpcError> {
        inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
        let mut next = inner.capture.config.clone();
        edit(&mut next);
        let stored = capture_config::stored_capture_config(&next);
        inner.stage_writes(
            &[SettingWrite::Put {
                key: keys::CAPTURE_CONFIG.to_string(),
                value: stored.clone(),
            }],
            &self.config.logger,
        )?;
        inner.capture.set(next, Some(stored));
        Ok(())
    }

    /// The Sources page's development switch: the test pattern on (the
    /// screen and window picks cleared) or off. The flag is this run's; the
    /// cleared picks are stored.
    pub async fn set_test_pattern(&self, on: bool) -> Result<(), RpcError> {
        self.update_capture_config(|config| capture_config::set_test_pattern(config, on))
            .await
    }

    /// `setSettings(edit)`: the Studio's own settings as the renderer holds
    /// them, written back whole (`JSON.stringify(settings)`).
    pub async fn update_studio_settings(
        &self,
        edit: impl FnOnce(&mut StudioSettings),
    ) -> Result<(), RpcError> {
        self.keep_studio_settings(edit)?;
        self.flush_settings().await
    }

    /// [`Self::update_studio_settings`] without the save: kept and shown at
    /// once, so two quick changes stay in the order they were made. The
    /// caller saves ([`Self::flush_settings`]).
    fn keep_studio_settings(&self, edit: impl FnOnce(&mut StudioSettings)) -> Result<(), RpcError> {
        {
            let mut inner = self.lock();
            let mut settings = StudioSettings::load(inner.settings.get(keys::SETTINGS));
            edit(&mut settings);
            inner.stage_writes(
                &[SettingWrite::Put {
                    key: keys::SETTINGS.to_string(),
                    value: settings.stored(),
                }],
                &self.config.logger,
            )?;
        }
        self.publish();
        Ok(())
    }

    /// The Studio's own settings, written back whole.
    pub async fn set_studio_settings(&self, settings: &StudioSettings) -> Result<(), RpcError> {
        let next = settings.clone();
        self.update_studio_settings(|current| *current = next).await
    }

    /// Writes `value` under `key` as JSON text (the convention of the
    /// families that store JSON).
    pub async fn put_setting(&self, key: &str, value: &impl Serialize) -> Result<(), RpcError> {
        self.write_settings(vec![SettingWrite::Put {
            key: key.to_string(),
            value: settings::encode(value),
        }])
        .await
    }

    pub async fn delete_setting(&self, key: &str) -> Result<(), RpcError> {
        self.write_settings(vec![SettingWrite::delete(key)]).await
    }

    /// A family's writes ([`families`]), in order: in the cache at once,
    /// then in one `ui.settings.set` batch with whatever else is pending;
    /// the answer moves the revision and every other window hears it. While
    /// the engine is away the writes wait in the journal and land after the
    /// reconnect (retried with the renderer's backoff,
    /// [`settings::RETRY_BACKOFF_MS`]). Refused at once before the snapshot
    /// is in ([`SETTINGS_NOT_HYDRATED`]) or past the store's limits
    /// ([`SETTINGS_REFUSED`]).
    pub async fn write_settings(&self, writes: Vec<SettingWrite>) -> Result<(), RpcError> {
        self.stage_settings(&writes)?;
        self.flush_settings().await
    }

    /// [`Self::write_settings`]'s first half, at once: the writes are in the
    /// cache and the snapshot before this returns, so writes staged one
    /// after another land in that order whatever task sends them. Send them
    /// with [`Self::flush_settings`]. Refused as `write_settings` refuses.
    pub fn stage_settings(&self, writes: &[SettingWrite]) -> Result<(), RpcError> {
        self.lock().stage_writes(writes, &self.config.logger)?;
        self.publish();
        Ok(())
    }

    /// `flush()`: sends what is pending now and resolves when the store
    /// confirmed it. Ok at once when nothing is pending; an error (the write
    /// kept) when the engine is away or the send failed, and then a retry is
    /// scheduled.
    pub async fn flush_settings(&self) -> Result<(), RpcError> {
        let _one_batch = self.settings_flush.lock().await;
        loop {
            let params = {
                let inner = self.lock();
                if inner.journal.is_empty() {
                    return Ok(());
                }
                if !inner.settings.hydrated() {
                    return Err(RpcError::new(
                        "ui.settings.set",
                        SETTINGS_PENDING,
                        "The settings store has no snapshot yet; the change is saved once it answers.",
                    ));
                }
                if inner.settings_held() {
                    // Writes a previous run journaled wait too: sent now,
                    // they would beat Electron's migration to the store.
                    return Ok(());
                }
                if !matches!(inner.connection, Connection::Connected { .. }) {
                    return Err(RpcError::new(
                        "ui.settings.set",
                        SETTINGS_PENDING,
                        "Videorc is reconnecting; the change is saved once it answers.",
                    ));
                }
                inner.journal.batch(&self.config.writer_id)
            };
            // A flush dropped while the store answers leaves the batch
            // pending: the retry is scheduled, as after a failed send, so it
            // still lands (Electron's `flush()` always settles).
            let retry = FlushDropped(self);
            let answer = self.backend.settings_set(params.clone()).await;
            std::mem::forget(retry);
            match answer {
                Ok(change) => {
                    {
                        let mut inner = self.lock();
                        inner.journal.landed(&params);
                        inner.settings.note_revision(change.revision);
                        inner.settings_retry_step = 0;
                        inner.settings_retry_due = None;
                        if let Err(error) = inner.journal.save() {
                            self.config.logger.warn(format!(
                                "Studio: could not journal the pending settings writes: {error}"
                            ));
                        }
                    }
                    self.publish();
                }
                Err(error) => {
                    {
                        let mut inner = self.lock();
                        self.config.logger.warn(format!(
                            "Studio: {} setting write(s) did not land (kept pending and journaled): {}",
                            params.put.len() + params.delete.len(),
                            error.message
                        ));
                        inner.last_error = Some(error.message.clone());
                        self.schedule_settings_retry(&mut inner);
                    }
                    self.publish();
                    return Err(error);
                }
            }
        }
    }

    /// B11: the scheduled FFmpeg recheck came up. Asked off the event loop:
    /// a probe that times out again takes the backend's full 4 s.
    fn spawn_ffmpeg_recheck(self: &Arc<Self>) {
        self.lock().health.ffmpeg_recheck_due = None;
        let studio = self.clone();
        tokio::spawn(async move { studio.ask_ffmpeg(true).await });
    }

    /// B11: `health.ping` again for a Record or a Health visit, so Record
    /// unblocks as soon as FFmpeg answers. It never moves the scheduled
    /// rechecks' backoff on.
    pub async fn recheck_ffmpeg(&self) {
        self.ask_ffmpeg(false).await;
    }

    /// B11: one recheck `health.ping` at a time (each one is an `ffmpeg
    /// -version` on the backend). A caller that waited behind another
    /// shares its answer instead of asking again. Only a `scheduled` ask
    /// moves the backoff on, so Record and Health visits never use up the
    /// rechecks' window; FFmpeg answering ends the rechecks, whoever asked.
    async fn ask_ffmpeg(&self, scheduled: bool) {
        use std::sync::atomic::Ordering;
        let answers = self.ffmpeg_answers.load(Ordering::SeqCst);
        let _one_ping = self.ffmpeg_ping.lock().await;
        let generation = {
            let inner = self.lock();
            if !matches!(inner.connection, Connection::Connected { .. }) {
                return;
            }
            inner.bootstrap_generation
        };
        let shared = self.ffmpeg_answers.load(Ordering::SeqCst) != answers;
        let health = if shared {
            None
        } else {
            let health = self.backend.health().await;
            self.ffmpeg_answers.fetch_add(1, Ordering::SeqCst);
            Some(health)
        };
        {
            let mut inner = self.lock();
            // A newer connection's bootstrap read its own health.
            if inner.bootstrap_generation != generation {
                return;
            }
            let now = Instant::now();
            match health {
                Some(Ok(health)) => inner.health.set_ffmpeg_answer(health, now, scheduled),
                Some(Err(error)) => {
                    self.note_error(&mut inner, "health.ping", &error);
                    if scheduled {
                        inner.health.advance_ffmpeg_recheck(now);
                    }
                }
                // The answer that came while this one waited stands; a
                // scheduled ask still schedules the next one.
                None => {
                    if scheduled && !inner.health.ffmpeg_available() {
                        inner.health.advance_ffmpeg_recheck(now);
                    }
                }
            }
        }
        // The loop picks up the next recheck, if there is one.
        self.settings_retry.notify_one();
        self.publish();
    }

    /// B11: Record and the Health page ask again whenever FFmpeg isn't
    /// there (or the bootstrap's ping got no answer), so a probe that timed
    /// out never blocks for good. A binary that really is missing answers at
    /// once and stays missing.
    pub async fn recheck_ffmpeg_if_unavailable(&self) {
        let unavailable = {
            let inner = self.lock();
            match &inner.health.backend {
                Some(health) => !health.ffmpeg.available,
                None => inner.bootstrapped,
            }
        };
        if unavailable {
            self.recheck_ffmpeg().await;
        }
    }

    /// `scheduleRetry`: the next try after the backoff's next step.
    fn schedule_settings_retry(&self, inner: &mut Inner) {
        if inner.settings_retry_due.is_some() {
            return;
        }
        let wait = settings::retry_delay(inner.settings_retry_step);
        inner.settings_retry_step += 1;
        inner.settings_retry_due = Some(Instant::now() + wait);
        self.settings_retry.notify_one();
    }

    /// When the scheduled retry has come up: the snapshot again if it never
    /// arrived, else the pending writes.
    pub async fn retry_settings(&self) {
        let hydrate = {
            let mut inner = self.lock();
            inner.settings_retry_due = None;
            !inner.settings.hydrated() && matches!(inner.connection, Connection::Connected { .. })
        };
        if !hydrate {
            let _ = self.flush_settings().await;
            return;
        }
        let snapshot = self.settings_snapshot().await;
        let (notice, hydrated) = {
            let mut inner = self.lock();
            let hydrated = match snapshot {
                Ok(snapshot) => {
                    let pending = inner.journal.keys();
                    inner.settings.hydrate_keeping(snapshot, &pending);
                    inner.settings_retry_step = 0;
                    inner.name_scene_again();
                    true
                }
                Err(error) => {
                    self.note_error(&mut inner, "ui.settings.get", &error);
                    self.schedule_settings_retry(&mut inner);
                    false
                }
            };
            (inner.take_settings_hold_notice(), hydrated)
        };
        self.publish();
        self.post(notice.into_iter().collect());
        let _ = self.flush_settings().await;
        if hydrated {
            // #3115 review: a check verdict read while the settings were
            // still out was deferred (the output counted as chosen); now
            // that they are in, an untouched install follows it.
            self.follow_performance_check().await;
        }
    }

    /// When the next settings retry is due, if one is scheduled.
    pub fn settings_retry_due(&self) -> Option<Instant> {
        self.lock().settings_retry_due
    }

    /// S3.10a: a read of the stored UI settings a page keeps by key
    /// (the Buddy's worn pack per persona, `videorc.buddyWornPack:<id>`).
    pub fn read_ui_settings<R>(&self, read: impl FnOnce(&UiSettingsCache) -> R) -> R {
        read(&self.lock().settings)
    }

    fn remote_lock(&self) -> MutexGuard<'_, remote::RemotePublisher> {
        self.remote
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn agent_lock(&self) -> MutexGuard<'_, agent::AgentLinkState> {
        self.agent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn note_error(&self, inner: &mut Inner, method: &str, error: &RpcError) {
        self.config.logger.warn(format!(
            "Studio: {method} failed: {} ({})",
            error.message, error.code
        ));
        inner.last_error = Some(error.message.clone());
    }

    /// Smoke only (`roomFixtureDevices`): the room's fixture camera and
    /// microphones join the device list now and every later one, so Sources
    /// keeps them selected the way Electron's renderer seed does.
    pub fn seed_room_fixture_devices(&self, fixtures: Vec<videorc_protocol::Device>) {
        self.lock().sources.seed_fixture_devices(fixtures);
        self.publish();
    }

    /// Debug-only smoke/parity seam (`studio-notices-seed`): seeds or clears
    /// synthetic Session runtime notices, Cloud resume status, and empty
    /// Takeover state (`P171`, `P172`, `P174`, `P183`-`P187`, `P269`).
    #[cfg(debug_assertions)]
    pub fn seed_notices_for_smoke(&self, seed: SmokeNoticesSeed) {
        let mut cloud_update: Option<Option<crate::livestream::cloud_status::CloudStatus>> = None;
        {
            let mut inner = self.lock();
            if seed.clear {
                inner.smoke_runtime_notice_override = None;
                inner.smoke_microphone_notice_override = None;
                inner.smoke_empty_takeovers_override = false;
                cloud_update = Some(None);
            }
            if let Some(notice) = seed.runtime_notice {
                inner.smoke_runtime_notice_override = notice;
            }
            if let Some(notice) = seed.microphone_notice {
                inner.smoke_microphone_notice_override = notice;
            }
            if let Some(empty) = seed.empty_takeovers {
                inner.smoke_empty_takeovers_override = empty;
            }
            if let Some(status) = seed.cloud_status {
                cloud_update = Some(status);
            }
        }
        if let Some(status) = cloud_update {
            let changed = self.cloud_tx.send_if_modified(|state| {
                if state.status == status {
                    return false;
                }
                state.status = status;
                true
            });
            // Plan 267 P1: a seeded room reaches the remotes' room block too.
            if changed {
                self.note_remote_room();
            }
        }
        self.publish();
    }

    /// Debug-only smoke/parity seam (`studio-screen-privacy-seed`): seeds or
    /// clears synthetic Hide screen disabled-reason and Room screen-privacy
    /// chip/tooltip state (`P332`, `P333`).
    #[cfg(debug_assertions)]
    pub fn seed_screen_privacy_for_smoke(&self, seed: SmokeScreenPrivacySeed) {
        {
            let mut inner = self.lock();
            if seed.clear {
                inner.smoke_screen_privacy_override = None;
                inner.smoke_room_screen_privacy_override = None;
            }
            if let Some(privacy) = seed.privacy {
                inner.smoke_screen_privacy_override = privacy;
            }
            if let Some(room) = seed.room {
                inner.smoke_room_screen_privacy_override = room;
            }
        }
        self.publish();
    }

    /// Debug-only smoke/parity seam (`os-integration-parity-seed`): applies a
    /// synthetic live-session status into `inner.session` (without starting a
    /// real RTMP broadcast) so `StopOrigin::GlobalHotkey` double-press arming
    /// (`P1528`) can be verified end-to-end.
    #[cfg(debug_assertions)]
    pub fn smoke_set_live_session_for_stop_test(&self, live: bool) {
        {
            let mut inner = self.lock();
            if live {
                inner
                    .session
                    .apply_status(videorc_protocol::RecordingStatus {
                        state: videorc_protocol::RecordingState::Recording,
                        session_id: Some("smoke-live-session".to_string()),
                        output_path: None,
                        stream_url: Some("rtmp://smoke.invalid/live".to_string()),
                        started_at: Some("2026-11-30T00:00:00Z".to_string()),
                        audio_tracks: Vec::new(),
                        pipeline: None,
                        duration_ms: Some(5_000),
                        message: None,
                        replay_only: false,
                        accepts_live_scene_edits: Some(true),
                    });
            } else {
                inner
                    .session
                    .apply_status(videorc_protocol::RecordingStatus {
                        state: videorc_protocol::RecordingState::Idle,
                        session_id: None,
                        output_path: None,
                        stream_url: None,
                        started_at: None,
                        audio_tracks: Vec::new(),
                        pipeline: None,
                        duration_ms: None,
                        message: None,
                        replay_only: false,
                        accepts_live_scene_edits: None,
                    });
            }
        }
        self.publish();
    }

    /// Debug-only smoke/parity seam (`studio-room-picker-parity-seed`): seeds
    /// or clears synthetic `sources.devices` and `sources.devices_known` state
    /// for picker empty/loading/window/Screen Recording alert scenarios.
    #[cfg(debug_assertions)]
    pub fn seed_devices_for_smoke(
        &self,
        override_devices: Option<(bool, Vec<videorc_protocol::Device>)>,
    ) {
        {
            let mut inner = self.lock();
            inner.smoke_devices_override = override_devices;
        }
        self.publish();
    }

    fn publish(&self) {
        let taken = self.take_snapshot();
        self.send_snapshot(taken);
    }

    /// The state now, and what taking it woke.
    fn take_snapshot(&self) -> TakenSnapshot {
        // The lock order: `in_flight` and `stop_in_flight` before `Inner`.
        let start_in_flight = self.start_in_flight();
        let stop_in_flight = self.stop_in_flight_now();
        // S1.6a part 6c: the previews' status, read apart from the lock.
        let previews = self.clips_previews();
        // The standing-by microphone stands down while a talk-show room is
        // open (read apart from the lock: the cloud is its own watch).
        let room_open = self.talk_show_room_open();
        let (taken, clips_woke) = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            // S1.6b part 5a: `sourceSelectionController.setSession` on every
            // status applied; a new session's sources are read at once.
            let session_status = inner.session.status().clone();
            if inner.live_sources.set_session(
                session_status.session_id.as_deref(),
                &session_status.state,
                session_status.replay_only,
            ) && inner.live_sources.readable()
            {
                let epoch = inner.live_sources.epoch;
                inner.live_due = Some((Instant::now(), epoch, false));
                self.settings_retry.notify_one();
            }
            let reasons = {
                let state: &Inner = inner;
                [
                    source_selection::SourceKind::Capture,
                    source_selection::SourceKind::Camera,
                    source_selection::SourceKind::Microphone,
                ]
                .map(|kind| source_actions::source_switch_reason_of(state, kind, start_in_flight))
            };
            inner.source_reasons = reasons;
            // S1.6b part 5b: the low-light read follows the camera in use and
            // the connection (`useCameraLowLight`'s effect).
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            // S1.6b part 4c-2: the vertical stream follows the scene on
            // stream (`sendSimulcastLeg`'s effects).
            if inner.follow_vertical_leg() {
                self.vertical_leg_kick.notify_one();
            }
            let camera_id = inner.capture.view.config.sources.camera_id.clone();
            let connected = matches!(inner.connection, Connection::Connected { .. });
            if inner
                .low_light
                .follow(camera_id.as_deref(), connected, Instant::now())
            {
                self.settings_retry.notify_one();
            }
            // Every status the Studio applied, through the clock.
            let status = inner.session.status().clone();
            if let Some(sample) = inner.latency.observe(&status, Instant::now()) {
                self.config.logger.info(sample.log_line());
            }
            let mut snapshot = Self::snapshot_of(inner);
            // S1.6a part 6c: the Clips ring's effects on what changed (the
            // record block and the wait, the sources, the shape, the layout).
            let clips_woke =
                inner.clips_note(&mut snapshot, start_in_flight, stop_in_flight, &previews);
            // The standing-by microphone follows the pages, the grant, the
            // microphone, and whatever bus owns it (`StudioMicVisualProvider`).
            let session = &snapshot.session;
            let warm = warm_microphone::WarmInputs {
                connected,
                // The grant as the app last read it (launch, and each time
                // the main window comes to the front).
                access_open: warm_microphone::access_open_of(inner.clips.media()),
                room_open,
                microphone_id: inner.capture.view.config.sources.microphone_id.clone(),
                backend_metered: inner
                    .capture
                    .view
                    .config
                    .sources
                    .microphone_id
                    .as_deref()
                    .is_some_and(audio_actions::is_backend_metered_microphone_id),
                muted: snapshot.settings.capture.audio.microphone_muted,
                gain_db: f64::from(snapshot.settings.capture.audio.microphone_gain_db),
                keep_microphone_warm: snapshot.settings.studio.keep_microphone_warm(),
                bus_owns: warm_microphone::bus_owns_microphone(
                    session.is_session_active(),
                    snapshot.system_audio.audio_bus_active,
                    &inner.performance,
                ),
            };
            let warm_woke = inner.warm_mic.follow(&warm, Instant::now());
            snapshot.warm_microphone = inner.warm_mic.status.clone();
            let clips_woke = clips_woke || warm_woke;
            inner.snapshots += 1;
            let taken = TakenSnapshot {
                order: inner.snapshots,
                snapshot,
                scene_notices: std::mem::take(&mut inner.scenes.notices),
            };
            (taken, clips_woke)
        };
        if clips_woke {
            self.settings_retry.notify_one();
        }
        taken
    }

    /// Shows `taken` to everyone, unless a newer one is out already.
    fn send_snapshot(&self, taken: TakenSnapshot) {
        let TakenSnapshot {
            order,
            snapshot,
            scene_notices,
        } = taken;
        {
            // Taken under the lock, sent after it: another thread's newer one
            // may be out already, and an older one must not undo it (a switch
            // just turned off read on again until the next change).
            let mut published = self
                .published
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if order > *published {
                *published = order;
                // The remotes' keys follow every change (`remote`).
                self.note_remote_surface(&snapshot);
                // Plan 209 S6: the allowlisted agent projection follows
                // every change.
                self.note_agent_surface(&snapshot);
                self.snapshot.send_replace(snapshot);
            }
        }
        self.post(scene_notices);
    }

    fn emit_all(&self, effects: Vec<SessionEffect>) {
        if effects.is_empty() {
            return;
        }
        let (commands, notice_moved) = {
            let mut inner = self.lock();
            let before = inner.notices.microphone_notice().cloned();
            let commands: Vec<NoticeCommand> = effects
                .iter()
                .flat_map(|effect| inner.notices.on_effect(effect))
                .collect();
            let moved = inner.notices.microphone_notice() != before.as_ref();
            (commands, moved)
        };
        // Every caller publishes before it emits, so a microphone notice an
        // effect moved (past tense at the session's end, cleared by a new
        // session or a failure) would wait for the next publish. Publish it
        // now, before anyone hears the effect.
        if notice_moved {
            self.publish();
        }
        for effect in effects {
            // No subscriber is not an error.
            let _ = self.effects.send(effect);
        }
        self.post(commands);
    }

    /// S3.0j: toasts raised outside the session (the account's), through
    /// the same toaster.
    pub fn post_notices(&self, commands: Vec<NoticeCommand>) {
        self.post(commands);
    }

    /// W189: toasts that answer a press, posted by that press's own handler
    /// (a click, a key, a shortcut, a drop): each pops up as the press's
    /// toast ([`Notice::answering_press`](crate::notices::Notice::answering_press)).
    /// Never for what Videorc does on its own; that is [`Self::post_notices`]
    /// and waits behind the bell.
    pub fn post_press_answers(&self, commands: Vec<NoticeCommand>) {
        self.post(
            commands
                .into_iter()
                .map(NoticeCommand::answering_press)
                .collect(),
        );
    }

    /// S3.0f: the toasts, in order.
    fn post(&self, commands: Vec<NoticeCommand>) {
        for command in commands {
            // No subscriber is not an error.
            let _ = self.notices.send(command);
        }
    }

    fn snapshot_of(inner: &mut Inner) -> StudioSnapshot {
        let settings = inner.settings_view();
        // S1.6b part 5c: the System audio facts (the join latch moves on).
        let system_audio = inner.system_audio_facts();
        let takeover_mute_ownership = takeover_microphone::stored_mute_ownership(&inner.settings);
        let recordings_folder = recordings_folder::RecordingsFolderState::of(
            &inner.settings,
            inner.recordings_folder_facts.as_ref(),
        );
        // S1.6a part 6c: as of the last publish (the publish refreshes it).
        let clips = inner.clips_view();
        #[cfg(debug_assertions)]
        let live_sources = inner
            .smoke_live_sources_override
            .clone()
            .unwrap_or_else(|| inner.live_sources.view.clone());
        #[cfg(not(debug_assertions))]
        let live_sources = inner.live_sources.view.clone();
        #[cfg(debug_assertions)]
        let source_reasons = {
            let mut reasons = inner.source_reasons.clone();
            if let Some(reason) = inner.smoke_camera_reason_override.clone() {
                reasons[1] = Some(reason);
            }
            if let Some(reason) = inner.smoke_microphone_reason_override.clone() {
                reasons[2] = Some(reason);
            }
            reasons
        };
        #[cfg(not(debug_assertions))]
        let source_reasons = inner.source_reasons.clone();
        let session = &inner.session;
        #[cfg(debug_assertions)]
        let (phase, status, activity) = if inner.smoke_on_air_override {
            let mut status = session.status().clone();
            status.state = videorc_protocol::RecordingState::Streaming;
            (
                SessionPhase::Live,
                status,
                session::SessionActivity::LiveStream,
            )
        } else {
            (
                session.phase(),
                session.status().clone(),
                session.activity(),
            )
        };
        #[cfg(not(debug_assertions))]
        let (phase, status, activity) = (
            session.phase(),
            session.status().clone(),
            session.activity(),
        );
        #[cfg(debug_assertions)]
        let (notice, microphone_notice) = (
            inner
                .smoke_runtime_notice_override
                .clone()
                .or_else(|| session.runtime_notice().cloned()),
            inner
                .smoke_microphone_notice_override
                .clone()
                .or_else(|| inner.notices.microphone_notice().cloned()),
        );
        #[cfg(not(debug_assertions))]
        let (notice, microphone_notice) = (
            session.runtime_notice().cloned(),
            inner.notices.microphone_notice().cloned(),
        );
        #[cfg(debug_assertions)]
        let sources = if let Some((known, devices)) = &inner.smoke_devices_override {
            let mut overridden = inner.sources.clone();
            overridden.devices_known = *known;
            overridden.devices.devices = devices.clone();
            overridden
        } else {
            inner.sources.clone()
        };
        #[cfg(not(debug_assertions))]
        let sources = inner.sources.clone();
        StudioSnapshot {
            connection: inner.connection.clone(),
            connection_generation: inner.bootstrap_generation,
            bootstrapped: inner.bootstrapped,
            session: SessionView {
                phase,
                status,
                activity,
                intent: session.active_intent(),
                start_pending: session.start_pending(),
                pending_intent: session.pending_intent(),
                stop_pending: session.stop_pending(),
                stop_target: session.stop_target(),
                stop_overrun: session.stop_overrun(),
                stop_overrun_message: session.stop_overrun_message().map(str::to_string),
                stop_confirmation: session.stop_confirmation().cloned(),
                start_failure: session.start_failure().cloned(),
                notice,
                microphone_notice,
                finalization: inner.finalization.clone(),
                live_streaming: inner.live_streaming.clone(),
            },
            sources,
            health: inner.health.clone(),
            settings,
            last_error: inner.last_error.clone(),
            settings_retry_pending: inner.settings_retry_due.is_some(),
            capture_exclusion: CaptureExclusionView {
                wanted: inner.exclusion.wanted.clone(),
                last: inner.exclusion.last.clone(),
            },
            record_latency: inner.latency.last.clone(),
            scenes: inner.scenes_view(),
            live_sources,
            source_reasons,
            captions_status: inner.captions_status.clone(),
            captions_suppressed_for_session: match &inner.captions_skip {
                Some(CaptionsSkip::NextStart) => true,
                Some(CaptionsSkip::Session(id)) => {
                    session.is_active() && session.status().session_id.as_deref() == Some(id)
                }
                None => false,
            },
            entitlements: inner.entitlements.clone(),
            camera_low_light: inner.low_light.view.clone(),
            srt_input: inner.srt_input.view.clone(),
            models: inner.models.state.clone(),
            warm_microphone: inner.warm_mic.status.clone(),
            system_audio,
            takeover_mute_ownership,
            recordings_folder,
            clips,
            scene_edit_mode: inner.scene_edit_mode,
            banners_revision: inner.banners_revision,
            performance: inner.performance.clone(),
            background_registry: inner.background_registry(),
            #[cfg(debug_assertions)]
            smoke_empty_takeovers: inner.smoke_empty_takeovers_override,
            #[cfg(debug_assertions)]
            smoke_screen_privacy: inner.smoke_screen_privacy_override.clone(),
            #[cfg(debug_assertions)]
            smoke_room_screen_privacy: inner.smoke_room_screen_privacy_override.clone(),
        }
    }
}

/// Debug-only smoke seed payload for Studio runtime notices, Cloud resume
/// notice, and empty Takeover state (`studio-notices-seed`).
#[cfg(debug_assertions)]
#[derive(Debug, Clone, Default)]
pub struct SmokeNoticesSeed {
    pub clear: bool,
    pub runtime_notice: Option<Option<RecordingFailedNotice>>,
    pub microphone_notice: Option<Option<MicrophoneNotice>>,
    pub cloud_status: Option<Option<crate::livestream::cloud_status::CloudStatus>>,
    pub empty_takeovers: Option<bool>,
}

/// Debug-only smoke seed payload for Studio Hide screen disabled-reason and
/// Room screen-privacy chip/tooltip state (`studio-screen-privacy-seed`).
#[cfg(debug_assertions)]
#[derive(Debug, Clone, Default)]
pub struct SmokeScreenPrivacySeed {
    pub clear: bool,
    pub privacy: Option<Option<videorc_protocol::ScreenPrivacy>>,
    pub room: Option<Option<scene_on_stream::RoomScreenPrivacy>>,
}

/// What the toasts read about the session (S3.0f).
/// `applyVideoPreset`'s edit: `video` in the layout's orientation.
fn set_output_video(config: &mut Value, video: &Value) {
    let vertical = config
        .pointer("/layout/layoutPreset")
        .and_then(Value::as_str)
        .is_some_and(capture_config::layout_preset_is_vertical);
    capture_config::set_path(
        config,
        &["video"],
        Some(capture_config::coerce_video_to_orientation(video, vertical)),
    );
}

fn session_context(session: &SessionState) -> SessionContext<'_> {
    SessionContext {
        status: session.status(),
        last_session_id: session.last_session_id(),
        activity: session.activity(),
        failure_notice: session.runtime_notice().is_some(),
    }
}

/// The idle capture's `preview.screen.start` (the picked screen or window,
/// with the list), or `None` for Off, a source that is no screen and a
/// layout that draws none or hides it.
fn idle_screen_params(inner: &Inner) -> Option<PreviewScreenStartParams> {
    if screen_is_put_away(&inner.capture.config) {
        return None;
    }
    picked_screen_params(inner)
}

/// [`idle_screen_params`], also for a screen the scene hides: a Show opens its
/// capture first (W133).
fn picked_screen_params(inner: &Inner) -> Option<PreviewScreenStartParams> {
    let doc = &inner.capture.config;
    let config = &inner.capture.view.config;
    if doc["sources"]["captureOff"] == Value::Bool(true)
        || !captures_screen(&config.sources)
        || !crate::scenes::v2::layout_shows_screen(&doc["layout"])
    {
        return None;
    }
    Some(PreviewScreenStartParams {
        sources: config.sources.clone(),
        video: config.video.clone(),
        protected_overlay_window_ids: inner.exclusion.wanted.clone(),
        ffmpeg_path: None,
    })
}

/// The running screen capture's `preview.screen.start`, with the list: the
/// source `preview.screen.status` names (screen or window), at the
/// session's video in a session and the capture config's otherwise.
/// `None` while no screen or window capture runs.
fn running_screen_params(
    inner: &Inner,
    status: Option<&Value>,
    in_session: bool,
) -> Option<PreviewScreenStartParams> {
    let running = status.filter(|status| {
        matches!(
            status.get("state").and_then(Value::as_str),
            Some("live" | "starting")
        )
    });
    let Some(status) = running else {
        // No status says a capture runs: a session that started on a
        // screen still holds its capture, as before, unless its scene hides
        // the screen now: that ended it.
        let holds_it = in_session && !session_put_screen_away(inner);
        return match (&inner.exclusion.session_capture, holds_it) {
            (Some((sources, video)), true) => Some(PreviewScreenStartParams {
                sources: sources.clone(),
                video: video.clone(),
                protected_overlay_window_ids: inner.exclusion.wanted.clone(),
                ffmpeg_path: None,
            }),
            _ => None,
        };
    };
    let id = status.get("sourceId").and_then(Value::as_str)?.to_string();
    let config = &inner.capture.view.config;
    let (mut sources, video) = match (&inner.exclusion.session_capture, in_session) {
        (Some((sources, video)), true) => (sources.clone(), video.clone()),
        (None, true) => (
            config.sources.clone(),
            inner
                .exclusion
                .session_video
                .clone()
                .unwrap_or_else(|| config.video.clone()),
        ),
        (_, false) => (config.sources.clone(), config.video.clone()),
    };
    match status.get("sourceKind").and_then(Value::as_str)? {
        "screen" => {
            sources.screen_id = Some(id);
            sources.window_id = None;
        }
        "window" => {
            sources.window_id = Some(id);
            sources.screen_id = None;
        }
        _ => return None,
    }
    Some(PreviewScreenStartParams {
        sources,
        video,
        protected_overlay_window_ids: inner.exclusion.wanted.clone(),
        ffmpeg_path: None,
    })
}

/// The backend's normalisation (`normalized_protected_overlay_window_ids`):
/// no zero ids, sorted, no repeats, so equal sets compare equal.
fn normalized_window_ids(mut ids: Vec<u32>) -> Vec<u32> {
    ids.retain(|id| *id > 0);
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// `connectionBlockedReason(wsStatus)`: null while connected.
pub fn connection_blocked_reason(connection: &Connection) -> Option<&'static str> {
    match connection {
        Connection::Connected { .. } => None,
        Connection::Waiting => Some(start_blocked_copy::ENGINE_STARTING),
        Connection::Disconnected { .. } => Some(start_blocked_copy::RECONNECTING),
    }
}

/// `sessionStartFailureMessage`: a known refusal's copy (#1408: never the
/// backend's words, which may name a device), else the backend's reason,
/// never the transport's wrapper.
pub fn start_failure_message(error: &RpcError) -> String {
    if let Some(reason) = crate::user_error::known_error_reason(error) {
        return reason.to_string();
    }
    let message = error.message.trim();
    if message.is_empty() {
        "The session couldn't start.".to_string()
    } else {
        message.to_string()
    }
}

/// The End livestream question's destinations: each enabled target's
/// `label || platform` (the platform's wire id when the label is empty).
pub fn stop_destination_labels(streaming: &StreamingSettings) -> Vec<String> {
    streaming
        .targets
        .iter()
        .filter(|target| target.enabled)
        .map(|target| {
            if target.label.is_empty() {
                serde_json::to_value(target.platform)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_string))
                    .unwrap_or_default()
            } else {
                target.label.clone()
            }
        })
        .collect()
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// `buildStartSessionParams` (`lib/session-params.ts`), the Phase 2 part:
/// the saved capture config with the intent's flags in place of the saved
/// mode. The legacy `rtmp` block is the config's `rtmpPreset`,
/// `rtmpServerUrl` and `streamKey` ([`CaptureConfig::rtmp`]), as the renderer
/// sends it.
/// The scene with its background is the start's (`Inner::start_scene`,
/// set by `start_once`); this leaves it `None`. The vertical leg
/// (`buildSimulcastParams`) is the start's too: it needs the scene on
/// stream, so `start_once` sets it and the Clips ring's own session has none.
/// The replay ring is attached by `start_once` from its current arming. The
/// chosen recordings folder rides apart, as its capability
/// ([`StudioBackend::session_start_into`], S1.6a part 6b); without one the
/// backend records into its default directory (`VIDEORC_RECORDINGS_DIR`
/// under an isolated profile).
pub fn build_start_params(
    capture: &CaptureConfig,
    studio: &StudioSettings,
    devices: &[videorc_protocol::Device],
    intent: SessionStartIntent,
    streaming: Option<StreamingSettings>,
) -> Result<StartSessionParams, String> {
    // S3.1a: the start-blocking table's words (`START_BLOCKED_COPY`), as the
    // renderer refuses the same starts before it asks.
    if !intent.record && !intent.stream {
        return Err(start_blocked_copy::NO_OUTPUT.to_string());
    }
    let streaming = if intent.stream {
        let streaming = streaming
            .filter(|streaming| streaming.targets.iter().any(|target| target.enabled))
            .ok_or_else(|| start_blocked_copy::NO_DESTINATION.to_string())?;
        Some(streaming)
    } else {
        None
    };
    let separate_source_recordings = Some(capture.separate_source_recordings)
        .filter(|settings| intent.record && settings.enabled);
    let rtmp = capture.rtmp();
    // S3.1a: `cameraLookLayout`: the chosen camera's look from the settings
    // (`settings.cameraLooks`) replaces whatever look the layout held; no
    // look for that camera is the neutral one.
    // S1.6b part 4 (plan 258): the camera's background too, and its key once
    // the D4 migration settled (`cameraOutputLayout`).
    let layout = preview_scene::camera_output_layout(
        &capture.layout,
        &capture.sources,
        capture.camera_name.as_deref(),
        capture.camera_in_close_up,
        studio,
        devices,
    );
    // `buildSimulcastParams` (the vertical leg from the on-stream scene's
    // 9:16 layout, #1543) is `start_once`'s, with the scene on stream.
    let simulcast = None;
    Ok(StartSessionParams {
        sources: capture.sources.clone(),
        layout,
        scene: None,
        output: OutputSettings {
            record_enabled: intent.record,
            stream_enabled: intent.stream,
            output_directory: None,
            ffmpeg_path: None,
            keep_original_mkv: studio.keep_original_recording(),
            separate_source_recordings,
            video: capture.video.clone(),
            rtmp,
        },
        audio: capture.audio.clone(),
        streaming,
        captions: None,
        simulcast,
        requested_at_ms: Some(epoch_ms()),
        replay: None,
        purpose: SessionPurpose::Capture,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_protocol::streaming::{StreamMode, StreamTargetSettings};

    /// #2939: the Clips ring that runs at launch is not a session to the
    /// pages; a recording, a livestream or a pressed Record or Stop is.
    /// Two threads publish at once and the one with the older snapshot sends
    /// last: what was kept since stays.
    #[test]
    fn an_older_snapshot_never_undoes_a_newer_one() {
        let studio = Studio::new(Arc::new(test_support::Silent), StudioConfig::default());
        studio.lock().settings.hydrate(UiSettingsSnapshot {
            revision: 1,
            local_storage_migrated: true,
            entries: Default::default(),
        });
        let mut prefs = point::PointPrefs {
            enabled: true,
            ..point::PointPrefs::default()
        };
        let asked = tokio::sync::Notify::new();
        studio.keep_point_prefs(prefs, &asked).unwrap();
        let older = studio.take_snapshot();
        prefs.enabled = false;
        studio.keep_point_prefs(prefs, &asked).unwrap();
        studio.send_snapshot(older);
        assert!(!studio.point_prefs().enabled);
        // The next one goes out again.
        prefs.enabled = true;
        studio.keep_point_prefs(prefs, &asked).unwrap();
        assert!(studio.point_prefs().enabled);
    }

    #[test]
    fn the_clips_ring_alone_is_no_session_to_the_pages() {
        use super::test_support::{ready_snapshot, set_status};
        let mut snapshot = ready_snapshot();
        let running = |replay_only: bool, stream: bool| RecordingStatus {
            state: RecordingState::Recording,
            session_id: Some("s".to_string()),
            replay_only,
            stream_url: stream.then(|| "rtmp://127.0.0.1/live".to_string()),
            ..session::initial_status()
        };

        assert!(!snapshot.session.owns_transport());
        assert!(!snapshot.session.is_session_active());

        set_status(&mut snapshot, running(true, false));
        assert!(snapshot.session.phase.is_active(), "the ring captures");
        assert!(!snapshot.session.owns_transport());
        assert!(!snapshot.session.is_session_active());

        snapshot.session.start_pending = true;
        assert!(
            snapshot.session.is_session_active(),
            "Record pressed over the ring"
        );
        assert!(!snapshot.session.owns_transport());
        snapshot.session.start_pending = false;

        set_status(&mut snapshot, running(false, false));
        assert!(snapshot.session.owns_transport());
        assert!(snapshot.session.is_session_active());

        set_status(&mut snapshot, running(false, true));
        assert!(snapshot.session.owns_transport());

        set_status(&mut snapshot, running(true, false));
        snapshot.session.stop_pending = true;
        assert!(snapshot.session.is_session_active(), "Stop pressed");
    }

    /// The backend re-sends an unchanged `replay.state` every second: only a
    /// changed one re-publishes the snapshot, and the first one after a
    /// reconnect always does (the new backend's ring state must reach the
    /// Output page's Clips section even when it equals the old one).
    #[tokio::test]
    async fn an_unchanged_replay_state_publishes_only_after_a_reconnect() {
        let studio = Studio::new(
            Arc::new(super::test_support::Silent),
            StudioConfig::default(),
        );
        let mut snapshots = studio.watch();
        snapshots.borrow_and_update();
        let replay = || BackendEvent::Untyped {
            event: crate::client::names::REPLAY_STATE.to_string(),
            payload: serde_json::json!({ "state": "off" }),
        };

        studio.handle_event(replay()).await;
        assert!(snapshots.has_changed().unwrap(), "the first one publishes");
        snapshots.borrow_and_update();

        studio.handle_event(replay()).await;
        assert!(!snapshots.has_changed().unwrap(), "the same again does not");

        studio
            .handle_event(BackendEvent::Ready(crate::client::BackendConnection {
                host: "127.0.0.1".into(),
                port: 1,
                token: "t".into(),
                pid: 7,
                parent_pid: None,
            }))
            .await;
        snapshots.borrow_and_update();

        studio.handle_event(replay()).await;
        assert!(
            snapshots.has_changed().unwrap(),
            "after a reconnect the same one publishes again"
        );
    }
    use videorc_protocol::{SeparateSourceRecordingsSettings, VideoPreset};

    fn target(enabled: bool) -> StreamTargetSettings {
        serde_json::from_value(serde_json::json!({
            "id": "twitch", "platform": "twitch", "label": "Twitch", "enabled": enabled,
            "serverUrl": "rtmp://live.twitch.tv/app", "streamKey": "k",
            "streamKeyPresent": true, "authMode": "manual-rtmp",
                "createdAt": "2026-11-08T00:00:00Z", "updatedAt": "2026-11-08T00:00:00Z"
        }))
        .unwrap()
    }

    fn streaming(enabled: bool) -> StreamingSettings {
        StreamingSettings {
            enabled: true,
            mode: StreamMode::Single,
            targets: vec![target(enabled)],
            selected_target_id: None,
            default_output_preset: VideoPreset::Tutorial1080p30,
            default_bitrate_kbps: 6_000,
            enabled_target_ids: Vec::new(),
        }
    }

    #[test]
    fn record_params_follow_the_intent_not_the_saved_mode() {
        let mut capture = CaptureConfig {
            record_enabled: false,
            stream_enabled: true,
            separate_source_recordings: SeparateSourceRecordingsSettings {
                enabled: true,
                keep_combined: true,
            },
            rtmp_preset: Some("twitch".to_string()),
            rtmp_server_url: " rtmp://live.twitch.tv/app ".to_string(),
            ..CaptureConfig::default()
        };
        capture.sources.test_pattern = true;
        let mut studio = StudioSettings::default();
        studio.set("keepOriginalRecording", Value::Bool(true));
        let params =
            build_start_params(&capture, &studio, &[], SessionStartIntent::RECORD, None).unwrap();
        assert!(params.output.record_enabled);
        assert!(!params.output.stream_enabled);
        assert!(params.streaming.is_none());
        assert!(params.output.keep_original_mkv);
        assert!(params.output.separate_source_recordings.is_some());
        assert!(params.sources.test_pattern);
        assert!(params.layout.camera_look.is_neutral(), "no camera, no look");
        // S3.1a: the chosen camera's look rides the layout (`cameraLookLayout`).
        let mut with_camera = capture.clone();
        with_camera.sources.camera_id = Some("cam-1".to_string());
        studio.set(
            "cameraLooks",
            json!({"cam-1": {"brightness": 0.2, "contrast": 1.1, "saturation": 0.9}}),
        );
        let looked =
            build_start_params(&with_camera, &studio, &[], SessionStartIntent::RECORD, None)
                .unwrap();
        assert_eq!(looked.layout.camera_look.brightness, 0.2);
        assert_eq!(looked.layout.camera_look.contrast, 1.1);
        with_camera.sources.camera_id = Some("cam-2".to_string());
        let other =
            build_start_params(&with_camera, &studio, &[], SessionStartIntent::RECORD, None)
                .unwrap();
        assert!(
            other.layout.camera_look.is_neutral(),
            "another camera's look stays"
        );
        assert_eq!(params.output.rtmp.server_url, "rtmp://live.twitch.tv/app");
        assert!(matches!(
            params.output.rtmp.preset,
            videorc_protocol::RtmpPreset::Twitch
        ));
        assert!(params.requested_at_ms.is_some());
        let wire = serde_json::to_value(&params).unwrap();
        // Today's protocol writes `null` (no `skip_serializing_if` yet, L2);
        // the backend reads absent and `null` alike.
        assert!(
            wire["output"]
                .get("outputDirectory")
                .is_none_or(Value::is_null)
        );
        assert!(wire.get("captions").is_none_or(Value::is_null));
    }

    #[test]
    fn go_live_params_need_an_enabled_destination() {
        let capture = CaptureConfig::default();
        let studio = StudioSettings::default();
        let intent = SessionStartIntent::livestream(false);
        assert!(build_start_params(&capture, &studio, &[], intent, None).is_err());
        assert!(
            build_start_params(&capture, &studio, &[], intent, Some(streaming(false))).is_err()
        );
        let params =
            build_start_params(&capture, &studio, &[], intent, Some(streaming(true))).unwrap();
        assert!(params.output.stream_enabled);
        assert!(!params.output.record_enabled);
        assert!(params.streaming.is_some());
        assert!(
            params.output.separate_source_recordings.is_none(),
            "ISO files need a recording"
        );
        let both = build_start_params(
            &capture,
            &studio,
            &[],
            SessionStartIntent::livestream(true),
            Some(streaming(true)),
        )
        .unwrap();
        assert!(both.output.record_enabled && both.output.stream_enabled);
        assert!(
            build_start_params(
                &capture,
                &studio,
                &[],
                SessionStartIntent {
                    record: false,
                    stream: false
                },
                None
            )
            .is_err()
        );
    }

    #[test]
    fn the_failure_message_is_the_backend_reason() {
        assert_eq!(
            start_failure_message(&RpcError::new("session.start", "x", " No camera. ")),
            "No camera."
        );
        assert_eq!(
            start_failure_message(&RpcError::new("session.start", "x", "")),
            "The session couldn't start."
        );
        // #1408: a known refusal says its copy, never the backend's words.
        assert_eq!(
            start_failure_message(&RpcError::new(
                "session.start",
                "layout-camera-not-ready",
                "camera:FaceTime HD sent no frame"
            )),
            "Your camera isn't sending video. Check it in Sources, then try again."
        );
    }

    #[test]
    fn the_end_livestream_question_names_the_saved_destinations_that_are_on() {
        let mut youtube = target(true);
        youtube.label = String::new();
        let mut twitch = target(true);
        twitch.label = "My Twitch".to_string();
        let off = target(false);
        let streaming = StreamingSettings {
            targets: vec![youtube.clone(), twitch, off],
            ..streaming(true)
        };
        let platform = serde_json::to_value(youtube.platform).unwrap();
        assert_eq!(
            stop_destination_labels(&streaming),
            [
                platform.as_str().unwrap().to_string(),
                "My Twitch".to_string()
            ]
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn seed_notices_for_smoke_sets_dismisses_and_clears_overrides() {
        use std::sync::Arc;
        use std::time::Instant;

        use crate::livestream::cloud_status::{CloudShow, CloudStatus};
        use crate::notices::{AudioIssue, MicrophoneNotice, MicrophonePhase};
        use crate::studio::session::{RecordingFailedNotice, SessionActivity};
        use crate::studio::test_support::Silent;

        let studio = Studio::new(Arc::new(Silent), StudioConfig::default());
        studio.seed_notices_for_smoke(SmokeNoticesSeed {
            clear: false,
            runtime_notice: Some(Some(RecordingFailedNotice {
                activity: SessionActivity::Recording,
                message: "Disk full".to_string(),
                session_id: Some("rec-1".to_string()),
                output_path: Some("/tmp/rec.mp4".to_string()),
                at: Instant::now(),
                ended_by_windows: false,
            })),
            microphone_notice: Some(Some(MicrophoneNotice {
                audio_issues: vec![AudioIssue {
                    code: "microphone-disconnected".to_string(),
                    message: "Mic lost".to_string(),
                }],
                activity: crate::notices::RuntimeActivity::Recording,
                phase: MicrophonePhase::Active,
                message: "Mic lost".to_string(),
                session_id: Some("rec-1".to_string()),
            })),
            cloud_status: Some(Some(CloudStatus {
                phase: "live".to_string(),
                entitled: true,
                show: Some(CloudShow {
                    id: "show-1".to_string(),
                    resumable: true,
                    kind: Some("talk".to_string()),
                    ..CloudShow::default()
                }),
                ..CloudStatus::default()
            })),
            empty_takeovers: Some(true),
        });

        let snap = studio.snapshot();
        assert_eq!(
            snap.session.notice.as_ref().map(|n| n.message.as_str()),
            Some("Disk full")
        );
        assert_eq!(
            snap.session
                .microphone_notice
                .as_ref()
                .map(|n| n.message.as_str()),
            Some("Mic lost")
        );
        assert!(studio.cloud_now().status.is_some());
        assert!(snap.smoke_empty_takeovers);

        studio.dismiss_notice();
        let after_dismiss = studio.snapshot();
        assert!(after_dismiss.session.notice.is_none());
        assert!(after_dismiss.session.microphone_notice.is_none());
        assert!(studio.cloud_now().status.is_some());
        assert!(after_dismiss.smoke_empty_takeovers);

        studio.seed_notices_for_smoke(SmokeNoticesSeed {
            clear: true,
            ..SmokeNoticesSeed::default()
        });
        assert!(studio.cloud_now().status.is_none());
        assert!(!studio.snapshot().smoke_empty_takeovers);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn seed_screen_privacy_for_smoke_sets_and_clears_overrides() {
        use std::sync::Arc;

        use crate::studio::scene_on_stream::RoomScreenPrivacy;
        use crate::studio::test_support::Silent;

        let studio = Studio::new(Arc::new(Silent), StudioConfig::default());
        studio.seed_screen_privacy_for_smoke(SmokeScreenPrivacySeed {
            clear: false,
            privacy: Some(Some(videorc_protocol::ScreenPrivacy {
                hidden: false,
                unavailable: Some("Hide screen isn't available on this recording.".to_string()),
                ..videorc_protocol::ScreenPrivacy::default()
            })),
            room: Some(Some(RoomScreenPrivacy {
                hidden: true,
                status: Some("observed".to_string()),
                source_blocked_at: Some("2026-11-29T20:00:00Z".to_string()),
                observations: vec!["Guest Alex".to_string()],
            })),
        });

        let snap = studio.snapshot();
        assert_eq!(
            snap.smoke_screen_privacy
                .as_ref()
                .and_then(|p| p.unavailable.as_deref()),
            Some("Hide screen isn't available on this recording.")
        );
        assert_eq!(
            snap.smoke_room_screen_privacy
                .as_ref()
                .and_then(|r| r.status.as_deref()),
            Some("observed")
        );

        studio.seed_screen_privacy_for_smoke(SmokeScreenPrivacySeed {
            clear: true,
            ..SmokeScreenPrivacySeed::default()
        });
        let cleared = studio.snapshot();
        assert!(cleared.smoke_screen_privacy.is_none());
        assert!(cleared.smoke_room_screen_privacy.is_none());
    }
}

#[cfg(test)]
#[path = "stop_of_tests.rs"]
mod stop_of_tests;
