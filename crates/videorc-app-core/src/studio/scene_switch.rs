//! Plan 260 S1.6b part 3b: the Studio's scene switch on plan 231's library
//! (`use-studio.tsx`: `requestLayoutTransaction` ~11238,
//! `applyLayoutTransactionState` ~10963, `requestCameraPresetTransaction`
//! ~12110, `holdSceneGoingOn` / `sceneIsGoingOn` / `deleteSavedScene`
//! ~12341, `applySavedSceneResult` ~12418, `switchToSceneWithLayout` /
//! `applySavedScene` / `applyCameraPreset` ~12751, `persistWorkingVisual`
//! ~5440, `loadScene` ~10148), from `videorc-rust`'s plan 220 port, moved
//! onto plan 231.
//!
//! - **The transaction.** A switch mints a layout intent, checks a saved
//!   scene's sources and background first (plan 210 S3), and commits
//!   through `scene.layout.apply_preview` (idle) or `.apply_live` (a
//!   session). It carries D18/D4's screen flags: `verticalLegScreen` when
//!   the running vertical leg of the scene draws the selected screen, else
//!   `retainScreen` when a program with no screen keeps the capture of the
//!   same target running. The commit receipt answers on the backend's
//!   answer; the Studio takes the commit after its proof, and only while it
//!   is the latest switch ([`Studio::request_layout_transaction`]). A
//!   latest switch whose request failed reconciles to the backend's truth,
//!   or else to the last commit (`crate::scenes::transaction_policy`).
//! - **The start races (#1643).** A Record or Go Live start waits for a
//!   switch awaiting its proof, then starts with the scene it left; a switch
//!   asked for while a start is in flight waits for its answer, then runs as
//!   a change to the session it started.
//! - **The Clips ring's half (#1640, S1.6a part 6c).** A switch asked for
//!   while the ring's own start is in flight waits for its answer the same
//!   way; the ring never starts while a switch awaits its proof, and the
//!   proof's end passes it again. A switch that crosses the orientation
//!   while only the ring runs stops the ring first and runs idle.
//! - **The progress (#1275).** A switch names what was clicked and the phase
//!   it waits on (`crate::scenes::switch_progress`); the UI asks for the
//!   status line at the instant it draws ([`super::scenes::ScenesView`]).
//! - **The state.** A commit sets the scene, the working background, the
//!   scene on stream (a scene is always on stream, D2; one the library lost
//!   is replaced and put on again, D16), the capture config (canvas,
//!   sources, each orientation's last layout, the layout, and the framing
//!   an edit made) and the working setup, whose write runs D11's autosave:
//!   an edit made while a scene is on stream saves into it.
//! - **A saved scene.** [`Studio::apply_saved_scene`] puts a stored scene on
//!   stream in the studio's orientation with the shared camera (D9); a scene
//!   no leg draws a screen for keeps the running capture (D18) and needs no
//!   app window of its own.
//! - **A layout.** [`Studio::request_camera_preset_transaction`] changes the
//!   layout of the scene on stream; a screen layout on a scene that shows no
//!   screen is refused (D19); a scene whose capture is borrowed goes on
//!   again with its own screen (D18).
//! - **Delete** ([`Studio::delete_scene`]) and **the Screen pick**
//!   ([`Studio::set_scene_on_stream_shows`]).
//!
//! The vertical leg's own sends after a commit are `super::vertical_leg`'s
//! (part 4c-2). Not here yet: rooms, and the bell's routing of these toasts.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use tokio::sync::{broadcast, watch};

use super::cameras::name_other_cameras;
use super::capture_config::{self, CaptureConfigView, simulcast_armed};
use super::js_value::{get, string, truthy};
use super::preview_scene::{LayoutCommit, studio_scene_params};
use super::settings::{SettingWrite, StudioSettings, encode, keys};
use super::source_selection::{SourceKind, merge_source_kind, source_kind_fields};
use super::{Connection, Inner, Studio, StudioBackend};
use crate::cameras::options::{box_id, with_camera_looks};
use crate::client::RpcError;
use crate::log::Logger;
use crate::notices::{NoticeCommand, NotifyOnce, ToastRequest};
use crate::scenes::background::{resolve_saved_background, snapshot_background};
use crate::scenes::cameras::{SceneCamera, name_camera};
use crate::scenes::framing::{
    layout_preset_memory_patch, orientation_default_preset, recalled_layout_framing,
    remember_layout_framing, vertical_orientation_video_patch,
};
use crate::scenes::model::{
    Origin, WorkingScene, normalize_scene_visual, same_scene_visual, scene_microphone,
    scene_source_problems, using_visual_sources, visual_sources, with_scene_display,
    without_scene_app,
};
use crate::scenes::preflight::{
    Judgement, judge_scene_sources, preflight_visual, run_saved_scene_preflight,
};
use crate::scenes::store::{DeleteRule, EditAutosave, can_delete_scene, scene_edit_autosave};
use crate::scenes::switch_progress::{
    SceneSwitchPatch, SceneSwitchPhase, SceneSwitchProgress, advance_scene_switch_progress,
    start_scene_switch_progress,
};
use crate::scenes::transaction_policy::{
    FailureDisposition, ProofDisposition, ProofMiss, UnprovenSeverity, backend_transaction_scene,
    latest_layout_transaction_commit, layout_transaction_backend_snapshot_is_stable,
    layout_transaction_failure_disposition, layout_transaction_failure_reconciliation,
    layout_transaction_proof_disposition, layout_transaction_sources_from_scene,
    layout_transaction_unproven_severity, requested_transaction_scene,
};
use crate::scenes::v2::{
    GOING_ON_STREAM_REASON, Orientation, Scene, SceneShows, first_scene_with_layout,
    layout_draws_screen, layout_is_freeform, layout_preset, layout_preset_label,
    layout_shows_screen, shows_from_sources,
};
use crate::scenes::view::{
    apply_camera_sources, apply_capture_sources, no_screen_layout_reason, same_capture_target,
    saved_scene_view, scene_capture_is_borrowed, scene_display_refreshed, scene_draws_screen,
    scene_keeps_capture, scene_with_shows,
};
use crate::scenes::window::{
    AppWindowResolution, SceneAppState, SceneWindowResolution, held_app_window,
    remember_scene_window_app, resolve_scene_window, resolved_for_apply,
    saved_scene_apply_retry_allowed, scene_window_refusal,
};
use crate::user_error::{Failure, OFFLINE_TOAST_ID, backend_error_toast, toast_user_error};

/// `scene.layout.apply_preview` and `scene.layout.apply_live`.
pub const APPLY_PREVIEW_METHOD: &str = "scene.layout.apply_preview";
pub const APPLY_LIVE_METHOD: &str = "scene.layout.apply_live";
/// `sources.resolve_app_window`.
pub const RESOLVE_APP_WINDOW_METHOD: &str = "sources.resolve_app_window";
/// `compositor.status` and `diagnostics.stats`, for the live proof.
pub const COMPOSITOR_STATUS_METHOD: &str = "compositor.status";
/// `scene.get`, for the backend's truth after a failed switch.
pub const SCENE_GET_METHOD: &str = "scene.get";
pub const DIAGNOSTICS_STATS_METHOD: &str = "diagnostics.stats";

/// `SCENE_TRANSITION_MS`: the default Move speed (plan 269 S5 made it a
/// setting, `StudioSettings::scene_transition_ms`).
pub const SCENE_TRANSITION_MS: u64 = super::settings::SCENE_TRANSITION_SMOOTH_MS as u64;
/// `LIVE_LAYOUT_PROOF_WAIT_TIMEOUT_MS` and its interval.
pub const LIVE_PROOF_WAIT: Duration = Duration::from_millis(5000);
const LIVE_PROOF_EVERY: Duration = Duration::from_millis(100);
/// `NATIVE_PREVIEW_SCENE_PROOF_WAIT_TIMEOUT_MS` and its interval.
pub const PREVIEW_PROOF_WAIT: Duration = Duration::from_millis(3000);
const PREVIEW_PROOF_EVERY: Duration = Duration::from_millis(33);

/// `SCENE_RELOAD_SUPERSEDED_CODE` (#1639): the backend refused an idle
/// scene reload because a session took the slot first. Nothing failed.
pub const SCENE_RELOAD_SUPERSEDED_CODE: &str = "scene-reload-superseded";

/// The switch's words (`use-studio.tsx`), each where the renderer says it.
pub mod copy {
    use crate::user_error::UserErrorContext;

    /// `{action: 'switch', object: 'the scene'}`.
    pub const SWITCH_THE_SCENE: UserErrorContext = UserErrorContext {
        action: "switch",
        object: "the scene",
    };
    /// `{action: 'confirm', object: 'the scene change'}`.
    pub const CONFIRM_THE_SCENE_CHANGE: UserErrorContext = UserErrorContext {
        action: "confirm",
        object: "the scene change",
    };
    pub const ORIENTATION_LOCK: &str = "Stop the recording or stream before switching orientation";
    pub const ORIENTATION_LOCK_ID: &str = "scene-orientation-lock";
    pub const RECONNECTING: &str = "Videorc is reconnecting";
    pub const SCENE_DID_NOT_CHANGE: &str = "The scene didn't change. Try again in a moment.";
    pub const SOURCE_UNAVAILABLE_ID: &str = "layout-source-unavailable";
    pub const NO_SCREEN_ID: &str = "scene-layout-no-screen";
    pub const DELETE_REFUSED_ID: &str = "scene-delete-refused";
    pub const PROOF_LAG_KEY: &str = "layout-preview-proof-lag";
    pub const PROOF_LAG_TITLE: &str = "The preview may be behind";
    pub const PROOF_LAG_BODY: &str =
        "Your stream and recording have the new scene. Reopen the preview if it looks stale.";
    pub const CHECK_THE_PREVIEW: &str =
        "Check the preview, and choose the scene again if it's wrong.";
    pub const REMEMBER_FAILED: &str = "Couldn't remember this scene for next time";
    pub const REMEMBER_FAILED_BODY: &str = "Your stream and recording aren't affected.";
    pub const REMEMBER_FAILED_ID: &str = "working-scene-storage";
    pub const APP_UNAVAILABLE_ID: &str = "scene-app-unavailable";
    pub const MICROPHONE_MISSING_FALLBACK: &str = "The scene's microphone";
    pub const MICROPHONE_MISSING_BODY: &str =
        "The scene kept your current microphone. Connect it, then choose the scene again.";
    pub const MICROPHONE_MISSING_ID: &str = "saved-scene-microphone";
}

/// What the preview element can prove right now: whether it shows the
/// scene (the docked slot in view, or the Preview window shown) and the
/// scene revision of the last frame it presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Presentation {
    pub can_present: bool,
    pub presented_revision: Option<u64>,
}

/// The preview element's presentation, read when a switch is proved.
pub type PresentationProbe = Arc<dyn Fn() -> Presentation + Send + Sync>;

/// The layout a switch is applying (`LayoutSwitchTarget`): its preset, and
/// whether it lands in Freeform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutTarget {
    pub preset: String,
    pub freeform: bool,
}

impl LayoutTarget {
    /// `layoutSwitchTarget`.
    pub fn of(layout: &Value) -> Self {
        Self {
            preset: layout_preset(layout).to_string(),
            freeform: layout_is_freeform(layout),
        }
    }

    /// `pendingLayoutEvidence`: the preset, or `freeform`.
    pub fn evidence(&self) -> &str {
        if self.freeform {
            "freeform"
        } else {
            &self.preset
        }
    }
}

/// How a transaction is asked for (`requestLayoutTransaction`'s options).
/// An `Option<Option<_>>` is a key given (`Some`) or absent (`None`), as
/// the renderer's `'key' in options` reads it.
#[derive(Debug, Clone, Default)]
pub struct TransactionOptions {
    /// `pendingIndicator: false`: a background-only commit lights no
    /// "Switching…".
    pub quiet: bool,
    pub camera_look_only: bool,
    /// The canvas the commit carries (an orientation switch's).
    pub video_override: Option<Value>,
    /// `captureConfigPatch`: the video and `verticalRestoreVideo` it lands.
    pub capture_patch: Option<(Value, Value)>,
    /// `sceneApp` when given (`Some(None)` clears it).
    pub scene_app: Option<Option<Value>>,
    pub sources_override: Option<Value>,
    /// `backgroundOverride` when given (`Some(None)` takes it off).
    pub background_override: Option<Option<Value>>,
    pub strict_sources: bool,
    /// `savedSceneId` when given (`Some(None)`: the commit names none, and
    /// the scene on stream stays, D2).
    pub saved_scene_id: Option<Option<String>>,
    pub origin: Option<Origin>,
    pub scene_switch: bool,
    /// `targetName`: the name the streamer clicked (a saved scene's); the
    /// layout's label (or "Freeform") when absent (#1275).
    pub target_name: Option<String>,
}

/// `SavedSceneApplyOptions` (plan 210 S10, plan 231).
#[derive(Debug, Clone, Default)]
pub struct ApplyOptions {
    /// The scene goes on with this screen (a remote's `sceneId` and
    /// `screenId` together), which it keeps once the switch lands (D2).
    pub shows: Option<SceneShows>,
    /// The scene goes on with this layout (D11, D18), which it keeps once
    /// the switch lands. Its orientation is the layout's own.
    pub layout: Option<Value>,
    /// `origin: 'follow'`: the follower's own apply. Every other apply is
    /// heard by the manual-apply listeners ([`Studio::manual_scene_applies`]),
    /// so a scene the streamer picks holds until the next app change.
    pub origin_follow: bool,
    /// The window to prefer over the scene's own, as the follower's swap in
    /// place (`preferWindowId`).
    pub prefer_window: Option<String>,
}

/// `SavedSceneApplyResult`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApplyResult {
    pub ok: bool,
    /// The refusal in words ("Figma isn't open", "No scene uses …").
    pub message: Option<String>,
    /// A newer switch took this one over before it landed (#1275).
    pub superseded: bool,
}

impl ApplyResult {
    fn failed() -> Self {
        Self::default()
    }

    /// The recording keeps the picture it started with.
    fn fixed_picture() -> Self {
        Self {
            message: Some(super::fixed_picture::copy::SCENE.to_string()),
            ..Self::default()
        }
    }

    fn superseded() -> Self {
        Self {
            superseded: true,
            ..Self::default()
        }
    }

    fn landed(ok: bool) -> Self {
        Self {
            ok,
            ..Self::default()
        }
    }
}

/// `requestCameraPresetTransaction`'s options.
#[derive(Debug, Clone, Default)]
pub struct PresetOptions {
    /// `backgroundOverride` when given (`Some(None)` takes it off).
    pub background_override: Option<Option<Value>>,
    /// The orientation toggle: the scene on stream goes on in its own layout
    /// for the other orientation (the preset only names the orientation).
    pub to_orientation: bool,
}

/// What `loadScene` reads before its request: the scene on stream and the
/// latest intent, so a reload a switch overtook saves nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReloadMark {
    scene_id: Option<String>,
    intent: u64,
}

/// What the backend committed and the Studio reconciles to
/// (`LayoutTransactionSnapshot`).
#[derive(Clone)]
struct Committed {
    /// `sceneRevision`: a late older commit never replaces a newer one.
    revision: u64,
    scene: Value,
    layout: Value,
    capture_patch: Option<(Value, Value)>,
    sources: Value,
    /// The settings' sources when the switch was asked for: a source picked
    /// or switched off since then is newer than `sources` (W128).
    sources_before: Value,
    /// The scene the settings ask for once they have taken this commit
    /// (`None`: read back from the backend, not sent by the Studio).
    follow: Option<Arc<LayoutCommit>>,
    scene_app: Option<Value>,
    saved_id: Option<String>,
    origin: Origin,
    scene_switch: bool,
}

/// A camera cut the backend confirmed.
#[derive(Debug, Clone)]
pub(super) struct LastCut {
    pub(super) revision: u64,
    pub(super) camera: SceneCamera,
}

/// A cut its scene doesn't remember yet. The scene is the one the backend
/// showed at the cut: its commit is the newest one from before the cut, and
/// its receipt may still be on its way.
#[derive(Debug, Clone)]
struct CutToSave {
    revision: u64,
    camera: SceneCamera,
    /// The camera from before it, for the scenes without their own.
    previous: Option<SceneCamera>,
    /// The commit's revision (0: none this run) and its scene.
    scene: (u64, Option<String>),
}

/// A scene request is out until this drops: a cut answered meanwhile can't
/// know its scene before then.
struct CommitOnItsWay<B: StudioBackend>(Arc<Studio<B>>);

impl<B: StudioBackend> CommitOnItsWay<B> {
    fn new(studio: &Arc<Studio<B>>) -> Self {
        studio.lock().scenes.switch.commits_on_their_way += 1;
        Self(studio.clone())
    }
}

impl<B: StudioBackend> Drop for CommitOnItsWay<B> {
    fn drop(&mut self) {
        let saved = {
            let mut inner = self.0.lock();
            let switch = &mut inner.scenes.switch;
            switch.commits_on_their_way = switch.commits_on_their_way.saturating_sub(1);
            inner.save_cuts(&(self.0.config.clock)())
        };
        if saved && let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let studio = self.0.clone();
            runtime.spawn(async move {
                studio.publish();
                // A write that fails is kept and sent again.
                let _ = studio.flush_settings().await;
            });
        }
    }
}

/// `persistedWorkingRef`: the scene and look last persisted, so a commit
/// that only repeats them is not taken for an edit, and what the capture
/// showed then (D2's pick is a change of it).
#[derive(Debug, Clone, Default)]
struct Persisted {
    scene_id: Option<String>,
    visual: Option<Value>,
    shows: Option<SceneShows>,
}

/// The switch's signals: the manual-apply listeners, and a tick each time
/// a switch's proof or a start's scene hold settles (#1643's waiters).
pub(super) struct SwitchSignals {
    manual: broadcast::Sender<String>,
    tick: watch::Sender<u64>,
}

impl Default for SwitchSignals {
    fn default() -> Self {
        Self {
            manual: broadcast::channel(MANUAL_APPLY_CAPACITY).0,
            tick: watch::channel(0).0,
        }
    }
}

impl SwitchSignals {
    fn tick(&self) {
        self.tick.send_modify(|tick| *tick = tick.wrapping_add(1));
    }
}

/// The manual-apply broadcast's buffer.
const MANUAL_APPLY_CAPACITY: usize = 16;

/// The switch's memory between events (the renderer's refs).
#[derive(Default)]
pub(super) struct SwitchCore {
    /// `layoutIntentIdRef`.
    intent_id: u64,
    /// `layoutIntentAwaitingProofRef`.
    awaiting_proof: Option<u64>,
    /// `visualTransactionPending`.
    pub(super) transaction_pending: bool,
    /// `layoutSwitchPending`.
    pub(super) pending_layout: Option<LayoutTarget>,
    /// `savedScenePendingId`.
    pub(super) pending_id: Option<String>,
    /// `workingAppRef`.
    working_app: Option<Value>,
    /// `workingBackgroundRef`.
    pub(super) working_background: Option<Value>,
    /// `workingOriginRef`.
    origin: Origin,
    persisted: Persisted,
    /// `scenesGoingOnRef` (D16).
    going_on: HashMap<String, usize>,
    /// `latestLayoutTransactionCommitRef`: the newest commit by revision.
    last_commit: Option<Committed>,
    /// Plan 279: the last cut and its scene revision. A commit from before it
    /// that is applied after it keeps the cut's camera.
    pub(super) last_cut: Option<LastCut>,
    cuts_to_save: Vec<CutToSave>,
    commits_on_their_way: usize,
    /// The backend process `last_commit` and `last_cut` count the revisions
    /// of: the next one starts again.
    revisions_of: Option<u32>,
    /// A change of the cameras waits for the end of a recording that keeps
    /// its picture.
    pub(super) cameras_wait: bool,
    /// The layout each scene had before it showed two cameras, for the way
    /// back, 16:9 and vertical (true) apart; for the app's lifetime.
    pub(super) before_two_cameras: HashMap<(String, bool), Value>,
    /// `sceneSwitchProgress` (#1275).
    pub(super) progress: Option<SceneSwitchProgress>,
    /// `confirmedVisualRef`: the look last persisted (`None`: the launch's,
    /// read from the capture config).
    confirmed_visual: Option<Value>,
    /// `sessionStartScenePromiseRef` (#1643): the start in flight, by its
    /// generation, until its scene is committed.
    start_scene: Option<u64>,
    start_scene_generation: u64,
    signals: SwitchSignals,
    /// `savedSceneResolveGenerationRef`.
    resolve_generation: u64,
    /// `sceneWindowHintsRef` (plan 210 D5).
    pub(super) window_hints: HashMap<String, String>,
    presentation: Option<PresentationProbe>,
    proof_notices: NotifyOnce,
    /// S1.6b part 4b: the layout undo's one slot (plan 174 S3.9, D15).
    pub(super) undo: Option<super::scene_editor::LayoutUndoEntry>,
    /// S1.6b part 4b: the Freeform arrangements presets replaced, for the
    /// app's lifetime (`freeform-memory.ts`' window memory, plan 174 C-4).
    pub(super) freeform_memory: super::scene_editor::FreeformMemory,
    /// `sceneVisibilityRequestIdRef`: the latest Show or Hide, so an older
    /// answer never lands over a newer one.
    pub(super) visibility_request: u64,
    /// W133: the latest press of the screen's Show or Hide, counted before it
    /// waits for anything, so a Show still opening its capture gives way.
    pub(super) screen_press: u64,
    /// The press of the Show that is opening the screen's capture, while the
    /// scene still hides it.
    pub(super) screen_opening: Option<u64>,
    /// The screen was shown or hidden while a start waited, which takes care
    /// of its capture only if it goes on.
    pub(super) screen_changed_in_start: bool,
    /// The latest switch refusal in the streamer's words, by the intent it
    /// answered, so a caller that asked can say why (#2491: Images).
    last_refusal: Option<(u64, SwitchRefusal)>,
    /// The recording Follow the app in front already said it can't change
    /// ([`super::fixed_picture`]).
    pub(super) follow_refused_in: Option<String>,
}

/// A refused scene change, as the toast told it: the backend's code and the
/// reason in the streamer's words ("This scene needs a screen or window…").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchRefusal {
    pub code: String,
    pub reason: String,
}

impl SwitchCore {
    /// `layoutIntentIdRef`: the latest layout intent.
    pub(super) fn intent(&self) -> u64 {
        self.intent_id
    }

    /// The latest press of Show or Hide is a Show that opens the capture of a
    /// screen its scene still hides: nothing that finds it hidden ends it.
    pub(super) fn opens_hidden_screen(&self) -> bool {
        self.screen_opening == Some(self.screen_press)
    }

    /// `nativePreviewCommittedSceneRef.sceneRevision`: the newest committed
    /// layout transaction's revision (0 before any).
    pub(super) fn committed_revision(&self) -> u64 {
        self.last_commit
            .as_ref()
            .map_or(0, |commit| commit.revision)
    }

    /// The backend that answers from now on. Another process counts its scene
    /// revisions from the start, so nothing of the last one compares.
    pub(super) fn follow_backend(&mut self, pid: u32) {
        if self.revisions_of.replace(pid).is_some_and(|old| old != pid) {
            self.last_commit = None;
            self.last_cut = None;
            // Its scene is the one known so far: no commit is before it now.
            for cut in &mut self.cuts_to_save {
                cut.revision = 0;
            }
        }
    }

    /// The newest commit in the words a follower of the scene compares.
    pub(super) fn layout_commit(&self) -> Option<Arc<LayoutCommit>> {
        self.last_commit.as_ref()?.follow.clone()
    }

    /// `layoutIntentAwaitingProofRef !== null`: a commit waits for its
    /// proof (S1.6b part 5a: the working sources' reconcile waits too).
    pub(super) fn awaits_proof(&self) -> bool {
        self.awaiting_proof.is_some()
    }

    /// S1.6a part 6c: the Clips ring's start answered; a switch held for it
    /// asks again (#1640).
    pub(super) fn wake_waiters(&self) {
        self.signals.tick();
    }

    /// `workingAppRef`: the app the working setup was made for, if any
    /// (S1.6b part 5a: the reconcile resolves its window first).
    pub(super) fn working_app_ref(&self) -> Option<&Value> {
        self.working_app.as_ref()
    }

    /// The working setup's app, background and origin at launch
    /// (`workingAppRef`, `workingBackground`, `workingOriginRef`).
    pub(super) fn launch(&mut self, working: Option<&WorkingScene>) {
        self.working_app = working
            .and_then(|working| get(working.visual.get("sources"), "app"))
            .filter(|app| app.is_object())
            .cloned();
        self.working_background =
            working.and_then(|working| resolve_saved_background(working.visual.get("background")));
        self.origin = working.map_or(Origin::Saved, |working| working.origin);
    }
}

/// D18/D4's screen flags on a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenFlags {
    /// `verticalLegScreen`: the running vertical leg of the scene draws the
    /// selected screen, so it is needed (started, or switched to, and kept).
    pub vertical_leg_screen: bool,
    /// `retainScreen`: a program with no screen keeps an existing capture of
    /// that same target.
    pub retain_screen: bool,
}

/// What [`transaction_screen_flags`] reads.
pub struct ScreenFlagsInput<'a> {
    /// The commit goes through `scene.layout.apply_live`.
    pub live_method: bool,
    pub session_active: bool,
    /// The layout the commit sends.
    pub layout: &'a Value,
    /// The sources the commit sends.
    pub sources: &'a Value,
    /// The capture config the commit was built from.
    pub config: &'a Value,
    /// The stored scene this commit puts or keeps on stream.
    pub leg_scene: Option<&'a Scene>,
    /// The preview's screen capture is live or starting.
    pub screen_capture_running: bool,
}

/// `requestLayoutTransaction`'s `verticalLegScreen` and `retainScreen`
/// (plan 231 D4, D18), as the renderer computes them, except for a screen its
/// layout hides (W162): that is drawn nowhere, so it needs no capture for a
/// vertical leg that hides it, and still needs one for a leg that shows it.
/// Hidden in the program, it is never retained: only a layout with no place
/// for a screen keeps a running capture for the switch back.
pub fn transaction_screen_flags(input: &ScreenFlagsInput) -> ScreenFlags {
    let capture_off = input.sources.get("captureOff") == Some(&Value::Bool(true));
    let selects_screen = !capture_off
        && (truthy(input.sources.get("screenId")) || truthy(input.sources.get("windowId")));
    let mut leg_config = input.config.clone();
    if let Value::Object(map) = &mut leg_config {
        map.insert("layout".into(), input.layout.clone());
    }
    let vertical_leg_screen = input.live_method
        && input.session_active
        && !layout_draws_screen(input.layout)
        && selects_screen
        && input.leg_scene.is_some_and(|scene| {
            simulcast_armed(&leg_config) && layout_draws_screen(&scene.vertical)
        });
    let retain_screen = !layout_shows_screen(input.layout)
        && !vertical_leg_screen
        && !capture_off
        && same_capture_target(input.sources, &input.config["sources"])
        && input.screen_capture_running;
    ScreenFlags {
        vertical_leg_screen,
        retain_screen,
    }
}

/// `cameraLookLayout` on the JSON layout: the chosen camera's look replaces
/// whatever look the layout held; none for a camera without one. (The
/// camera's background half of `cameraOutputLayout` is part 4.)
pub fn camera_look_on_layout(
    layout: &Value,
    camera_id: Option<&str>,
    studio: &StudioSettings,
) -> Value {
    let mut layout = layout.clone();
    if let Value::Object(map) = &mut layout {
        map.remove("cameraLook");
        if let Some(look) = studio.camera_look(camera_id) {
            map.insert("cameraLook".into(), look);
        }
    }
    layout
}

/// `withoutSceneShortcut` (`shared/global-shortcuts.ts`): deletion
/// releases the scene's key; the other keys stay.
pub fn without_scene_shortcut(config: Option<&Value>, id: &str) -> Value {
    let mut next = config
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut scenes = get(config, "scenes")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    scenes.remove(id);
    next.insert("scenes".into(), Value::Object(scenes));
    Value::Object(next)
}

/// `isSceneReloadSuperseded` (#1639).
pub fn is_scene_reload_superseded(error: &RpcError) -> bool {
    error.code == SCENE_RELOAD_SUPERSEDED_CODE
}

/// A scene names a background picture the backend doesn't know yet: at each
/// READY the app registers its pictures, and a commit can come first.
pub fn is_background_unregistered(error: &RpcError) -> bool {
    error.code == "managed-background-rejected" && error.message.contains("is not registered")
}

/// `sceneReloadRetryDelayMs` (#1639): 1 s, doubling, at most 15 s.
pub fn scene_reload_retry_delay(attempt: u32) -> Duration {
    let ms = 1_000u64.saturating_mul(1u64 << attempt.min(16));
    Duration::from_millis(ms.min(15_000))
}

/// The keys of a source selection that say which camera it uses.
fn is_camera_key(key: &str) -> bool {
    matches!(
        key,
        "cameraId"
            | "cameraName"
            | "cameraOff"
            | "cameraCloseUp"
            | "wantedCameraId"
            | "wantedCameraName"
    )
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// The intent a transaction minted (or the latest one when it was refused
/// before minting), and whether the backend committed it.
struct TransactionOutcome {
    committed: bool,
    intent: u64,
}

/// `holdSceneGoingOn`'s release, on drop (D16): a scene can't be deleted
/// from the click until its last transaction settles.
pub(super) struct GoingOn<B: StudioBackend> {
    studio: Arc<Studio<B>>,
    id: String,
}

impl<B: StudioBackend> Drop for GoingOn<B> {
    fn drop(&mut self) {
        let mut inner = self.studio.lock();
        let holds = &mut inner.scenes.switch.going_on;
        match holds.get_mut(&self.id) {
            Some(count) if *count > 1 => *count -= 1,
            _ => {
                holds.remove(&self.id);
            }
        }
    }
}

/// The transaction's `finally` as a guard: minted, a transaction always
/// ends (`end_transaction`), however its future ends. Electron's
/// transaction is a promise nobody can cancel; a Rust future can be dropped
/// at any `.await` (a dropped GPUI task, a deck ack's timeout), and without
/// this `awaiting_proof` would stay set, so `wait_for_layout_proof` and every
/// later Record or Go Live would wait forever. The receipt hands it to the
/// settle task, which ends the transaction after the proof.
pub(super) struct TransactionEnd<B: StudioBackend> {
    studio: Arc<Studio<B>>,
    intent: u64,
}

impl<B: StudioBackend> Drop for TransactionEnd<B> {
    fn drop(&mut self) {
        self.studio.end_transaction(self.intent);
    }
}

/// #1643: a start's hold on the scene it carries, released when its
/// answer is applied (or however the start ends).
pub(super) struct StartSceneHold<'a, B: StudioBackend> {
    studio: &'a Studio<B>,
    generation: u64,
}

impl<B: StudioBackend> Drop for StartSceneHold<'_, B> {
    fn drop(&mut self) {
        let mut inner = self.studio.lock();
        let switch = &mut inner.scenes.switch;
        if switch.start_scene == Some(self.generation) {
            switch.start_scene = None;
            switch.signals.tick();
        }
    }
}

/// What a transaction found when it was asked for.
enum Gate {
    /// A start holds the scene: wait for it, then ask again.
    WaitStart,
    /// S1.6a part 6c: the change crosses the orientation while only the
    /// Clips ring runs: stop it (these commands), wait for Idle, ask again.
    RingStepsAside(Vec<super::clips_ring::ClipsCommand>),
    /// Refused before minting, with the latest intent.
    Refused {
        why: GateRefusal,
        latest: u64,
    },
    Minted(Box<Minted>),
}

/// Why a transaction was refused before it was minted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GateRefusal {
    /// The recording keeps the picture it started with.
    FixedPicture,
    OrientationLock,
    Reconnecting,
}

/// A minted transaction: its intent, and what it was built from.
struct Minted {
    intent: u64,
    requested: Value,
    studio: StudioSettings,
    background: Option<Value>,
    leg_scene: Option<Scene>,
    protected: Vec<u32>,
    session_active: bool,
    generation: u64,
    /// The scene's other cameras (plan 279 M5).
    others: Vec<String>,
}

/// A commit's sources with every kind picked or switched off since the
/// switch was asked for (`before` is the settings' sources then, `now` the
/// ones today): the pick is newer than the commit, so it stays, and an Off is
/// never undone by a scene or look change that was already on its way. True
/// when the screen or window was picked.
fn sources_with_newer_picks(committed: &Value, before: &Value, now: &Value) -> (Value, bool) {
    let mut sources = committed.clone();
    let mut capture = false;
    for kind in [
        SourceKind::Capture,
        SourceKind::Camera,
        SourceKind::Microphone,
    ] {
        // An absent key, `null` and `false` say the same.
        let said = |sources: &Value, field: &str| {
            sources
                .get(field)
                .filter(|value| !value.is_null() && **value != Value::Bool(false))
                .cloned()
        };
        let picked = source_kind_fields(kind)
            .iter()
            .any(|field| said(before, field) != said(now, field));
        if picked {
            sources = merge_source_kind(&sources, now, kind);
            capture |= kind == SourceKind::Capture;
        }
    }
    (sources, capture)
}

/// The switch's name when nothing names it (#1275): "Freeform", or the
/// layout's label.
pub fn default_switch_target(layout: &Value) -> String {
    if layout.get("arrangementMode") == Some(&json!("freeform")) {
        "Freeform".to_string()
    } else {
        layout_preset_label(layout_preset(layout), false)
    }
}

fn remember_failed() -> NoticeCommand {
    NoticeCommand::Show(
        ToastRequest::error(copy::REMEMBER_FAILED)
            .id(copy::REMEMBER_FAILED_ID)
            .description(copy::REMEMBER_FAILED_BODY)
            .finish(),
    )
}

fn warning(title: impl Into<String>, id: &str, description: Option<&str>) -> NoticeCommand {
    NoticeCommand::Show(
        ToastRequest::warning(title)
            .id(id)
            .maybe_description(description.map(str::to_string))
            .finish(),
    )
}

impl Inner {
    /// The scene on stream and the latest intent, as one [`ReloadMark`].
    pub(super) fn reload_mark(&self) -> ReloadMark {
        ReloadMark {
            scene_id: self.scenes.on_stream.clone(),
            intent: self.scenes.switch.intent_id,
        }
    }

    /// `persistWorkingVisual`: the working setup's checkpoint
    /// (`videorc.working-scene.v1`) and, out of band, D11's autosave: a
    /// confirmed edit made while a scene is on stream saves into it (its
    /// look, and a picked screen; never its audio). A refused checkpoint
    /// says "Couldn't remember this scene for next time". `cause` names the
    /// caller in the log line.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn persist_working_visual(
        &mut self,
        layout: &Value,
        sources: &Value,
        background: Option<&Value>,
        saved_id: Option<&str>,
        now: &str,
        logger: &Logger,
        cause: &str,
    ) {
        // Which scene a working look is saved into, its screen and why: a
        // scene that later shows another window says where it got it.
        let screen = ["windowId", "screenId"]
            .into_iter()
            .find_map(|key| sources.get(key).and_then(Value::as_str))
            .unwrap_or("-");
        logger.info(format!(
            "[scenes] working visual persisted for {} ({cause}): screen {screen}",
            saved_id.unwrap_or("-"),
        ));
        let mut with_app = sources.clone();
        if let Value::Object(map) = &mut with_app {
            match &self.scenes.switch.working_app {
                Some(app) => map.insert("app".into(), app.clone()),
                None => map.remove("app"),
            };
        }
        let raw = json!({
            "layout": layout,
            "sources": visual_sources(&with_app),
            "background": snapshot_background(background),
        });
        let visual = match normalize_scene_visual(&raw) {
            Ok(visual) => visual,
            Err(error) => {
                logger.warn(format!("[scenes] the working scene did not read: {error}"));
                return;
            }
        };
        self.scenes.switch.confirmed_visual = Some(visual.clone());
        let persisted = self.scenes.switch.persisted.clone();
        let autosave = (persisted.scene_id.as_deref() != saved_id
            || persisted.visual.as_ref() != Some(&visual))
        .then(|| {
            self.scenes.switch.persisted = Persisted {
                scene_id: saved_id.map(str::to_string),
                visual: Some(visual.clone()),
                shows: Some(shows_from_sources(
                    visual.get("sources").unwrap_or(&Value::Null),
                )),
            };
            persisted
        });
        let working = WorkingScene {
            origin: self.scenes.switch.origin,
            scene_id: saved_id.map(str::to_string),
            visual: visual.clone(),
        };
        let write = SettingWrite::Put {
            key: keys::WORKING_SCENE.to_string(),
            value: encode(&working.to_json()),
        };
        if let Err(error) = self.stage_writes(&[write], logger) {
            logger.warn(format!(
                "[scenes] the working scene was not saved: {}",
                error.message
            ));
            self.scenes.notices.push(remember_failed());
        }
        // `autosaveSavedScene(persisted, savedSceneId, visual)`.
        let Some(previous) = autosave else {
            return;
        };
        let Some(state) = &self.scenes.state else {
            return;
        };
        let scene = scene_edit_autosave(&EditAutosave {
            previous_scene_id: previous.scene_id.as_deref(),
            previous_shows: previous.shows.as_ref(),
            scene_id: saved_id,
            scenes: &state.library.scenes,
            visual: &visual,
            now,
        });
        if let Some(library) = scene.and_then(|scene| state.replace(&scene).ok()) {
            self.write_library(library, false);
        }
    }

    /// `sceneIsGoingOn` (D16): a switch to it runs, or it committed and the
    /// stream waits for its proof.
    pub(super) fn scene_is_going_on(&self, id: &str) -> bool {
        let switch = &self.scenes.switch;
        switch.going_on.contains_key(id)
            || (switch.awaiting_proof.is_some()
                && switch
                    .last_commit
                    .as_ref()
                    .and_then(|commit| commit.saved_id.as_deref())
                    == Some(id)
                && self.scenes.on_stream.as_deref() != Some(id))
    }

    /// `workingVisual`: the look on stream now (the capture config's layout
    /// and sources with the working app, and the working background).
    pub(super) fn working_visual(&self) -> Option<Value> {
        let mut sources = self.capture.config["sources"].clone();
        if let Value::Object(map) = &mut sources {
            match &self.scenes.switch.working_app {
                Some(app) => map.insert("app".into(), app.clone()),
                None => map.remove("app"),
            };
        }
        normalize_scene_visual(&json!({
            "layout": self.capture.config["layout"],
            "sources": visual_sources(&sources),
            "background": snapshot_background(self.scenes.switch.working_background.as_ref()),
        }))
        .ok()
    }

    /// The scene a start carries (`sceneWithBackground` through
    /// `buildStartSessionParams`): the committed scene with the working
    /// background, sent only when that background is set (`includeScene`;
    /// the Studio has no scene edit mode). Without it the backend rebuilds
    /// the scene from the layout and sources, with no background. An error
    /// is a working background the backend couldn't read.
    pub(super) fn start_scene(&self) -> Result<Option<videorc_protocol::Scene>, serde_json::Error> {
        let Some(background) = self.scenes.switch.working_background.as_ref() else {
            return Ok(None);
        };
        let Some(mut scene) = self.sources.scene.clone() else {
            return Ok(None);
        };
        scene.background = Some(serde_json::from_value(background.clone())?);
        // One name per camera, as the sources and the layout beside it.
        for source in &mut scene.sources {
            source.id = box_id(source);
        }
        Ok(Some(scene))
    }

    /// `rememberLayoutTransactionSnapshot`: the newest commit by revision.
    /// The layout undo (plan 174 S3.9, D15) remembers the committed layout
    /// this commit replaced: the last commit's, or before any commit this
    /// launch, the layout the Studio started from. A commit that changes no
    /// layout field (a background edit, a reconciliation) leaves the slot.
    fn remember_commit(&mut self, committed: Committed) {
        let scene = self.scene_named_by(&committed);
        for cut in &mut self.scenes.switch.cuts_to_save {
            if (cut.scene.0 + 1..cut.revision).contains(&committed.revision) {
                cut.scene = (
                    committed.revision,
                    scene.clone().or_else(|| cut.scene.1.take()),
                );
                cut.previous = SceneCamera::of_sources(&committed.sources);
            }
        }
        let current = self.scenes.switch.last_commit.take();
        let newest = current
            .as_ref()
            .is_none_or(|previous| previous.revision <= committed.revision);
        if newest {
            let replaced = match &current {
                Some(previous) => super::scene_editor::LayoutUndoEntry {
                    layout: previous.layout.clone(),
                    saved_id: previous.saved_id.clone(),
                    origin: previous.origin,
                },
                None => super::scene_editor::LayoutUndoEntry {
                    layout: self.capture.config["layout"].clone(),
                    saved_id: self.scenes.on_stream.clone(),
                    origin: self.scenes.switch.origin,
                },
            };
            self.scenes.switch.undo = super::scene_editor::layout_undo_after_commit(
                self.scenes.switch.undo.take(),
                Some(replaced),
                &committed.layout,
            );
        }
        self.scenes.switch.last_commit = Some(latest_layout_transaction_commit(
            current,
            committed,
            |commit| commit.revision,
        ));
    }

    /// The scene that shows a cut made at `revision` remembers its camera,
    /// once no scene request is out. True when something was written.
    pub(super) fn remember_cut(
        &mut self,
        revision: u64,
        camera: SceneCamera,
        previous: Option<SceneCamera>,
        now: &str,
    ) -> bool {
        let on_stream = self.scenes.on_stream.clone();
        let scene = match &self.scenes.switch.last_commit {
            Some(commit) => {
                let named = self.scene_named_by(commit).or_else(|| on_stream.clone());
                if commit.revision < revision {
                    (commit.revision, named)
                } else if named != on_stream {
                    // Another scene is going on: the cut was in the one before.
                    (0, on_stream)
                } else if commit.follow.is_none()
                    && SceneCamera::of_sources(&commit.sources)
                        .is_some_and(|shown| shown.shows_as(&camera))
                {
                    // Read back from the backend with the cut in it.
                    (commit.revision, on_stream)
                } else {
                    // The same scene, sent again with its camera from before.
                    return false;
                }
            }
            None => (0, on_stream),
        };
        self.scenes.switch.cuts_to_save.push(CutToSave {
            revision,
            camera,
            previous,
            scene,
        });
        self.save_cuts(now)
    }

    fn save_cuts(&mut self, now: &str) -> bool {
        if self.scenes.switch.commits_on_their_way > 0 {
            return false;
        }
        let mut saved = false;
        for cut in std::mem::take(&mut self.scenes.switch.cuts_to_save) {
            if let (_, Some(id)) = &cut.scene {
                saved |= self.remember_scene_camera(id, cut.previous.as_ref(), &cut.camera, now);
            }
        }
        saved
    }

    /// The stored scene a commit puts on stream. None keeps the one on (D2).
    fn scene_named_by(&self, commit: &Committed) -> Option<String> {
        let named = commit.saved_id.clone();
        named.filter(|id| self.stored_scene(id).is_some())
    }

    /// The scene viewers see, also while its commit waits for its proof. None
    /// while a scene request is out: its answer says which one it is.
    pub(super) fn scene_shown(&self) -> Option<String> {
        let switch = &self.scenes.switch;
        if switch.commits_on_their_way > 0 {
            return None;
        }
        switch
            .last_commit
            .as_ref()
            .and_then(|commit| self.scene_named_by(commit))
            .or_else(|| self.scenes.on_stream.clone())
    }

    /// The camera viewers saw before the backend's `revision`: a commit that
    /// waits for its proof isn't in the settings yet.
    pub(super) fn camera_shown_before(&self, revision: u64) -> Option<SceneCamera> {
        let switch = &self.scenes.switch;
        let since = switch.last_cut.as_ref().map_or(0, |cut| cut.revision);
        let waiting = switch.last_commit.as_ref().filter(|commit| {
            switch.awaiting_proof.is_some() && (since..revision).contains(&commit.revision)
        });
        SceneCamera::of_sources(
            waiting.map_or(&self.capture.config["sources"], |commit| &commit.sources),
        )
    }

    /// `noteSceneSwitchPhase`: a phase only moves the switch that reached
    /// it, never a newer one. True when the progress changed.
    fn note_switch_phase(&mut self, intent: u64, patch: SceneSwitchPatch) -> bool {
        let switch = &mut self.scenes.switch;
        match advance_scene_switch_progress(switch.progress.as_ref(), intent, patch) {
            Some(next) => {
                switch.progress = Some(next);
                true
            }
            None => false,
        }
    }

    /// The intent, and the pending state (`requestLayoutTransaction`'s
    /// synchronous part): the pending layout and the progress (#1275) light
    /// unless the commit is background-only.
    fn mint_transaction(
        &mut self,
        layout: &Value,
        options: &TransactionOptions,
        session_active: bool,
    ) -> Minted {
        // The switch hands the backend its own exclusion list: the cache of
        // what the backend holds can no longer vouch for it (Neon re-review
        // 2), so the next change is always sent.
        self.exclusion.forget_sent();
        let switch = &mut self.scenes.switch;
        let now = now_ms();
        let intent = (switch.intent_id + 1).max(now);
        switch.intent_id = intent;
        switch.awaiting_proof = Some(intent);
        switch.transaction_pending = true;
        switch.pending_id = options.saved_scene_id.clone().flatten();
        // Background-only commits keep the same preset: no pending mark.
        if !options.quiet {
            switch.pending_layout = Some(LayoutTarget::of(layout));
            let target = options
                .target_name
                .clone()
                .unwrap_or_else(|| default_switch_target(layout));
            switch.progress = Some(start_scene_switch_progress(
                switch.progress.as_ref(),
                intent,
                &target,
                now,
            ));
        }
        let background = match &options.background_override {
            Some(background) => background.clone(),
            None => switch.working_background.clone(),
        };
        let leg_id = match &options.saved_scene_id {
            Some(id) => id.clone(),
            None => self.scenes.on_stream.clone(),
        };
        let leg_scene = leg_id.and_then(|id| self.stored_scene(&id));
        let sources = options
            .sources_override
            .as_ref()
            .unwrap_or(&self.capture.config["sources"]);
        let others = self.other_cameras_of(layout, sources, leg_scene.as_ref());
        Minted {
            others,
            intent,
            requested: self.capture.config.clone(),
            studio: self.aligned_studio_settings(),
            background,
            leg_scene,
            protected: self.exclusion.wanted.clone(),
            session_active,
            generation: self.bootstrap_generation,
        }
    }

    /// What the capture shows now, with the working app
    /// (`showsFromSources(visualSources({...sources, app}))`).
    pub(super) fn working_shows(&self) -> SceneShows {
        let mut sources = self.capture.config["sources"].clone();
        if let (Value::Object(map), Some(app)) = (&mut sources, &self.scenes.switch.working_app) {
            map.insert("app".into(), app.clone());
        }
        shows_from_sources(&visual_sources(&sources))
    }

    /// A stored scene edited in place and written (a refusal writes nothing).
    fn replace_scene(&mut self, scene: &Scene) -> bool {
        let edit = self
            .scenes
            .state
            .as_ref()
            .and_then(|state| state.replace(scene).ok());
        match edit {
            Some(library) => self.write_library(library, false),
            None => false,
        }
    }
}

impl<B: StudioBackend> Studio<B> {
    /// The preview element's presentation, for the transaction's proof
    /// (`getPreviewWindowState` and the surface's presented revision).
    pub fn set_presentation_probe(&self, probe: PresentationProbe) {
        self.lock().scenes.switch.presentation = Some(probe);
        self.publish();
    }

    /// `reportError(error, {action: 'switch', object: 'the scene'})`.
    fn report_switch_error(&self, error: &RpcError) {
        let connected = {
            let mut inner = self.lock();
            let reason = crate::user_error::user_error_message(
                Failure::Rpc(error),
                Some(copy::SWITCH_THE_SCENE),
            )
            .description;
            let intent = inner.scenes.switch.intent_id;
            inner.scenes.switch.last_refusal = Some((
                intent,
                SwitchRefusal {
                    code: error.code.clone(),
                    reason,
                },
            ));
            matches!(inner.connection, Connection::Connected { .. })
        };
        if error.code == super::fixed_picture::SCENE_CHANGE_REFUSED_CODE {
            self.post(vec![super::fixed_picture::scene_notice()]);
            return;
        }
        if let Some(command) = backend_error_toast(error, connected, copy::SWITCH_THE_SCENE) {
            self.post(vec![command]);
        }
    }

    /// D18: the preview's screen capture is live or starting
    /// (`previewScreenStatusRef`), as the `preview.screen.status` reads and
    /// events the Health telemetry keeps say.
    fn screen_capture_running(&self) -> bool {
        self.telemetry
            .borrow()
            .preview_screen
            .as_ref()
            .and_then(|status| status.get("state"))
            .and_then(Value::as_str)
            .is_some_and(|state| state == "live" || state == "starting")
    }

    /// `holdSceneGoingOn(id)`: released when the guard drops.
    fn hold_going_on(self: &Arc<Self>, id: &str) -> GoingOn<B> {
        *self
            .lock()
            .scenes
            .switch
            .going_on
            .entry(id.to_string())
            .or_default() += 1;
        GoingOn {
            studio: self.clone(),
            id: id.to_string(),
        }
    }

    /// D16: whether a switch is putting scene `id` on stream.
    pub fn scene_is_going_on(&self, id: &str) -> bool {
        self.lock().scene_is_going_on(id)
    }

    /// The manual-apply listeners (`subscribeManualSceneApply`, plan 210
    /// S10): the id of every saved scene an apply puts on that is not the
    /// follower's own (a click, a key, a remote, an agent), so Follow the app
    /// in front holds until the next app change.
    pub fn manual_scene_applies(&self) -> broadcast::Receiver<String> {
        self.lock().scenes.switch.signals.manual.subscribe()
    }

    /// #1643: waits while a Record or Go Live start holds the scene it was
    /// asked with (`sessionStartScenePromiseRef`); #1640: or while the Clips
    /// ring's own start is in flight (`replayStartPromiseRef`).
    async fn wait_for_start_scene(&self) {
        loop {
            let mut tick = {
                let inner = self.lock();
                if inner.scenes.switch.start_scene.is_none() && !inner.clips.ring.start_in_flight()
                {
                    return;
                }
                inner.scenes.switch.signals.tick.subscribe()
            };
            let _ = tick.changed().await;
        }
    }

    /// #1643: waits while a switch awaits its proof
    /// (`layoutProofWaitersRef`): a start then reads the scene it left, and
    /// a newer switch awaiting its proof keeps it waiting for that one.
    pub(super) async fn wait_for_layout_proof(&self) {
        loop {
            let mut tick = {
                let inner = self.lock();
                if inner.scenes.switch.awaiting_proof.is_none() {
                    return;
                }
                inner.scenes.switch.signals.tick.subscribe()
            };
            let _ = tick.changed().await;
        }
    }

    /// #1643: a start that is going to send its `session.start` holds the
    /// scene it carries until its answer is applied: a switch asked for
    /// meanwhile waits. `None` when a switch awaits its proof (the start
    /// waits for it first).
    pub(super) fn hold_start_scene(&self) -> Option<StartSceneHold<'_, B>> {
        let mut inner = self.lock();
        let switch = &mut inner.scenes.switch;
        if switch.awaiting_proof.is_some() {
            return None;
        }
        switch.start_scene_generation += 1;
        let generation = switch.start_scene_generation;
        switch.start_scene = Some(generation);
        Some(StartSceneHold {
            studio: self,
            generation,
        })
    }

    /// `releaseStartScene`: the start's scene is committed and its state
    /// known; a switch held for it now goes to the session it started.
    pub(super) fn release_start_scene(&self) {
        let mut inner = self.lock();
        let switch = &mut inner.scenes.switch;
        if switch.start_scene.take().is_some() {
            switch.signals.tick();
        }
    }

    /// `requestLayoutTransaction` (plan 231): answers the commit receipt
    /// (the backend committed this intent, or a failed request's backend
    /// truth is the requested scene), which is what a deck's ack waits for.
    /// The Studio takes the commit after its proof, and only while it is the
    /// latest switch; the proof's notices follow.
    pub async fn request_layout_transaction(
        self: &Arc<Self>,
        layout: Value,
        options: TransactionOptions,
    ) -> bool {
        self.layout_transaction(layout, options, None)
            .await
            .committed
    }

    /// [`Self::request_layout_transaction`], with the refusal the toast told
    /// when this transaction was not committed (`None`: committed, or
    /// superseded by a newer intent with no refusal of its own).
    pub(super) async fn request_layout_transaction_explained(
        self: &Arc<Self>,
        layout: Value,
        options: TransactionOptions,
    ) -> Result<(), Option<SwitchRefusal>> {
        let outcome = self.layout_transaction(layout, options, None).await;
        if outcome.committed {
            return Ok(());
        }
        let inner = self.lock();
        Err(inner
            .scenes
            .switch
            .last_refusal
            .as_ref()
            .filter(|(intent, _)| *intent == outcome.intent)
            .map(|(_, refusal)| refusal.clone()))
    }

    async fn layout_transaction(
        self: &Arc<Self>,
        layout: Value,
        options: TransactionOptions,
        hold: Option<GoingOn<B>>,
    ) -> TransactionOutcome {
        // #1643: a Record or Go Live start in flight carries the scene as it
        // was, and the backend commits it as the session starts. This change
        // runs once that start answers, as a change to the session it
        // started, so the start's scene never lands over it. #1640: the Clips
        // ring's own start the same.
        // Plan 181: a change that crosses the orientation while only the
        // ring runs stops the ring and runs idle; the ring is held until
        // this transaction is done, however it ends.
        let mut ring_hold: Option<super::clips_actions::ClipsOrientationHold<'_, B>> = None;
        let minted = loop {
            self.wait_for_start_scene().await;
            let gate = {
                let mut guard = self.lock();
                let inner = &mut *guard;
                inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
                let session_active = inner.session.is_active();
                let crosses = Orientation::of_layout(&layout)
                    != Orientation::of_layout(&inner.capture.config["layout"]);
                let latest = inner.scenes.switch.intent_id;
                if inner.scenes.switch.start_scene.is_some() || inner.clips.ring.start_in_flight() {
                    Gate::WaitStart
                } else if crosses
                    && ring_hold.is_none()
                    && super::session_is_replay_only(inner.session.status())
                {
                    let facts = inner.clips_facts(false, false);
                    Gate::RingStepsAside(inner.clips.ring.hold_for_orientation(&facts))
                } else if inner.picture_is_fixed() {
                    inner.scenes.switch.last_refusal =
                        Some((latest, super::fixed_picture::scene_refusal()));
                    Gate::Refused {
                        why: GateRefusal::FixedPicture,
                        latest,
                    }
                } else if session_active && crosses {
                    Gate::Refused {
                        why: GateRefusal::OrientationLock,
                        latest,
                    }
                } else if !matches!(inner.connection, Connection::Connected { .. }) {
                    Gate::Refused {
                        why: GateRefusal::Reconnecting,
                        latest,
                    }
                } else {
                    Gate::Minted(Box::new(inner.mint_transaction(
                        &layout,
                        &options,
                        session_active,
                    )))
                }
            };
            match gate {
                Gate::WaitStart => continue,
                Gate::RingStepsAside(commands) => {
                    ring_hold = Some(super::clips_actions::ClipsOrientationHold(self));
                    self.run_clips(commands).await;
                    self.wait_for_recording_idle(super::clips_actions::RING_STEP_ASIDE_WAIT)
                        .await;
                    continue;
                }
                Gate::Refused { why, latest } => {
                    let notice = match why {
                        GateRefusal::FixedPicture => super::fixed_picture::scene_notice(),
                        GateRefusal::OrientationLock => {
                            warning(copy::ORIENTATION_LOCK, copy::ORIENTATION_LOCK_ID, None)
                        }
                        GateRefusal::Reconnecting => warning(
                            copy::RECONNECTING,
                            OFFLINE_TOAST_ID,
                            Some(copy::SCENE_DID_NOT_CHANGE),
                        ),
                    };
                    self.post(vec![notice]);
                    return TransactionOutcome {
                        committed: false,
                        intent: latest,
                    };
                }
                Gate::Minted(minted) => break *minted,
            }
        };
        let Minted {
            intent,
            requested,
            studio,
            background,
            leg_scene,
            protected,
            session_active,
            generation,
            others,
        } = minted;
        // From here the transaction ends however this future ends.
        let ending = TransactionEnd {
            studio: self.clone(),
            intent,
        };
        self.publish();

        let mut sources = options
            .sources_override
            .clone()
            .unwrap_or_else(|| requested["sources"].clone());
        name_other_cameras(&mut sources, &others);
        let devices = self.lock().sources.devices.devices.clone();
        // Plan 258: the camera's look and background at the output boundary
        // (`cameraOutputLayout`), so no commit can drop either.
        let layout = super::camera_background::camera_output_layout(
            &layout,
            string(sources.get("cameraId")),
            string(sources.get("cameraName")),
            crate::cameras::close_up::is_chosen(&sources),
            &studio,
            &devices,
        );
        let mut layout = with_camera_looks(&layout, &others, &studio, &devices);
        crate::cameras::ids::say_off(
            &mut layout,
            string(sources.get("cameraId")),
            &devices,
            &studio,
        );

        // Plan 210 S3: the strict check, against the held devices (one fresh
        // list only for a source missing from it), beside the baseline
        // revision a failed request is judged by.
        let preflight = async {
            if !options.strict_sources {
                return None;
            }
            let scene_app = options.scene_app.clone().flatten();
            let visual = preflight_visual(&layout, &sources, background.as_ref());
            let backend = self.backend.clone();
            // The managed background's file check is the app's (S1.6c); a
            // saved background is taken as there.
            Some(
                run_saved_scene_preflight(
                    &visual,
                    scene_app.as_ref(),
                    &devices,
                    async move { backend.devices().await.ok().map(|list| list.devices) },
                    None::<std::future::Ready<bool>>,
                )
                .await,
            )
        };
        let (baseline, preflight) = tokio::join!(
            self.backend
                .scene_request(COMPOSITOR_STATUS_METHOD, Value::Null),
            preflight
        );
        if let Some(result) = preflight.filter(|result| !result.issues.is_empty()) {
            self.config.logger.warn(format!(
                "[scenes] the switch was refused before it was sent: {}",
                result.issues.join(" ")
            ));
            if self.lock().scenes.switch.intent_id == intent {
                // A plain `Error` in the renderer: its words go to the log,
                // never to the toast.
                let error = RpcError::new(
                    "scene.preflight",
                    "scene-preflight-refused",
                    result.issues.join(" "),
                );
                self.report_switch_error(&error);
            }
            drop(ending);
            return TransactionOutcome {
                committed: false,
                intent,
            };
        }

        let method = if session_active || options.camera_look_only {
            APPLY_LIVE_METHOD
        } else {
            APPLY_PREVIEW_METHOD
        };
        let flags = transaction_screen_flags(&ScreenFlagsInput {
            live_method: method == APPLY_LIVE_METHOD,
            session_active,
            layout: &layout,
            sources: &sources,
            config: &requested,
            leg_scene: leg_scene.as_ref(),
            screen_capture_running: self.screen_capture_running(),
        });
        let video = options
            .video_override
            .clone()
            .unwrap_or_else(|| requested["video"].clone());
        let mut params = json!({
            "intentId": intent,
            "sources": sources.clone(),
            "layout": layout.clone(),
            "video": video.clone(),
            "protectedOverlayWindowIds": protected,
        });
        if let Some(background) = &background {
            params["background"] = background.clone();
        }
        if flags.vertical_leg_screen {
            params["verticalLegScreen"] = json!(true);
        } else if flags.retain_screen {
            params["retainScreen"] = json!(true);
        }
        if let Some(ms) = studio
            .scene_transition_ms()
            .filter(|_| !options.camera_look_only)
        {
            params["transitionMs"] = json!(ms);
        }
        // #1275: what the scene shows decides which first frame it waits on.
        let requested_scene =
            requested_transaction_scene(&layout, &sources, &video, background.as_ref());
        let shown = |kinds: &[&str]| {
            requested_scene["sources"]
                .as_array()
                .is_some_and(|sources| {
                    sources.iter().any(|source| {
                        source["visible"] != Value::Bool(false)
                            && kinds.contains(&source["kind"].as_str().unwrap_or_default())
                    })
                })
        };
        let starting = SceneSwitchPatch {
            phase: Some(SceneSwitchPhase::Starting),
            shows_camera: Some(shown(&["camera"])),
            shows_screen: Some(shown(&["screen", "window"])),
        };
        if self.lock().note_switch_phase(intent, starting) {
            self.publish();
        }
        let revision_before = baseline
            .ok()
            .and_then(|status| status.get("sceneRevision").and_then(Value::as_u64));

        let on_its_way = CommitOnItsWay::new(self);
        let status = match self.backend.scene_request(method, params).await {
            Ok(status) => status,
            Err(error) => {
                self.config.logger.warn(format!(
                    "[scenes] {method} failed: {} ({})",
                    error.message, error.code
                ));
                let committed = self
                    .reconcile_failed_transaction(
                        intent,
                        &error,
                        revision_before,
                        &requested_scene,
                        &requested["sources"],
                        &options,
                    )
                    .await;
                drop(ending);
                drop(hold);
                return TransactionOutcome { committed, intent };
            }
        };
        let revision = status.get("sceneRevision").and_then(Value::as_u64);
        let committed_layout = get(status.get("compositorStatus"), "sceneLayout")
            .filter(|layout| layout.is_object())
            .map_or(layout, |answer| {
                self.lock().layout_with_own_ids(answer.clone())
            });
        let follow = {
            let mut config = requested.clone();
            config["sources"] = sources.clone();
            config["layout"] = committed_layout.clone();
            config["video"] = video;
            let mut scene = studio_scene_params(
                &CaptureConfigView::from_loaded(&config).config,
                &studio,
                &devices,
                false,
                &protected,
            );
            scene.background = get(status.get("scene"), "background")
                .and_then(|background| serde_json::from_value(background.clone()).ok());
            Arc::new(LayoutCommit {
                revision: revision.unwrap_or(0),
                scene,
            })
        };
        let committed = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            let committed = Committed {
                revision: revision.unwrap_or(0),
                scene: status.get("scene").cloned().unwrap_or(Value::Null),
                layout: committed_layout,
                capture_patch: options.capture_patch.clone(),
                sources,
                sources_before: requested["sources"].clone(),
                follow: Some(follow),
                scene_app: match &options.scene_app {
                    Some(app) => app.clone(),
                    None => inner.scenes.switch.working_app.clone(),
                },
                saved_id: match &options.saved_scene_id {
                    Some(id) => id.clone(),
                    None => inner.scenes.on_stream.clone(),
                },
                origin: options.origin.unwrap_or(inner.scenes.switch.origin),
                scene_switch: options.scene_switch,
            };
            // Intent freshness and commit freshness are apart: this commit
            // is remembered before its proof, so a newer switch that fails
            // reconciles to it.
            inner.remember_commit(committed.clone());
            inner.note_switch_phase(intent, SceneSwitchPatch::phase(SceneSwitchPhase::Drawing));
            // Dual-orientation (plan 231 D4): the vertical leg shows the 9:16
            // layout of the scene this commit puts or keeps on stream, over
            // the committed program, so a scene switch cuts both legs to the
            // same scene, each in its own layout. Always from what
            // committed. Idempotent on the backend.
            let leg = session_active
                && inner.queue_committed_leg(
                    &committed.sources,
                    &committed.layout,
                    committed.saved_id.as_deref(),
                    false,
                );
            (committed, leg)
        };
        drop(on_its_way);
        let (committed, leg) = committed;
        if leg {
            self.kick_vertical_leg();
        }
        self.publish();
        // The receipt answers now; the proof and the Studio's state follow.
        // The settle task owns the transaction's end from here.
        let studio = self.clone();
        tokio::spawn(async move {
            studio
                .settle_commit(intent, committed, revision, session_active, generation)
                .await;
            drop(ending);
            drop(hold);
        });
        TransactionOutcome {
            committed: true,
            intent,
        }
    }

    /// After the receipt: the proof, then the commit applied while it is
    /// the latest switch (proven or not: the backend's commit is the
    /// truth), then what a missed proof says. The transaction's `finally`
    /// is the caller's [`TransactionEnd`].
    async fn settle_commit(
        self: &Arc<Self>,
        intent: u64,
        committed: Committed,
        revision: Option<u64>,
        session_active: bool,
        generation: u64,
    ) {
        let proof = self.prove_commit(intent, revision, session_active).await;
        let latest = self.lock().scenes.switch.intent_id;
        let disposition =
            layout_transaction_proof_disposition(latest, intent, matches!(proof, Ok(true)));
        if disposition != ProofDisposition::IgnoreStale {
            let (sources, layout, saved_id) = (
                committed.sources.clone(),
                committed.layout.clone(),
                committed.saved_id.clone(),
            );
            self.apply_transaction_state(committed).await;
            // A Vertical stream edit made while this commit waited for its
            // proof went out for the scene on stream before it; derived once
            // more for this commit's scene, if the leg did not end on it.
            if session_active
                && self
                    .lock()
                    .queue_committed_leg(&sources, &layout, saved_id.as_deref(), true)
            {
                self.kick_vertical_leg();
            }
            if disposition == ProofDisposition::ApplyUnproven {
                self.say_unproven(proof.err(), revision.unwrap_or(0), generation);
            }
        }
    }

    /// A latest switch whose request failed: the backend's truth (or the
    /// last commit) is applied, and only a request whose scene the backend
    /// shows counts as committed. Anything else says the switch failed; a
    /// switch a newer one took over says nothing.
    async fn reconcile_failed_transaction(
        self: &Arc<Self>,
        intent: u64,
        error: &RpcError,
        revision_before: Option<u64>,
        requested_scene: &Value,
        sources_before: &Value,
        options: &TransactionOptions,
    ) -> bool {
        if self.lock().scenes.switch.intent_id != intent {
            return false;
        }
        let truth = self.read_backend_truth().await;
        let backend_scene = truth
            .as_ref()
            .map(|truth| backend_transaction_scene(&truth.layout, &truth.scene));
        let disposition = layout_transaction_failure_disposition(
            Some(&error.code),
            revision_before,
            requested_scene,
            truth
                .as_ref()
                .zip(backend_scene.as_ref())
                .map(|(truth, scene)| (truth.revision, scene)),
        );
        let applied = disposition == FailureDisposition::RequestedSceneApplied;
        let reconciliation = {
            let inner = self.lock();
            // The request's own choices go with a truth that is its scene.
            let truth = truth.map(|truth| {
                if !applied {
                    return truth;
                }
                let switch = &inner.scenes.switch;
                Committed {
                    capture_patch: options.capture_patch.clone(),
                    sources: options
                        .sources_override
                        .clone()
                        .unwrap_or_else(|| inner.capture.config["sources"].clone()),
                    sources_before: sources_before.clone(),
                    scene_app: match &options.scene_app {
                        Some(app) => app.clone(),
                        None => switch.working_app.clone(),
                    },
                    saved_id: match &options.saved_scene_id {
                        Some(id) => id.clone(),
                        None => inner.scenes.on_stream.clone(),
                    },
                    origin: options.origin.unwrap_or(switch.origin),
                    scene_switch: options.scene_switch,
                    ..truth
                }
            });
            layout_transaction_failure_reconciliation(
                inner.scenes.switch.intent_id,
                intent,
                truth,
                inner.scenes.switch.last_commit.clone(),
            )
        };
        match reconciliation {
            Some((source, snapshot)) => {
                self.config.logger.warn(format!(
                    "[scenes] the failed switch reconciled to {source:?} at revision {}",
                    snapshot.revision
                ));
                self.lock().remember_commit(snapshot.clone());
                self.apply_transaction_state(snapshot).await;
                if !applied {
                    self.report_switch_error(error);
                }
                applied
            }
            None => {
                if self.lock().scenes.switch.intent_id == intent {
                    self.report_switch_error(error);
                }
                false
            }
        }
    }

    /// `readLayoutTransactionBackendTruth`: `scene.get` (a barrier for
    /// accepted overlapping commands), `compositor.status`, then `scene.get`
    /// again, which must show the same scene. The scene on stream stays
    /// (D2); a look that is not the working one is no edit of it.
    async fn read_backend_truth(&self) -> Option<Committed> {
        let before = self
            .backend
            .scene_request(SCENE_GET_METHOD, Value::Null)
            .await
            .ok()?;
        let compositor = self
            .backend
            .scene_request(COMPOSITOR_STATUS_METHOD, Value::Null)
            .await
            .ok()?;
        let after = self
            .backend
            .scene_request(SCENE_GET_METHOD, Value::Null)
            .await
            .ok()?;
        let revision = compositor.get("sceneRevision").and_then(Value::as_u64)?;
        let layout = compositor
            .get("sceneLayout")
            .filter(|layout| truthy(Some(layout)))?
            .clone();
        if !layout_transaction_backend_snapshot_is_stable(
            &before,
            string(compositor.get("sceneId")),
            &after,
        ) {
            return None;
        }
        let inner = self.lock();
        let layout = inner.layout_with_own_ids(layout);
        let mut after = after;
        crate::cameras::ids::name_scene_json(&mut after, inner.own_camera_id());
        let switch = &inner.scenes.switch;
        // Plan 212 S2: a packaged build never adopts a test-pattern source.
        let scene_sources = after
            .get("sources")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let settings = &inner.capture.config["sources"];
        let mut sources = layout_transaction_sources_from_scene(
            settings,
            &scene_sources,
            !cfg!(debug_assertions),
        );
        // The scene follows an Off a moment later: one it still shows is
        // never switched back on in the settings (W128).
        for (kind, off) in [
            (SourceKind::Capture, "captureOff"),
            (SourceKind::Camera, "cameraOff"),
        ] {
            if settings[off] == Value::Bool(true) {
                sources = merge_source_kind(&sources, settings, kind);
            }
        }
        let mut with_app = sources.clone();
        if let (Value::Object(map), Some(app)) = (&mut with_app, &switch.working_app) {
            map.insert("app".into(), app.clone());
        }
        let visual = normalize_scene_visual(&json!({
            "layout": layout,
            "sources": visual_sources(&with_app),
            "background": snapshot_background(after.get("background")),
        }))
        .ok()?;
        let confirmed = switch
            .confirmed_visual
            .clone()
            .or_else(|| inner.working_visual());
        let matches_working =
            confirmed.is_some_and(|confirmed| same_scene_visual(&visual, &confirmed));
        Some(Committed {
            revision,
            scene: after,
            layout,
            capture_patch: None,
            sources,
            sources_before: inner.capture.config["sources"].clone(),
            follow: None,
            scene_app: if matches_working {
                switch.working_app.clone()
            } else {
                None
            },
            saved_id: inner.scenes.on_stream.clone(),
            origin: if matches_working {
                switch.origin
            } else {
                Origin::Saved
            },
            scene_switch: !matches_working,
        })
    }

    /// The transaction's `finally`: the proof wait ends (a start held for it
    /// runs now), and the pending state goes once it is the latest.
    fn end_transaction(&self, intent: u64) {
        {
            let mut guard = self.lock();
            let inner = &mut *guard;
            let switch = &mut inner.scenes.switch;
            let proven = switch.awaiting_proof == Some(intent);
            if proven {
                switch.awaiting_proof = None;
                switch.signals.tick();
            }
            let latest = switch.intent_id == intent;
            if latest {
                switch.pending_layout = None;
                switch.progress = None;
                switch.pending_id = None;
                switch.transaction_pending = false;
            }
            // S1.6a part 6c (#1640): the ring held its start for this
            // transaction; it passes again, with the scene it left.
            if proven {
                let commands = inner.clips.ring.layout_transaction_ended();
                if inner.queue_clips(commands) {
                    self.settings_retry.notify_one();
                }
            }
            if !latest {
                return;
            }
        }
        self.publish();
    }

    /// `rememberLayoutCommit`: a session's output shows the revision
    /// (`waitForLiveLayoutProof`), then the preview presents it when it can
    /// (`waitForNativePreviewSurfaceSceneRevision`). `Ok(false)` when a newer
    /// switch took over meanwhile; a miss says which proof missed.
    async fn prove_commit(
        &self,
        intent: u64,
        revision: Option<u64>,
        session_active: bool,
    ) -> Result<bool, ProofMiss> {
        let latest = |studio: &Self| studio.lock().scenes.switch.intent_id == intent;
        let Some(revision) = revision else {
            return Ok(latest(self));
        };
        let presentation = self.lock().scenes.switch.presentation.clone();
        let can_present = presentation
            .as_ref()
            .is_some_and(|probe| probe().can_present);
        if session_active && !self.wait_live_proof(revision).await {
            return Err(ProofMiss::Output);
        }
        if !latest(self) {
            return Ok(false);
        }
        if let Some(presentation) = presentation.filter(|_| can_present) {
            if self.lock().note_switch_phase(
                intent,
                SceneSwitchPatch::phase(SceneSwitchPhase::Presenting),
            ) {
                self.publish();
            }
            let deadline = Instant::now() + PREVIEW_PROOF_WAIT;
            loop {
                let now = presentation();
                if !now.can_present
                    || now
                        .presented_revision
                        .is_some_and(|shown| shown >= revision)
                {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(ProofMiss::Presentation);
                }
                tokio::time::sleep(PREVIEW_PROOF_EVERY).await;
            }
        }
        Ok(latest(self))
    }

    /// What a missed proof says once its commit is applied: a preview-only
    /// miss says the preview may be behind; a missed output proof is an
    /// error, unless the connection went away meanwhile (#1674: the status
    /// says so, and the reconnect reads the scene again).
    fn say_unproven(&self, miss: Option<ProofMiss>, revision: u64, generation: u64) {
        if layout_transaction_unproven_severity(miss) == UnprovenSeverity::PresentationWarning {
            self.config.logger.warn(format!(
                "[scenes] Layout committed at revision {revision}; native preview presentation proof was not observed."
            ));
            let id = self
                .lock()
                .scenes
                .switch
                .proof_notices
                .id(copy::PROOF_LAG_KEY, Instant::now());
            self.post(vec![NoticeCommand::Show(
                ToastRequest::info(copy::PROOF_LAG_TITLE)
                    .id(id)
                    .description(copy::PROOF_LAG_BODY)
                    .finish(),
            )]);
            return;
        }
        let gone = {
            let inner = self.lock();
            !matches!(inner.connection, Connection::Connected { .. })
                || inner.bootstrap_generation != generation
        };
        if gone {
            self.config.logger.warn(format!(
                "[scenes] Layout committed at revision {revision}, but preview proof was not observed before its engine connection closed."
            ));
            return;
        }
        self.config.logger.warn(format!(
            "[scenes] Layout committed at revision {revision}, but preview proof was not observed. The controls were reconciled to the backend commit."
        ));
        if let Some(command) = toast_user_error(
            Failure::Sentence {
                text: copy::CHECK_THE_PREVIEW,
                warning: false,
            },
            copy::CONFIRM_THE_SCENE_CHANGE,
            "layout-proof",
        ) {
            self.post(vec![command]);
        }
    }

    /// `waitForLiveLayoutProof`: the compositor drew the revision and the
    /// session's output is on it.
    async fn wait_live_proof(&self, revision: u64) -> bool {
        let deadline = Instant::now() + LIVE_PROOF_WAIT;
        loop {
            let (compositor, diagnostics) = tokio::join!(
                self.backend
                    .scene_request(COMPOSITOR_STATUS_METHOD, Value::Null),
                self.backend
                    .scene_request(DIAGNOSTICS_STATS_METHOD, Value::Null),
            );
            if let (Ok(compositor), Ok(diagnostics)) = (compositor, diagnostics) {
                let drawn = compositor.get("sceneRevision").and_then(Value::as_u64)
                    == Some(revision)
                    && compositor.get("frameSceneRevision").and_then(Value::as_u64)
                        == Some(revision);
                let live = diagnostics
                    .get("activeSceneRevision")
                    .and_then(Value::as_u64)
                    .is_some_and(|active| active >= revision);
                if drawn && live {
                    return true;
                }
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(LIVE_PROOF_EVERY).await;
        }
    }

    /// `applyLayoutTransactionState` (plan 231): the scene, the working
    /// background and origin, the scene on stream (the committed one, else
    /// the one on; a scene the library lost is replaced and put on again,
    /// D16), the capture config (the canvas patch, the sources, each
    /// orientation's last layout, the layout, and the framing every commit
    /// that is not a switch remembers), the working app, then
    /// `persistWorkingVisual` (and D11's autosave).
    async fn apply_transaction_state(self: &Arc<Self>, committed: Committed) {
        let restore = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            if let Ok(scene) =
                serde_json::from_value::<videorc_protocol::Scene>(committed.scene.clone())
            {
                inner.land_scene(scene);
            }
            let background = committed
                .scene
                .get("background")
                .filter(|background| background.is_object())
                .cloned();
            inner.scenes.switch.working_background = background.clone();
            inner.sync_background_registry_for_commit(background.as_ref());
            inner.scenes.switch.origin = committed.origin;
            // A scene going on stream is not an edit of it (D3): its commit
            // saves nothing, even when it was already on.
            if committed.scene_switch {
                inner.scenes.switch.persisted = Persisted::default();
            }
            // A scene is always on stream (D2): a commit that names none
            // keeps it. A scene the library no longer has is never named on
            // stream (D16): the one on stays (the first one, if that went
            // too) and goes on again.
            let current_id = inner.scenes.on_stream.clone();
            let named = committed.saved_id.clone().or(current_id.clone());
            let gone = named
                .as_deref()
                .is_some_and(|id| inner.stored_scene(id).is_none());
            let saved_id = if gone {
                current_id
                    .as_deref()
                    .and_then(|id| inner.stored_scene(id))
                    .or_else(|| {
                        inner
                            .scenes
                            .state
                            .as_ref()
                            .and_then(|state| state.library.scenes.first().cloned())
                    })
                    .map(|scene| scene.id)
            } else {
                named.clone()
            };
            if let Some(id) = &saved_id {
                inner.set_scene_on_stream(id);
            }
            let restore = saved_id.clone().filter(|_| gone);
            if let Some(id) = &restore {
                self.config.logger.warn(format!(
                    "[scenes] committed scene {} is gone; putting {id} back on",
                    named.as_deref().unwrap_or_default()
                ));
            }
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let current = inner.capture.config.clone();
            let mut next = current.clone();
            let to = layout_preset(&committed.layout).to_string();
            let patch = committed.capture_patch.clone().or_else(|| {
                vertical_orientation_video_patch(
                    layout_preset(&current["layout"]),
                    &to,
                    &current["video"],
                    &current["verticalRestoreVideo"],
                )
            });
            if let Some((video, restore_video)) = patch {
                next["video"] = video;
                next["verticalRestoreVideo"] = restore_video;
            }
            // A cut the backend made before this commit is not a pick: the
            // commit named the camera after it. A cut made later stays, also
            // when it went to the camera the settings named already.
            let cut = inner
                .scenes
                .switch
                .last_cut
                .take()
                .filter(|cut| inner.shows_camera(&cut.camera));
            let (undone, cut) = match cut {
                Some(cut) if cut.revision <= committed.revision => (true, None),
                cut => (false, cut),
            };
            let now = if undone {
                merge_source_kind(
                    &current["sources"],
                    &committed.sources_before,
                    SourceKind::Camera,
                )
            } else {
                current["sources"].clone()
            };
            let (mut sources, capture_picked) =
                sources_with_newer_picks(&committed.sources, &committed.sources_before, &now);
            if let (Some(cut), Value::Object(sources)) = (&cut, &mut sources) {
                name_camera(sources, &cut.camera);
            }
            inner.scenes.switch.last_cut = cut;
            next["sources"] = sources;
            let (memory_key, memory_value) = layout_preset_memory_patch(&to);
            next[memory_key] = memory_value;
            next["layout"] = committed.layout.clone();
            // A scene going on stream brings its own framing; an edit is
            // remembered.
            if !committed.scene_switch {
                next["layoutFramingMemory"] =
                    remember_layout_framing(&current["layoutFramingMemory"], &committed.layout);
            }
            // A screen picked meanwhile let the working app go (D2).
            if !capture_picked {
                inner.scenes.switch.working_app = committed.scene_app.clone();
            }
            let stored = capture_config::stored_capture_config(&next);
            let write = SettingWrite::Put {
                key: keys::CAPTURE_CONFIG.to_string(),
                value: stored.clone(),
            };
            match inner.stage_writes(&[write], &self.config.logger) {
                Ok(()) => inner.capture.set(next.clone(), Some(stored)),
                Err(error) => {
                    self.config.logger.warn(format!(
                        "[scenes] the committed capture config was not saved: {}",
                        error.message
                    ));
                    inner.capture.replace_config(next.clone());
                }
            }
            inner.persist_working_visual(
                &next["layout"],
                &next["sources"],
                background.as_ref(),
                saved_id.as_deref(),
                &(self.config.clock)(),
                &self.config.logger,
                "transaction committed",
            );
            let armed = capture_config::simulcast_armed(&inner.capture.config);
            inner.note_second_camera(armed);
            restore
        };
        self.publish();
        let _ = self.flush_settings().await;
        // Plan 258 D4: the camera or the scene on stream may have changed.
        self.settle_camera_background_migration().await;
        if let Some(id) = restore {
            self.spawn_restore(id);
        }
    }

    /// `queueMicrotask(() => applySavedSceneResult(restore))`: the scene on
    /// stream goes on again, so the stream shows a scene the list has.
    fn spawn_restore(self: &Arc<Self>, id: String) {
        let studio = self.clone();
        let restore: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
            Box::pin(async move {
                studio
                    .apply_saved_scene(&id, None, ApplyOptions::default())
                    .await;
            });
        tokio::spawn(restore);
    }

    /// `requestCameraPresetTransaction` (plan 231): choosing a layout sets
    /// the layout of the scene on stream (it stays on). A preset of the
    /// other orientation starts from the scene's own layout there; the
    /// orientation toggle takes that layout as it is. Choosing a preset
    /// leaves Freeform; each layout's framing comes back with it. A scene
    /// whose sources are gone is refused with what's missing; off air, a
    /// vertical layout flips the canvas. A layout that starts drawing a
    /// screen shows the scene's own (D18), and a scene that shows none is
    /// refused (D19).
    pub async fn request_camera_preset_transaction(
        self: &Arc<Self>,
        patch: Map<String, Value>,
        options: PresetOptions,
    ) -> bool {
        if self.refuse_fixed_picture() {
            return false;
        }
        let (current, devices, session_active, scene, working) = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let scene = inner
                .scenes
                .on_stream
                .clone()
                .and_then(|id| inner.stored_scene(&id));
            (
                inner.capture.config.clone(),
                inner.sources.devices.devices.clone(),
                inner.session.is_active(),
                scene,
                inner.working_shows(),
            )
        };
        let current_layout = &current["layout"];
        let patch_preset = string(patch.get("layoutPreset")).map(str::to_string);
        let target_orientation = Orientation::of_preset(
            patch_preset
                .as_deref()
                .unwrap_or_else(|| layout_preset(current_layout)),
        );
        let own = scene
            .as_ref()
            .filter(|_| target_orientation != Orientation::of_layout(current_layout))
            .map(|scene| scene.layout(target_orientation).clone());
        let keeps_own = own.is_some() && options.to_orientation;
        let base = own.clone().unwrap_or_else(|| current_layout.clone());
        let next_preset = if keeps_own {
            layout_preset(&base).to_string()
        } else {
            patch_preset
                .clone()
                .unwrap_or_else(|| layout_preset(&base).to_string())
        };
        // Choosing a preset leaves Freeform (unless the patch says
        // otherwise); its overrides go.
        let leaves_arrangement = patch_preset.is_some() && !patch.contains_key("arrangementMode");
        let next_layout = if keeps_own {
            base.clone()
        } else {
            let mut layout = base.as_object().cloned().unwrap_or_default();
            layout.extend(recalled_layout_framing(
                &current["layoutFramingMemory"],
                layout_preset(&base),
                &next_preset,
            ));
            if leaves_arrangement {
                layout.insert("arrangementMode".into(), json!("preset"));
                layout.insert("sourceTransformOverrides".into(), json!({}));
            }
            layout.extend(patch.clone());
            layout.insert("cameraTransformMode".into(), json!("preset"));
            layout.insert("cameraTransform".into(), Value::Null);
            Value::Object(layout)
        };
        if patch_preset.is_some() {
            let checked = if keeps_own {
                base.clone()
            } else {
                let mut layout = base.clone();
                if let Value::Object(map) = &mut layout {
                    map.insert("layoutPreset".into(), json!(next_preset));
                    map.insert("arrangementMode".into(), json!("preset"));
                }
                layout
            };
            let issues = scene_source_problems(
                &json!({
                    "layout": checked,
                    "sources": using_visual_sources(&current["sources"]),
                    "background": null,
                }),
                &devices,
            );
            if !issues.is_empty() {
                self.post(vec![warning(
                    issues.join(" "),
                    copy::SOURCE_UNAVAILABLE_ID,
                    None,
                )]);
                return false;
            }
        }
        // The vertical ⇄ canvas coupling, off air only.
        let coupling = (!session_active)
            .then(|| {
                vertical_orientation_video_patch(
                    layout_preset(current_layout),
                    &next_preset,
                    &current["video"],
                    &current["verticalRestoreVideo"],
                )
            })
            .flatten();
        // D18, D19: a layout that starts drawing a screen shows the scene's
        // own, never a capture an earlier scene left running under it.
        if let Some(scene) = &scene
            && layout_shows_screen(&next_layout)
            && !scene_draws_screen(scene, current_layout, simulcast_armed(&current))
        {
            if scene.shows == SceneShows::None {
                self.post(vec![warning(
                    no_screen_layout_reason(&scene.name),
                    copy::NO_SCREEN_ID,
                    None,
                )]);
                return false;
            }
            if scene_capture_is_borrowed(scene, &working) && options.background_override.is_none() {
                if leaves_arrangement {
                    self.note_layout_leaving_freeform(current_layout);
                }
                return self
                    .apply_saved_scene(
                        &scene.id,
                        None,
                        ApplyOptions {
                            layout: Some(next_layout),
                            ..ApplyOptions::default()
                        },
                    )
                    .await
                    .ok;
            }
        }
        if leaves_arrangement {
            self.note_layout_leaving_freeform(current_layout);
        }
        self.request_layout_transaction(
            next_layout,
            TransactionOptions {
                video_override: coupling.as_ref().map(|(video, _)| video.clone()),
                capture_patch: coupling,
                background_override: options.background_override,
                ..TransactionOptions::default()
            },
        )
        .await
    }

    /// `applyCameraPreset(patch, {toOrientation})`: a card, a key, a deck.
    pub async fn apply_camera_preset(
        self: &Arc<Self>,
        patch: Map<String, Value>,
        to_orientation: bool,
    ) -> bool {
        self.request_camera_preset_transaction(
            patch,
            PresetOptions {
                to_orientation,
                ..PresetOptions::default()
            },
        )
        .await
    }

    /// `applyCameraBackground` (plan 258 S5): the camera's background is a
    /// per-camera setting (D3), like the look. It is stored under the camera
    /// that renders, and an explicit pick settles the D4 migration, so a run
    /// still to come can't replace it with a scene's key. The commit right
    /// after carries it to the live camera's stage (`cameraOutputLayout`),
    /// without the pending mark; the stage itself confirms, so no toast.
    /// False with no camera, a background that isn't one, or a refused
    /// commit (the next commit carries it).
    pub async fn apply_camera_background(self: &Arc<Self>, background: &Value) -> bool {
        self.apply_background_of(None, background).await
    }

    /// The background of one camera of the scene on stream: the main one
    /// (`None`) or another by its id (plan 279 M5). The ready list carries it
    /// to the camera itself, before the scene goes out again.
    pub async fn apply_background_of(
        self: &Arc<Self>,
        camera_id: Option<&str>,
        background: &Value,
    ) -> bool {
        if camera_id.is_some() {
            self.wait_for_layout_proof().await;
        }
        // After the wait: a recording may have begun in it.
        if self.refuse_fixed_picture() {
            return false;
        }
        let layout = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let main = string(inner.capture.config["sources"].get("cameraId"))
                .filter(|id| !id.is_empty())
                .map(str::to_string);
            let Some(camera) = camera_id.map(str::to_string).or_else(|| main.clone()) else {
                return false;
            };
            let main_name = main.as_deref().and_then(|id| inner.saved_camera_name(id));
            let camera_name = inner.saved_camera_name(&camera);
            let mut settings = StudioSettings::load(inner.settings.get(keys::SETTINGS));
            let Some(backgrounds) = super::camera_background::save_camera_background(
                settings.get("cameraBackgrounds"),
                &inner.sources.devices.devices,
                &camera,
                camera_name.as_deref(),
                background,
            ) else {
                return false;
            };
            settings.set("cameraBackgrounds", backgrounds);
            settings.set("cameraBackgroundMigration", json!(1));
            let write = SettingWrite::Put {
                key: keys::SETTINGS.to_string(),
                value: settings.stored(),
            };
            if let Err(error) = inner.stage_writes(&[write], &self.config.logger) {
                self.config.logger.warn(format!(
                    "[scenes] the camera's background was not saved: {}",
                    error.message
                ));
                return false;
            }
            super::camera_background::camera_output_layout(
                &inner.capture.config["layout"],
                main.as_deref(),
                main_name.as_deref(),
                crate::cameras::close_up::is_chosen(&inner.capture.config["sources"]),
                &settings,
                &inner.sources.devices.devices,
            )
        };
        self.publish();
        let _ = self.flush_settings().await;
        let quiet = TransactionOptions {
            quiet: true,
            ..TransactionOptions::default()
        };
        // The ready list is nothing with one camera.
        let Some(camera_id) = camera_id else {
            // The main camera's background is in the layout, which waits for
            // nothing. The list has it too: a cut away from the camera must
            // find the background it has now.
            let committed = self.request_layout_transaction(layout, quiet).await;
            let _ = self.send_ready_cameras().await;
            return committed;
        };
        // Another camera's goes out in that list alone.
        let told = self.send_ready_cameras().await.is_ok();
        // Read again: the layout may have changed while the list was tried.
        self.wait_for_layout_proof().await;
        let layout = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            inner.capture.config["layout"].clone()
        };
        let committed = self.request_layout_transaction(layout, quiet).await;
        if !told {
            self.say_background_not_changed(camera_id, background);
        }
        told && committed
    }

    /// Plan 258 D4 (`migratedSettings` in use-studio.tsx): until it settles,
    /// the scenes' green or blue screen moves to the selected camera. A key
    /// waits for a camera rather than being lost. Runs when the camera or
    /// the scenes change; nothing is written once it has settled.
    pub async fn settle_camera_background_migration(&self) -> bool {
        let staged = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            let settings = StudioSettings::load(inner.settings.get(keys::SETTINGS));
            if settings.camera_background_migrated() {
                return false;
            }
            let Some(state) = &inner.scenes.state else {
                return false;
            };
            let scenes: Vec<super::camera_background_migration::MigrationScene> =
                state.library.scenes.iter().map(Into::into).collect();
            let camera =
                string(inner.capture.config["sources"].get("cameraId")).filter(|id| !id.is_empty());
            let camera_name = string(inner.capture.config["sources"].get("cameraName"))
                .filter(|name| !name.is_empty());
            let Some(next) = super::camera_background_migration::migrated_settings(
                &settings,
                camera,
                camera_name,
                &inner.sources.devices.devices,
                &scenes,
                inner.scenes.on_stream.as_deref(),
            ) else {
                return false;
            };
            let write = SettingWrite::Put {
                key: keys::SETTINGS.to_string(),
                value: next.stored(),
            };
            inner.stage_writes(&[write], &self.config.logger).is_ok()
        };
        if staged {
            self.publish();
            let _ = self.flush_settings().await;
        }
        staged
    }

    /// The look on stream now as a scene visual (`workingVisual`), for the
    /// smokes' `studio-scene-save`.
    pub fn working_scene_visual(&self) -> Option<Value> {
        self.lock().working_visual()
    }

    /// `applyCameraPreset({layoutPreset})`.
    pub async fn apply_layout_preset(self: &Arc<Self>, preset: &str) -> bool {
        let mut patch = Map::new();
        patch.insert("layoutPreset".into(), json!(preset));
        self.apply_camera_preset(patch, false).await
    }

    /// The 16:9 / 9:16 toggle (`switchMode` in `scene-presets.tsx`): the
    /// scene on stream goes on in its own layout for that orientation
    /// (`ORIENTATION_DEFAULT_PRESET` only names it, and is the layout when
    /// there is no scene on stream).
    pub async fn switch_orientation(self: &Arc<Self>, vertical: bool) -> bool {
        let mode = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            inner.scene_orientation()
        };
        if (mode == Orientation::Vertical) == vertical {
            return true;
        }
        let mut patch = Map::new();
        patch.insert(
            "layoutPreset".into(),
            json!(orientation_default_preset(vertical)),
        );
        self.apply_camera_preset(patch, true).await
    }

    /// `switchToSceneWithLayout` (D14): a remote that names a layout
    /// switches to the first scene with that layout in the studio's
    /// orientation (with a remote's screen), or is refused.
    pub async fn switch_to_scene_with_layout(
        self: &Arc<Self>,
        preset: &str,
        shows: Option<SceneShows>,
    ) -> ApplyResult {
        let (target, orientation) = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let orientation = inner.scene_orientation();
            let target = inner.scenes.state.as_ref().and_then(|state| {
                first_scene_with_layout(&state.library.scenes, orientation, preset)
                    .map(|scene| scene.id.clone())
            });
            (target, orientation)
        };
        match target {
            Some(id) => {
                self.apply_saved_scene(
                    &id,
                    None,
                    ApplyOptions {
                        shows,
                        ..ApplyOptions::default()
                    },
                )
                .await
            }
            None => {
                let label =
                    layout_preset_label(preset, Orientation::of_preset(preset) != orientation);
                ApplyResult {
                    message: Some(format!("No scene uses {label}")),
                    ..ApplyResult::default()
                }
            }
        }
    }

    /// `applySavedScene(id, repaired)`.
    pub async fn apply_saved_scene_by_id(self: &Arc<Self>, id: &str) -> bool {
        self.apply_saved_scene(id, None, ApplyOptions::default())
            .await
            .ok
    }

    /// `applySavedSceneResult(id, repaired, options)` (plan 231): the stored
    /// scene, with what this switch brings (a remote's screen, a layout
    /// chosen on it), goes on stream in the studio's orientation with the
    /// shared camera (D9: only `repaired` sources may carry a camera, and
    /// then it becomes the camera). A scene no leg draws a screen for keeps
    /// the running capture and its app (D18) and needs no window of its own
    /// app; otherwise an app scene's window is found first (from the held
    /// list, else the resolver; one more try over the backend while the
    /// pick is still the latest). The commit is strict. Idle, the scene's
    /// microphone rides in its sources; once on, System audio follows it.
    pub async fn apply_saved_scene(
        self: &Arc<Self>,
        id: &str,
        repaired: Option<Value>,
        options: ApplyOptions,
    ) -> ApplyResult {
        let refused = if options.origin_follow {
            self.refuse_fixed_picture_to_follow()
        } else {
            self.refuse_fixed_picture()
        };
        if refused {
            return ApplyResult::fixed_picture();
        }
        let Some((stored, config, camera_sources)) = ({
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            inner.stored_scene(id).map(|scene| {
                let camera_sources = inner.sources_with_scene_camera(&scene);
                (scene, inner.capture.config.clone(), camera_sources)
            })
        }) else {
            return ApplyResult::failed();
        };
        let orientation =
            Orientation::of_layout(options.layout.as_ref().unwrap_or(&config["layout"]));
        let mut target = stored.clone();
        if let Some(shows) = &options.shows {
            target.shows = shows.clone();
        }
        if let Some(layout) = &options.layout {
            target.set_layout(orientation, layout.clone());
        }
        let saved = saved_scene_view(&target, orientation, &camera_sources);
        // Plan 210 S10: the follower hears every apply that is not its own.
        if !options.origin_follow {
            let _ = self
                .lock()
                .scenes
                .switch
                .signals
                .manual
                .send(id.to_string());
        }
        let generation = {
            let mut inner = self.lock();
            inner.scenes.switch.resolve_generation += 1;
            inner.scenes.switch.resolve_generation
        };
        // D16: the scene can't be deleted under its switch.
        let _going_on = self.hold_going_on(id);
        let superseded = |studio: &Self, intent_before: u64| {
            let inner = studio.lock();
            generation != inner.scenes.switch.resolve_generation
                || intent_before != inner.scenes.switch.intent_id
        };
        let mut intent_before = self.lock().scenes.switch.intent_id;
        let vertical_leg = simulcast_armed(&config);
        let keeps_capture = repaired.is_none()
            && scene_keeps_capture(Some(&target), &saved.visual["layout"], vertical_leg);
        let mut visual = Value::Null;
        let mut microphone = None;
        let mut applied = false;
        let mut last_intent = intent_before;
        for attempt in 0..2u32 {
            let devices = self.lock().sources.devices.devices.clone();
            let Ok(base) = normalize_scene_visual(repaired.as_ref().unwrap_or(&saved.visual))
            else {
                return ApplyResult::failed();
            };
            visual = with_scene_display(&base, &devices);
            let hint = self.lock().scenes.switch.window_hints.get(id).cloned();
            if let (Some(hint), Some(Value::Object(sources))) = (hint, visual.get_mut("sources"))
                && sources.get("app").is_some_and(Value::is_object)
                && !truthy(sources.get("windowId"))
            {
                sources.insert("windowId".into(), json!(hint));
            }
            if !keeps_capture {
                let fallback = self.lock().scenes.apps.get(id).map(str::to_string);
                let resolution = self
                    .resolve_scene_window_for_apply(
                        &visual,
                        &devices,
                        fallback.as_deref(),
                        options.prefer_window.as_deref(),
                        attempt > 0,
                    )
                    .await;
                if superseded(self, intent_before) {
                    return ApplyResult::superseded();
                }
                match resolution {
                    Err(error) => {
                        self.report_switch_error(&error);
                        return ApplyResult::failed();
                    }
                    Ok(SceneWindowResolution::Blocked(failure)) => {
                        self.lock()
                            .scenes
                            .resolved
                            .insert(id.to_string(), SceneAppState::Failed(failure));
                        self.publish();
                        let message = scene_window_refusal(&visual, failure);
                        self.post(vec![warning(
                            message.clone(),
                            copy::APP_UNAVAILABLE_ID,
                            None,
                        )]);
                        return ApplyResult {
                            message: Some(message),
                            ..ApplyResult::default()
                        };
                    }
                    Ok(SceneWindowResolution::Ready(sources)) => {
                        let has_app = get(Some(&sources), "app").is_some_and(Value::is_object);
                        visual["sources"] = sources;
                        if has_app {
                            self.lock()
                                .scenes
                                .resolved
                                .insert(id.to_string(), SceneAppState::Ready);
                        }
                    }
                    Ok(_) => {}
                }
            } else if superseded(self, intent_before) {
                return ApplyResult::superseded();
            }
            let (current, live, active, working_app) = {
                let mut guard = self.lock();
                let inner = &mut *guard;
                inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
                (
                    inner.capture.config.clone(),
                    inner.session.is_active()
                        && !super::session_is_replay_only(inner.session.status()),
                    inner.session.is_active(),
                    inner.scenes.switch.working_app.clone(),
                )
            };
            // Idle, the scene's microphone rides in its sources and the
            // commit makes it the pick.
            microphone = saved
                .audio
                .as_ref()
                .and_then(|audio| scene_microphone(audio, &devices));
            let coupling = (!active)
                .then(|| {
                    vertical_orientation_video_patch(
                        layout_preset(&current["layout"]),
                        layout_preset(&visual["layout"]),
                        &current["video"],
                        &current["verticalRestoreVideo"],
                    )
                })
                .flatten();
            let mut sources = current["sources"].as_object().cloned().unwrap_or_default();
            if !keeps_capture {
                apply_capture_sources(&mut sources, &visual["sources"]);
            }
            if repaired.is_some() {
                apply_camera_sources(&mut sources, &visual["sources"]);
            } else {
                // Plan 279: the camera this scene remembers. Read here, not
                // from before the window was found: a cut can land between.
                let own = self.lock().sources_with_scene_camera(&stored);
                if let Value::Object(own) = own {
                    sources.retain(|key, _| own.contains_key(key) || !is_camera_key(key));
                    sources.extend(own.into_iter().filter(|(key, _)| is_camera_key(key)));
                }
            }
            if !live && let Some(microphone) = &microphone {
                for (key, value) in [
                    ("microphoneId", microphone.microphone_id.as_ref()),
                    ("microphoneName", microphone.microphone_name.as_ref()),
                ] {
                    match value {
                        Some(value) => sources.insert(key.into(), json!(value)),
                        None => sources.remove(key),
                    };
                }
                sources.insert("microphoneOff".into(), json!(microphone.microphone_off));
            }
            let scene_app = if keeps_capture {
                working_app
            } else {
                get(visual.get("sources"), "app")
                    .filter(|app| app.is_object())
                    .cloned()
            };
            let hold = self.hold_going_on(id);
            let outcome = self
                .layout_transaction(
                    visual["layout"].clone(),
                    TransactionOptions {
                        scene_app: Some(scene_app.clone()),
                        sources_override: Some(without_scene_app(&Value::Object(sources))),
                        background_override: Some(resolve_saved_background(
                            visual.get("background"),
                        )),
                        saved_scene_id: Some(Some(id.to_string())),
                        origin: Some(Origin::Saved),
                        scene_switch: true,
                        strict_sources: true,
                        target_name: Some(saved.name.clone()),
                        video_override: coupling.as_ref().map(|(video, _)| video.clone()),
                        capture_patch: coupling,
                        ..TransactionOptions::default()
                    },
                    Some(hold),
                )
                .await;
            last_intent = outcome.intent;
            applied = outcome.committed;
            if applied {
                break;
            }
            // Asked while the recording started, and refused once its
            // answer said the picture is fixed: it stays refused.
            if self.picture_is_fixed() {
                return ApplyResult::fixed_picture();
            }
            let (latest_generation, latest_intent, devices) = {
                let inner = self.lock();
                (
                    inner.scenes.switch.resolve_generation,
                    inner.scenes.switch.intent_id,
                    inner.sources.devices.devices.clone(),
                )
            };
            // A source turned off on purpose refuses the same way twice.
            if !saved_scene_apply_retry_allowed(
                attempt,
                generation,
                latest_generation,
                outcome.intent,
                latest_intent,
            ) || matches!(
                judge_scene_sources(
                    &visual,
                    &devices,
                    get(visual.get("sources"), "app").filter(|app| app.is_object()),
                ),
                Judgement::Refused(_)
            ) {
                break;
            }
            intent_before = outcome.intent;
        }
        // A newer click took the switch over (#1275): not a failure.
        if !applied && self.lock().scenes.switch.intent_id != last_intent {
            return ApplyResult::superseded();
        }
        if applied {
            self.after_saved_scene_applied(id, &visual, orientation, &options, repaired.is_none())
                .await;
        }
        let Some(audio) = saved.audio.as_ref().filter(|_| applied) else {
            return ApplyResult::landed(applied);
        };
        let system_audio_now =
            self.lock().capture.config["audio"]["systemAudioEnabled"] == Value::Bool(true);
        if audio.system_audio_enabled != system_audio_now {
            let enabled = audio.system_audio_enabled;
            if let Err(error) = self
                .update_capture_config(|config| {
                    capture_config::set_path(
                        config,
                        &["audio", "systemAudioEnabled"],
                        Some(json!(enabled)),
                    );
                })
                .await
            {
                self.config.logger.warn(format!(
                    "[scenes] the scene's System audio was not saved: {}",
                    error.message
                ));
            }
        }
        if microphone.is_none() {
            if audio.microphone_id.is_some() {
                let name = audio
                    .microphone_name
                    .clone()
                    .unwrap_or_else(|| copy::MICROPHONE_MISSING_FALLBACK.to_string());
                self.post(vec![warning(
                    format!("{name} isn't available"),
                    copy::MICROPHONE_MISSING_ID,
                    Some(copy::MICROPHONE_MISSING_BODY),
                )]);
            }
            return ApplyResult::landed(true);
        }
        // A recording or livestream switches to the scene's microphone
        // through the session's source switch (S1.6b part 5a).
        if let Some(microphone) = microphone {
            self.switch_scene_microphone(microphone).await;
        }
        ApplyResult::landed(true)
    }

    /// After a saved scene went on: what it went on with is its own (D2,
    /// D11), its window is the next switch's hint, its display as listed
    /// now (unless repaired sources went on), and the app it went on with
    /// is remembered.
    async fn after_saved_scene_applied(
        &self,
        id: &str,
        visual: &Value,
        orientation: Orientation,
        options: &ApplyOptions,
        refresh: bool,
    ) {
        {
            let mut guard = self.lock();
            let inner = &mut *guard;
            let now = (self.config.clock)();
            if (options.shows.is_some() || options.layout.is_some())
                && let Some(mut latest) = inner.stored_scene(id)
            {
                if let Some(shows) = &options.shows {
                    latest.shows = shows.clone();
                }
                if let Some(layout) = &options.layout {
                    latest.set_layout(orientation, layout.clone());
                }
                latest.updated_at = now.clone();
                inner.replace_scene(&latest);
            }
            let sources = visual.get("sources").cloned().unwrap_or(Value::Null);
            let window = string(sources.get("windowId")).map(str::to_string);
            match window.filter(|_| truthy(sources.get("app"))) {
                Some(window) => {
                    inner
                        .scenes
                        .switch
                        .window_hints
                        .insert(id.to_string(), window);
                }
                None => {
                    inner.scenes.switch.window_hints.remove(id);
                }
            }
            let devices = inner.sources.devices.devices.clone();
            if refresh
                && let Some(next) = inner
                    .stored_scene(id)
                    .and_then(|scene| scene_display_refreshed(&scene, &devices))
            {
                inner.replace_scene(&next);
            }
            let listed = inner.listed_scenes();
            let remembered =
                remember_scene_window_app(&inner.scenes.apps, id, &sources, &devices, &listed);
            if remembered != inner.scenes.apps {
                // Best effort, as `localStorage.setItem` is.
                inner.stage_quietly(&[SettingWrite::Put {
                    key: keys::SCENE_WINDOW_APPS.to_string(),
                    value: Value::String(remembered.to_json_text()),
                }]);
                inner.remember_scene_apps();
            }
        }
        self.publish();
        let _ = self.flush_settings().await;
    }

    /// `resolveSceneWindowForApply`: an app scene's window from the held
    /// list when it names the remembered (or preferred) window, else the
    /// backend's resolver.
    async fn resolve_scene_window_for_apply(
        &self,
        visual: &Value,
        devices: &[videorc_protocol::Device],
        fallback: Option<&str>,
        prefer_window: Option<&str>,
        force_resolve: bool,
    ) -> Result<SceneWindowResolution, RpcError> {
        let initial = resolve_scene_window(visual, devices, fallback, None);
        let SceneWindowResolution::ResolveApp(bundle) = initial else {
            return Ok(initial);
        };
        let preferred = prefer_window
            .map(str::to_string)
            .or_else(|| string(get(visual.get("sources"), "windowId")).map(str::to_string));
        let held = (!force_resolve)
            .then(|| held_app_window(devices, &bundle, preferred.as_deref()))
            .flatten();
        let resolution = match held {
            Some(window) => AppWindowResolution::Found {
                window_id: window.id.clone(),
                title: window.window_title.clone().unwrap_or_default(),
            },
            None => {
                let mut params = json!({"bundleId": bundle});
                if let Some(preferred) = &preferred {
                    params["preferWindowId"] = json!(preferred);
                }
                let answer = self
                    .backend
                    .scene_request(RESOLVE_APP_WINDOW_METHOD, params)
                    .await?;
                AppWindowResolution::from_json(&answer).ok_or_else(|| {
                    RpcError::new(
                        RESOLVE_APP_WINDOW_METHOD,
                        crate::client::codes::INVALID_RESPONSE,
                        "The app window answer did not read.",
                    )
                })?
            }
        };
        Ok(resolved_for_apply(visual, devices, fallback, &resolution))
    }

    /// `deleteSavedScene` (D16): the last scene stays; a scene going on
    /// stream can't be deleted. Off air, deleting the scene on stream first
    /// switches to the scene before it (and gives up if that fails); while
    /// recording or live it can't be deleted. Its key goes with it.
    pub async fn delete_scene(self: &Arc<Self>, id: &str) -> bool {
        let (session_active, verdict) = {
            let inner = self.lock();
            let Some(state) = &inner.scenes.state else {
                return false;
            };
            let session_active = inner.session.is_active();
            let verdict = can_delete_scene(
                &state.library.scenes,
                id,
                inner.scenes.on_stream.as_deref().unwrap_or_default(),
                session_active,
                inner.scene_is_going_on(id),
            );
            (session_active, verdict)
        };
        let switch_to = match verdict {
            DeleteRule::Refused(reason) => {
                if let Some(reason) = reason {
                    self.post(vec![warning(reason, copy::DELETE_REFUSED_ID, None)]);
                }
                return false;
            }
            DeleteRule::Allowed { switch_to } => switch_to,
        };
        if let Some(switch_to) = switch_to
            && !self
                .apply_saved_scene(&switch_to, None, ApplyOptions::default())
                .await
                .ok
        {
            return false;
        }
        let removed = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            // The switch may have handed over to another meanwhile: never
            // delete a scene that is now going on.
            if inner.scene_is_going_on(id) {
                drop(guard);
                self.post(vec![warning(
                    GOING_ON_STREAM_REASON,
                    copy::DELETE_REFUSED_ID,
                    None,
                )]);
                return false;
            }
            let edit = inner
                .scenes
                .state
                .as_ref()
                .and_then(|state| state.remove(id, session_active).ok());
            let removed = edit.is_some_and(|library| inner.write_library(library, false));
            if removed {
                let mut settings = StudioSettings::load(inner.settings.get(keys::SETTINGS));
                let shortcuts = without_scene_shortcut(settings.get("globalShortcuts"), id);
                settings.set("globalShortcuts", shortcuts);
                let write = SettingWrite::Put {
                    key: keys::SETTINGS.to_string(),
                    value: settings.stored(),
                };
                if let Err(error) = inner.stage_writes(&[write], &self.config.logger) {
                    self.config.logger.warn(format!(
                        "[scenes] the deleted scene's key was not released: {}",
                        error.message
                    ));
                }
            }
            removed
        };
        self.publish();
        if removed {
            let _ = self.flush_settings().await;
        }
        removed
    }

    /// D2: a Screen pick changes the screen of the scene on stream
    /// (`switchSourceDeviceLive('capture', …)`'s scene half). It never
    /// leaves the scene, and a scene made for an app shows the picked
    /// screen from now on. Idle, the pick is the scene's screen at once
    /// (true when written). A recording or livestream confirms the switch
    /// first, and that commit saves it (D11,
    /// [`Studio::note_session_sources_confirmed`]): false here.
    pub async fn set_scene_on_stream_shows(&self, shows: SceneShows) -> bool {
        let now = (self.config.clock)();
        let wrote = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.scenes.switch.working_app = None;
            let owns_transport =
                inner.session.is_active() && !super::session_is_replay_only(inner.session.status());
            if owns_transport {
                false
            } else {
                let next = inner
                    .scenes
                    .on_stream
                    .clone()
                    .and_then(|id| inner.stored_scene(&id))
                    .and_then(|scene| scene_with_shows(&scene, shows, &now));
                next.is_some_and(|scene| inner.replace_scene(&scene))
            }
        };
        self.publish();
        if wrote {
            let _ = self.flush_settings().await;
        }
        wrote
    }

    /// The session confirmed a source switch (the live sources controller's
    /// `changed`): the capture config takes the confirmed sources (only the
    /// microphone while a scene switch waits for its proof, so the next
    /// screen is never saved into the scene being left), and a changed
    /// picture is persisted, which saves a picked screen into the scene on
    /// stream (D2, D11).
    pub async fn note_session_sources_confirmed(&self, confirmed: Value) {
        let changed = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let current = inner.capture.config.clone();
            let sources = super::live_sources::confirmed_sources_for_commit(
                &current["sources"],
                &confirmed,
                inner.scenes.switch.awaiting_proof.is_some(),
            );
            if sources == current["sources"] {
                false
            } else {
                let mut next = current.clone();
                next["sources"] = sources.clone();
                let stored = capture_config::stored_capture_config(&next);
                let write = SettingWrite::Put {
                    key: keys::CAPTURE_CONFIG.to_string(),
                    value: stored.clone(),
                };
                match inner.stage_writes(&[write], &self.config.logger) {
                    Ok(()) => inner.capture.set(next, Some(stored)),
                    Err(_) => inner.capture.replace_config(next),
                }
                if visual_sources(&sources) != visual_sources(&current["sources"]) {
                    let background = inner.scenes.switch.working_background.clone();
                    let on_stream = inner.scenes.on_stream.clone();
                    inner.persist_working_visual(
                        &current["layout"],
                        &sources,
                        background.as_ref(),
                        on_stream.as_deref(),
                        &(self.config.clock)(),
                        &self.config.logger,
                        "session sources confirmed",
                    );
                }
                true
            }
        };
        if changed {
            self.publish();
            let _ = self.flush_settings().await;
        }
    }

    /// The newest layout transaction's scene revision (0 before any): the
    /// preview feed adopts the scene a transaction committed instead of
    /// reloading it (`skipNextConfigSceneReloadRef`, plan 220 S3.1e).
    pub fn layout_commit_revision(&self) -> u64 {
        self.lock().scenes.switch.committed_revision()
    }

    /// `loadScene`'s `persistWorkingVisual`: the reload committed the
    /// capture config's scene (`layout` and `sources` as sent, the
    /// committed `background`), which is the confirmed working setup. A
    /// reload a key or switch overtook saves nothing: its old source is not
    /// a screen pick made in the new scene (D2, D11). True when persisted.
    pub async fn note_scene_reloaded(
        &self,
        mark: ReloadMark,
        layout: &Value,
        sources: &Value,
        background: Option<Value>,
    ) -> bool {
        {
            let mut guard = self.lock();
            let inner = &mut *guard;
            if inner.scenes.state.is_none()
                || inner.scenes.on_stream != mark.scene_id
                || inner.scenes.switch.intent_id != mark.intent
            {
                return false;
            }
            inner.persist_working_visual(
                layout,
                sources,
                background.as_ref(),
                mark.scene_id.as_deref(),
                &(self.config.clock)(),
                &self.config.logger,
                "reload confirmed",
            );
        }
        self.publish();
        let _ = self.flush_settings().await;
        true
    }

    /// The preview feed's `loadScene`: its reload of the capture config's
    /// scene (`layout` and `sources` from [`super::preview_scene::PreviewReload`])
    /// landed, or the capture config changed under a scene that already
    /// shows it. The scene wears the working background, as the request
    /// sent it (`background: activeSceneBackground`).
    pub async fn note_preview_scene_reloaded(
        &self,
        mark: ReloadMark,
        layout: &Value,
        sources: &Value,
    ) -> bool {
        let background = self.lock().scenes.switch.working_background.clone();
        self.note_scene_reloaded(mark, layout, sources, background)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::Silent;
    use super::*;

    /// Scene "a" is on stream with camera 1, camera 2 is ready beside it.
    fn two_scenes() -> Studio<Silent> {
        let scene = |id: &str| {
            json!({
                "id": id, "name": id, "createdAt": "then", "updatedAt": "then",
                "shows": { "kind": "none" },
                "layouts": {
                    "horizontal": { "layoutPreset": "camera-only" },
                    "vertical": { "layoutPreset": "vertical-camera-only" },
                },
                "background": null,
            })
        };
        let library = crate::scenes::store::hydrate_scenes(Some(&json!({
            "version": 2, "scenes": [scene("a"), scene("b")], "onStreamId": "a",
        })))
        .library
        .unwrap();
        let studio = Studio::new(Arc::new(Silent), crate::studio::StudioConfig::default());
        {
            let mut inner = studio.lock();
            inner
                .settings
                .hydrate(videorc_protocol::ui_settings::UiSettingsSnapshot {
                    revision: 1,
                    entries: [(
                        keys::SETTINGS.to_string(),
                        Value::String(
                            json!({ "readyCameras": [{ "id": "1" }, { "id": "2" }] }).to_string(),
                        ),
                    )]
                    .into(),
                    local_storage_migrated: true,
                });
            inner.capture.config["sources"] = json!({ "cameraId": "1" });
            inner.scenes.on_stream = Some("a".into());
            inner.scenes.state = Some(crate::scenes::library::ScenesState {
                library,
                read_only: false,
                error: None,
                migrated_shortcuts: None,
                unwritten: false,
            });
        }
        studio
    }

    fn committed(revision: u64, scene: Option<&str>, camera: &str) -> Committed {
        let sources = json!({ "cameraId": camera });
        Committed {
            revision,
            scene: Value::Null,
            layout: json!({ "layoutPreset": "camera-only" }),
            capture_patch: None,
            sources_before: sources.clone(),
            sources,
            follow: Some(Arc::new(LayoutCommit {
                revision,
                scene: studio_scene_params(
                    &CaptureConfigView::from_loaded(&json!({})).config,
                    &StudioSettings::default(),
                    &[],
                    false,
                    &[],
                ),
            })),
            scene_app: None,
            saved_id: scene.map(str::to_string),
            origin: Origin::default(),
            scene_switch: scene.is_some(),
        }
    }

    fn camera_two() -> SceneCamera {
        SceneCamera {
            id: "2".into(),
            name: None,
            close_up: false,
        }
    }

    /// The main camera scenes "a" and "b" remember.
    fn remembered(inner: &Inner) -> [Option<String>; 2] {
        ["a", "b"].map(|id| {
            let scene = inner.stored_scene(id).unwrap();
            scene.cameras.first().map(|camera| camera.id.clone())
        })
    }

    /// The backend's revisions say which scene a cut was made in, whatever
    /// order the answers come in.
    #[test]
    fn a_cut_is_remembered_by_the_scene_that_showed_it() {
        let two = || Some("2".to_string());
        let cut = |inner: &mut Inner, revision| {
            inner.remember_cut(revision, camera_two(), None, "now");
        };

        // "b" is committed and waits for its proof; the cut came after it.
        let studio = two_scenes();
        let mut inner = studio.lock();
        inner.remember_commit(committed(5, Some("b"), "1"));
        cut(&mut inner, 6);
        assert_eq!(remembered(&inner), [None, two()]);
        drop(inner);

        // The cut came before it, and its answer after the scene's.
        let studio = two_scenes();
        let mut inner = studio.lock();
        inner.remember_commit(committed(5, Some("b"), "1"));
        cut(&mut inner, 4);
        assert_eq!(remembered(&inner), [two(), None]);
        drop(inner);

        // The scene's request is still out when the cut is answered.
        for (revision, expected) in [(5, [None, two()]), (7, [two(), None])] {
            let studio = Arc::new(two_scenes());
            studio.lock().remember_commit(committed(3, None, "1"));
            let on_its_way = CommitOnItsWay::new(&studio);
            cut(&mut studio.lock(), 6);
            assert_eq!(remembered(&studio.lock()), [None, None], "too early to say");
            studio
                .lock()
                .remember_commit(committed(revision, Some("b"), "1"));
            drop(on_its_way);
            assert_eq!(remembered(&studio.lock()), expected);
        }

        // One that never went on stream.
        let studio = Arc::new(two_scenes());
        let on_its_way = CommitOnItsWay::new(&studio);
        cut(&mut studio.lock(), 6);
        drop(on_its_way);
        assert_eq!(remembered(&studio.lock()), [two(), None]);

        // The same scene was sent again after the cut, with its camera.
        let studio = two_scenes();
        let mut inner = studio.lock();
        inner.remember_commit(committed(9, None, "1"));
        cut(&mut inner, 6);
        assert_eq!(remembered(&inner), [None, None]);
        // Read back from the backend, with the cut in it.
        let mut read = committed(9, None, "2");
        read.follow = None;
        inner.remember_commit(read);
        cut(&mut inner, 9);
        assert_eq!(remembered(&inner), [two(), None]);
    }

    /// A camera picked in one scene is that scene's, also when another scene
    /// went on stream before the pick was through.
    #[tokio::test]
    async fn a_picked_camera_is_remembered_by_the_scene_it_was_picked_in() {
        let two = || Some("2".to_string());
        let pick = |scene: Option<&str>| {
            let scene = scene.map(str::to_string);
            let studio = two_scenes();
            async move {
                {
                    let mut inner = studio.lock();
                    inner.remember_commit(committed(5, Some("b"), "1"));
                    inner.scenes.on_stream = Some("b".into());
                    if scene.is_none() {
                        inner.capture.config["sources"] = json!({ "cameraId": "2" });
                    }
                }
                studio.camera_was_picked(camera_two(), scene, None).await;
                remembered(&studio.lock())
            }
        };
        assert_eq!(pick(Some("a")).await, [two(), None]);
        // Cut away from again in the same scene.
        assert_eq!(pick(Some("b")).await, [None, None]);
        // Picked while "b" was going on.
        assert_eq!(pick(None).await, [None, two()]);
    }

    /// A key written as `null` or `false` where none stood is no pick: the
    /// commit's camera stays. An Off is one.
    #[test]
    fn only_a_real_pick_is_newer_than_the_commit() {
        let committed = json!({"cameraId": "camera:2", "screenId": "screen:1"});
        let before = json!({"cameraId": "camera:1", "screenId": "screen:1"});
        let same = json!({
            "cameraId": "camera:1", "cameraName": null, "cameraOff": false,
            "screenId": "screen:1", "windowId": null, "testPattern": false
        });
        assert_eq!(
            sources_with_newer_picks(&committed, &before, &same),
            (committed.clone(), false)
        );
        let off = json!({"cameraOff": true, "screenId": "screen:1"});
        let (sources, capture) = sources_with_newer_picks(&committed, &before, &off);
        assert_eq!(sources, json!({"cameraOff": true, "screenId": "screen:1"}));
        assert!(!capture);
    }

    #[test]
    fn deleting_a_scene_releases_only_its_key() {
        // `scene-shortcut-walk.test.ts`: renaming never changes an id's
        // binding; deletion releases it.
        let config = json!({"recordToggle": "Control+Alt+R", "scenes": {"a": "F1", "b": "F2"}});
        assert_eq!(
            without_scene_shortcut(Some(&config), "a"),
            json!({"recordToggle": "Control+Alt+R", "scenes": {"b": "F2"}})
        );
        assert_eq!(
            without_scene_shortcut(None, "a"),
            json!({"scenes": {}}),
            "no keys yet is an empty scene map"
        );
    }

    #[test]
    fn a_superseded_reload_is_never_news_and_tries_again_with_backoff() {
        // `layout-transaction-policy.test.ts`.
        let error = |code: &str| RpcError::new("scene.load_from_capture_config", code, "x");
        assert!(is_scene_reload_superseded(&error(
            "scene-reload-superseded"
        )));
        assert!(!is_scene_reload_superseded(&error("scene-commit-failed")));

        let refused = |message: &str| {
            RpcError::new(
                "scene.load_from_capture_config",
                "managed-background-rejected",
                message,
            )
        };
        assert!(is_background_unregistered(&refused(
            "Managed background asset live-silk-satin is not registered."
        )));
        assert!(!is_background_unregistered(&refused(
            "Background path is outside the managed folder."
        )));
        assert!(!is_background_unregistered(&error("x is not registered")));
        let delays: Vec<u64> = [0, 1, 2, 3, 4, 5, 40]
            .into_iter()
            .map(|attempt| scene_reload_retry_delay(attempt).as_millis() as u64)
            .collect();
        assert_eq!(delays, [1_000, 2_000, 4_000, 8_000, 15_000, 15_000, 15_000]);
    }

    #[test]
    fn the_pending_mark_names_the_preset_or_freeform() {
        // `layout-switch-pending.test.ts`.
        let preset = LayoutTarget::of(&json!({"layoutPreset": "camera-only"}));
        assert_eq!(preset.evidence(), "camera-only");
        let freeform = LayoutTarget::of(
            &json!({"layoutPreset": "screen-camera", "arrangementMode": "freeform"}),
        );
        assert!(freeform.freeform);
        assert_eq!(freeform.evidence(), "freeform");
    }

    #[test]
    fn the_chosen_cameras_look_replaces_the_layouts() {
        let mut studio = StudioSettings::default();
        studio.set(
            "cameraLooks",
            json!({"cam-1": {"brightness": 0.2, "contrast": 1.1, "saturation": 0.9}}),
        );
        let layout = json!({"layoutPreset": "camera-only", "cameraLook": {"brightness": -0.5}});
        let looked = camera_look_on_layout(&layout, Some("cam-1"), &studio);
        assert_eq!(looked["cameraLook"]["brightness"], 0.2);
        let other = camera_look_on_layout(&layout, Some("cam-2"), &studio);
        assert!(other.get("cameraLook").is_none(), "no look for that camera");
        assert!(
            camera_look_on_layout(&layout, None, &studio)
                .get("cameraLook")
                .is_none()
        );
    }

    fn armed_config() -> Value {
        json!({
            "streamEnabled": true,
            "layout": {"layoutPreset": "camera-only"},
            "sources": {"screenId": "screen:1", "cameraId": "cam"},
            "streaming": {
                "enabled": true,
                "enabledTargetIds": ["tiktok"],
                "targets": [{"id": "tiktok", "enabled": true, "outputOrientation": "vertical"}]
            }
        })
    }

    fn scene_with_vertical(vertical: &str) -> Scene {
        Scene {
            id: "s".into(),
            name: "S".into(),
            created_at: String::new(),
            updated_at: String::new(),
            shows: SceneShows::Display {
                screen_id: "screen:1".into(),
                screen_name: None,
                screen_uuid: None,
            },
            horizontal: json!({"layoutPreset": "camera-only"}),
            vertical: json!({"layoutPreset": vertical}),
            background: Value::Null,
            audio: None,
            cloud: None,
            cameras: Vec::new(),
        }
    }

    #[test]
    fn the_vertical_leg_needs_the_screen_a_camera_program_does_not_draw() {
        let config = armed_config();
        let layout = json!({"layoutPreset": "camera-only"});
        let sources = config["sources"].clone();
        let split = scene_with_vertical("vertical-camera-top");
        let input = |scene: Option<&Scene>, live: bool, running: bool| {
            transaction_screen_flags(&ScreenFlagsInput {
                live_method: live,
                session_active: live,
                layout: &layout,
                sources: &sources,
                config: &config,
                leg_scene: scene,
                screen_capture_running: running,
            })
        };
        assert_eq!(
            input(Some(&split), true, false),
            ScreenFlags {
                vertical_leg_screen: true,
                retain_screen: false
            }
        );
        // Off air there is no leg: the capture of the same target is kept.
        assert_eq!(
            input(Some(&split), false, true),
            ScreenFlags {
                vertical_leg_screen: false,
                retain_screen: true
            }
        );
        // A 9:16 layout without a screen draws none on the leg.
        let camera = scene_with_vertical("vertical-camera-only");
        assert_eq!(input(Some(&camera), true, false), ScreenFlags::default());
        assert_eq!(
            input(Some(&camera), true, true),
            ScreenFlags {
                vertical_leg_screen: false,
                retain_screen: true
            }
        );
        // Nothing runs: nothing to keep.
        assert_eq!(input(None, false, false), ScreenFlags::default());
    }

    /// W162: hidden in the program, the screen is still captured for a
    /// vertical stream that shows it, and for nothing else.
    #[test]
    fn a_hidden_screen_is_captured_only_for_a_vertical_stream_that_shows_it() {
        let config = armed_config();
        let hidden = |preset: &str| json!({"layoutPreset": preset, "sourceVisibility": {"camera": true, "capture": false}});
        let flags = |layout: &Value, vertical: Value, armed: bool| {
            let mut config = config.clone();
            config["streamEnabled"] = json!(armed);
            let mut scene = scene_with_vertical("vertical-camera-top");
            scene.vertical = vertical;
            transaction_screen_flags(&ScreenFlagsInput {
                live_method: true,
                session_active: true,
                layout,
                sources: &config["sources"],
                config: &config,
                leg_scene: Some(&scene),
                screen_capture_running: true,
            })
        };
        let shown = json!({"layoutPreset": "vertical-camera-top"});
        let leg = ScreenFlags {
            vertical_leg_screen: true,
            retain_screen: false,
        };
        assert_eq!(flags(&hidden("screen-camera"), shown.clone(), true), leg);
        assert_eq!(
            flags(&hidden("screen-camera"), shown, false),
            ScreenFlags::default(),
            "no vertical stream"
        );
        assert_eq!(
            flags(
                &hidden("screen-camera"),
                hidden("vertical-camera-top"),
                true
            ),
            ScreenFlags::default(),
            "hidden in both"
        );
        // A program with no place for a screen: a leg that hides it needs
        // none, and the running capture is kept for the switch back.
        assert_eq!(
            flags(
                &json!({"layoutPreset": "camera-only"}),
                hidden("vertical-camera-top"),
                true
            ),
            ScreenFlags {
                vertical_leg_screen: false,
                retain_screen: true
            }
        );
    }

    #[test]
    fn a_program_that_draws_a_screen_or_another_target_keeps_nothing() {
        let config = armed_config();
        let screen_layout = json!({"layoutPreset": "screen-camera"});
        let flags = transaction_screen_flags(&ScreenFlagsInput {
            live_method: true,
            session_active: true,
            layout: &screen_layout,
            sources: &config["sources"],
            config: &config,
            leg_scene: Some(&scene_with_vertical("vertical-camera-top")),
            screen_capture_running: true,
        });
        assert_eq!(flags, ScreenFlags::default());
        let camera_layout = json!({"layoutPreset": "camera-only"});
        let other = json!({"screenId": "screen:2"});
        let flags = transaction_screen_flags(&ScreenFlagsInput {
            live_method: false,
            session_active: false,
            layout: &camera_layout,
            sources: &other,
            config: &config,
            leg_scene: None,
            screen_capture_running: true,
        });
        assert!(
            !flags.retain_screen,
            "a kept capture is never another screen"
        );
        // Screen picker Off keeps the backend's retirement path.
        let off = json!({"screenId": "screen:1", "captureOff": true});
        let flags = transaction_screen_flags(&ScreenFlagsInput {
            live_method: false,
            session_active: false,
            layout: &camera_layout,
            sources: &off,
            config: &config,
            leg_scene: None,
            screen_capture_running: true,
        });
        assert_eq!(flags, ScreenFlags::default());
    }
}
