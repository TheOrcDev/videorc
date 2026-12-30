//! Plan 260 S1.6a part 6c: the Clips ring in the Studio driver, from
//! `videorc-rust`'s `studio/clips_actions.rs` (plan 220 S3.6a), moved onto
//! #1830's sans-IO controller ([`super::clips_ring::ClipsRing`]).
//!
//! The driver feeds the controller what happened and runs the
//! [`ClipsCommand`]s it answers with (use-studio's replay controller):
//!
//! - **The launch:** the bootstrap reads `replay.status`; its answer arms the
//!   ring once a launch with the saved switch (on by default). A backend that
//!   doesn't answer it (a test fake) never arms the ring, as Electron's
//!   `() => undefined`.
//! - **What it hears:** `replay.state`, `recording.status` (with whether a
//!   session ran to Idle), the camera's and the screen's preview status, and
//!   from every publish the record block and the wait, the sources, the
//!   session's shape and the layout preset; a layout transaction's end
//!   ([`super::scene_switch`]).
//! - **What it runs:** [`ClipsCommand::Schedule`] is the pass's one timer
//!   (`clips.due`, which `drive` waits on like the live switch's and the
//!   low-light read's); the other commands queue for the pass, which runs on
//!   its own task so a buffer-only `session.start` never holds the events up.
//! - **The start** (`startBufferOnlySession`): the recordings folder's
//!   capability first, then the params built from the capture config and the
//!   scene the Studio holds as the request goes out (#1697), with no file, no
//!   stream and the ring attached.
//! - **#1640's ring half:** the pass tells the controller a transaction
//!   awaits its proof (the ring then waits for it); a transaction asked for
//!   while the ring's start is in flight waits for its answer
//!   ([`super::scene_switch`]'s gate), and a transaction that crosses the
//!   orientation while only the ring runs stops it first.
//! - **The Output page:** the switch ([`Studio::set_clips_enabled`]), the
//!   snapshot's [`ClipsView`], and the one clip action ([`Studio::mark_clip`],
//!   30 s or the minute).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde_json::Value;
use videorc_protocol::{
    ArrangementMode, ClipMarkParams, ClipMarkedEvent, LayoutPreset, RecordingStatus,
    ReplayBufferState, ReplayStateEvent, SessionStopParams, StartSessionParams,
};

use super::backend::StudioBackend;
use super::camera_sync::SyncCheckHold;
use super::clips::{self, CameraReport, ClipsWait, WaitInput};
use super::clips_ring::{self, ClipsCommand, ClipsRing, ClipsView, StudioFacts};
use super::fixed_picture::ring_keeps_its_picture;
use super::inspector::{self, StartGates};
use super::scene_switch::{ReloadMark, is_background_unregistered, is_scene_reload_superseded};
use super::session::idle_ends_session_that_ran;
use super::settings::keys;
use super::{
    Connection, Inner, SessionStartIntent, Studio, StudioSnapshot, build_start_params,
    capture_config, health, preview_scene, session_is_replay_only,
};
use crate::desktop::permissions::MediaAccessSnapshot;
use crate::notices::{self, NoticeCommand};
use crate::user_error::{
    UserErrorContext, backend_error_toast, backend_error_toast_without_context, toast_offline,
};

/// How often a scene reload is tried again while its background picture is
/// still being registered, and for how long before the Clips ring or a Record
/// goes on without it (issue #3626).
const BACKGROUND_WAIT: Duration = Duration::from_millis(100);
const RING_BACKGROUND_LIMIT: Duration = Duration::from_secs(10);
const START_BACKGROUND_LIMIT: Duration = Duration::from_secs(5);

/// `replay.status`: the ring's state, read at the bootstrap.
pub const REPLAY_STATUS_METHOD: &str = "replay.status";
/// `clip.mark`: the one clip action (plan 181 R4, plan 199).
pub const CLIP_MARK_METHOD: &str = "clip.mark";
/// `scene.load_from_capture_config`: the scene reload a source change waits
/// for before the ring comes back (`reloadSceneFromCaptureConfig`).
pub const SCENE_LOAD_METHOD: &str = "scene.load_from_capture_config";

/// `waitForRecordingIdle(recordingRef, 5_000)`: how long a transaction that
/// crosses the orientation waits for the ring it stopped.
pub const RING_STEP_ASIDE_WAIT: Duration = Duration::from_secs(5);
const IDLE_POLL: Duration = Duration::from_millis(50);

/// `reportError(error, {action: 'turn off', object: 'clips'})`.
const TURN_OFF_CLIPS: UserErrorContext = UserErrorContext {
    action: "turn off",
    object: "clips",
};
/// `{action: 'save', object: 'the clip'}`.
const SAVE_THE_CLIP: UserErrorContext = UserErrorContext {
    action: "save",
    object: "the clip",
};

/// The ring's memory in the Studio: the controller, its timer and queue,
/// and what the app tells it that app-core doesn't hold.
pub(super) struct ClipsCore {
    pub(super) ring: ClipsRing,
    /// The pass's one timer (`replayReconcileTimerRef`).
    pub(super) due: Option<Instant>,
    /// Commands the pass runs (a stop, a restart), queued where they came
    /// from (a publish, an event) because they await requests.
    pub(super) queued: Vec<ClipsCommand>,
    /// `recordBlockedReason` and `replayGrantWait` at the last publish.
    record_blocked: Option<String>,
    wait: Option<ClipsWait>,
    /// The layout preset last seen (`replayLayoutPreset`'s effect).
    layout_preset: Option<String>,
    /// A ring outside the compositor's envelope records through FFmpeg's own
    /// capture on this computer (macOS), with the picture it started with.
    own_capture: bool,
    /// The start-block table's facts the app works out ([`StartGates`]).
    gates: StartGates,
    /// The OS's grants (macOS; `None` until the app reads them).
    media: Option<MediaAccessSnapshot>,
    first_run_setup_open: bool,
    /// `replayAutoPreviewStarts`: the app starts the previews itself (off in
    /// a preview smoke).
    auto_preview: bool,
    /// A smoke's shorter ring (`replayBuffer.smokeRingSeconds`).
    smoke_seconds: Option<u32>,
    /// `roomHoldsTheCamera`: a talk-show room holds the camera (any non-closed
    /// phase), so the buffer-only Clips ring steps aside until the room closes.
    room_holds_camera: bool,
    /// `cloudStatus.room.phase === 'open'`: a clip can be saved while a talk
    /// show's room is open even without a local recording or buffer-only ring.
    room_open: bool,
    /// `roomOpenHoldRef`: Open the room is on its way, so the ring stays off
    /// as if the room already held the camera.
    room_opening: bool,
    /// A Sync check is asked for or runs: it needs the microphone.
    pub(super) sync_check: SyncCheckHold,
}

impl ClipsCore {
    /// The OS's grants as the app last read them (`None` until it has).
    pub(super) fn media(&self) -> Option<&MediaAccessSnapshot> {
        self.media.as_ref()
    }

    /// The backend went away, and with it its ready list and its Sync check.
    pub(super) fn forget_backend(&mut self) {
        self.ring.forget_camera_clock();
        self.sync_check.forget_backend();
    }

    /// The replacement Record/Go Live session carries its own armed ring.
    pub(super) fn session_replay_params(
        &self,
        explicit: bool,
    ) -> Option<videorc_protocol::ReplayParams> {
        self.ring.armed().then_some(videorc_protocol::ReplayParams {
            seconds: self.smoke_seconds.unwrap_or(clips::REPLAY_RING_SECONDS),
            auto: !explicit,
        })
    }
}

impl Default for ClipsCore {
    fn default() -> Self {
        Self {
            ring: ClipsRing::new(),
            due: None,
            queued: Vec::new(),
            record_blocked: None,
            wait: None,
            layout_preset: None,
            own_capture: cfg!(target_os = "macos"),
            gates: StartGates::default(),
            media: None,
            first_run_setup_open: false,
            auto_preview: true,
            smoke_seconds: None,
            room_holds_camera: false,
            room_open: false,
            room_opening: false,
            sync_check: SyncCheckHold::default(),
        }
    }
}

/// The capture config's sources as text, `undefined` as empty.
fn source_text(sources: &Value, key: &str) -> String {
    sources
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn source_off(sources: &Value, key: &str, word: &str) -> String {
    if sources.get(key) == Some(&Value::Bool(true)) {
        word.to_string()
    } else {
        String::new()
    }
}

/// `replayVisualSources` and `replaySources`.
fn sources_keys(sources: &Value) -> (String, String) {
    let visual = [
        source_text(sources, "screenId"),
        source_text(sources, "windowId"),
        source_text(sources, "cameraId"),
        source_off(sources, "cameraOff", "camera-off"),
        source_off(sources, "captureOff", "capture-off"),
    ]
    .join("|");
    let all = [
        visual.clone(),
        source_text(sources, "microphoneId"),
        source_off(sources, "microphoneOff", "microphone-off"),
    ]
    .join("|");
    (all, visual)
}

/// What a scene draws: its layout's preset, Freeform, the sources it hides,
/// its other cameras and the close-up.
fn picture_key(layout: &Value, sources: &Value) -> String {
    let layout =
        ["layoutPreset", "arrangementMode", "sourceVisibility"].map(|field| &layout[field]);
    let sources = ["cameras", "cameraCloseUp"].map(|field| &sources[field]);
    layout
        .into_iter()
        .chain(sources)
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("|")
}

fn clips_state(state: ReplayBufferState) -> notices::ClipsState {
    match state {
        ReplayBufferState::Off => notices::ClipsState::Off,
        ReplayBufferState::Starting => notices::ClipsState::Starting,
        ReplayBufferState::On => notices::ClipsState::On,
        ReplayBufferState::Error => notices::ClipsState::Error,
    }
}

impl Inner {
    /// The saved switch (Output → Clips → Keep the last seconds).
    fn clips_switch_on(&self) -> bool {
        self.capture.view.config.replay_buffer.enabled
    }

    /// Schedules the pass for `Schedule`, queues every other command for it.
    /// True when the driver's timer must look again.
    pub(super) fn queue_clips(&mut self, commands: Vec<ClipsCommand>) -> bool {
        if commands.is_empty() {
            return false;
        }
        let now = Instant::now();
        for command in commands {
            match command {
                // One timer: a later schedule replaces it.
                ClipsCommand::Schedule(delay) => self.clips.due = Some(now + delay),
                other => self.clips.queued.push(other),
            }
        }
        if !self.clips.queued.is_empty() {
            self.clips.due = Some(now);
        }
        true
    }

    /// `replayGrantWait` over the capture config as the Studio holds it and
    /// the previews' last status.
    fn clips_wait(&self, camera: Option<&Value>, screen: Option<&Value>) -> Option<ClipsWait> {
        let capture = &self.capture.view.config;
        if !self.clips.first_run_setup_open
            && self.clips.own_capture
            && ring_keeps_its_picture(&capture.video)
            && self.scene_shows_more_than_one_whole_camera()
        {
            return Some(ClipsWait::Reason(clips::copy::RECORDS_ONE_CAMERA));
        }
        // W162: a screen the scene hides has no capture to wait for.
        let sources = crate::scenes::v2::sources_in_use(
            &self.capture.config["sources"],
            &self.capture.config["layout"],
        );
        clips::wait(&WaitInput {
            first_run_setup_open: self.clips.first_run_setup_open,
            media: self.clips.media.as_ref(),
            grants_apply: cfg!(target_os = "macos"),
            sources: &sources,
            layout_preset: &capture.layout.layout_preset,
            arrangement: &capture.layout.arrangement_mode,
            portal_share_granted: self.clips.ring.portal_share_granted(),
            preview_camera: camera,
            preview_screen: screen,
            auto_preview: self.clips.auto_preview,
        })
    }

    /// Plan 279: a second camera, or the camera in its close-up. The backend
    /// refuses to record either where FFmpeg opens the camera itself
    /// (`refuse_legacy_start_with_several_cameras`).
    fn scene_shows_more_than_one_whole_camera(&self) -> bool {
        let capture = &self.capture.view.config;
        let layout = &capture.layout;
        if layout.layout_preset.shows_two_cameras() {
            return true;
        }
        let freeform = layout.arrangement_mode == ArrangementMode::Freeform;
        let screen_only = matches!(
            layout.layout_preset,
            LayoutPreset::ScreenOnly | LayoutPreset::VerticalScreenOnly
        );
        let camera_off = self.capture.config["sources"]["cameraOff"] == Value::Bool(true);
        if camera_off || !layout.source_visibility.camera || (screen_only && !freeform) {
            return false;
        }
        let main = capture.sources.camera_id.as_deref();
        let second = freeform
            && capture
                .sources
                .cameras
                .iter()
                .any(|camera| Some(camera.as_str()) != main);
        second
            || (capture.camera_in_close_up
                && main.is_some_and(|camera| self.close_up_of(camera).is_some()))
    }

    /// What the controller reads at a pass. `start_in_flight` and
    /// `stop_in_flight` are read before the Studio's lock (the lock order).
    pub(super) fn clips_facts(&self, start_in_flight: bool, stop_in_flight: bool) -> StudioFacts {
        let status = self.session.status();
        StudioFacts {
            recording_state: status.state.clone(),
            recording_replay_only: session_is_replay_only(status),
            start_pending: start_in_flight || self.session.start_pending(),
            stop_pending: stop_in_flight || self.session.stop_pending(),
            layout_awaiting_proof: self.scenes.switch.awaits_proof(),
            check_hold: self.performance.hold || self.clips.sync_check.held(),
            room_holds_camera: self.clips.room_holds_camera || self.clips.room_opening,
            record_blocked: self.clips.record_blocked.is_some(),
            wait: self.clips.wait,
        }
    }

    /// The Output page's Clips section.
    pub(super) fn clips_view(&self) -> ClipsView {
        self.clips.ring.view(
            self.clips_switch_on(),
            self.clips.record_blocked.as_deref(),
            self.clips.wait,
        )
    }

    /// Under the publish's lock: the ring's effects (the record block and
    /// the wait, the sources, the shape, the layout preset), once the
    /// settings are in. `snapshot` gets the view. True when the driver's
    /// timer must look again.
    pub(super) fn clips_note(
        &mut self,
        snapshot: &mut StudioSnapshot,
        start_in_flight: bool,
        stop_in_flight: bool,
        previews: &(Option<Value>, Option<Value>),
    ) -> bool {
        if !self.settings.hydrated() {
            return false;
        }
        let switch_on = self.clips_switch_on();
        let record_blocked = inspector::record_blocked_reason(snapshot, &self.clips.gates);
        let wait = self.clips_wait(previews.0.as_ref(), previews.1.as_ref());
        self.clips.record_blocked = record_blocked;
        self.clips.wait = wait;
        let facts = self.clips_facts(start_in_flight, stop_in_flight);
        let mut commands = self
            .clips
            .ring
            .note_gate(facts.record_blocked, facts.wait, switch_on);
        let (sources_key, visual_key) = sources_keys(&self.capture.config["sources"]);
        let moved = self
            .clips
            .ring
            .note_sources(&sources_key, &visual_key, &facts, switch_on);
        let capture = &self.capture.view.config;
        // One restart is enough: a scene that brings other sources already
        // restarts the ring.
        let fixed = self.clips.own_capture
            && ring_keeps_its_picture(&capture.video)
            && !moved
                .iter()
                .any(|command| matches!(command, ClipsCommand::RestartForSources { .. }));
        commands.extend(moved);
        let shape_key = format!(
            "{}|{}|{}|{}|{}|{:?}",
            capture.video.width,
            capture.video.height,
            capture.video.fps,
            capture.video.bitrate_kbps,
            capture.layout.layout_preset.is_vertical(),
            self.clips.smoke_seconds,
        );
        let preset = format!("{:?}", capture.layout.layout_preset);
        // A new shape already stops the ring, which comes back with the new
        // picture.
        let reshaped = self.clips.ring.note_shape(&shape_key, &facts);
        let fixed = fixed && reshaped.is_empty();
        commands.extend(reshaped);
        commands.extend(self.clips.ring.note_fixed_picture(
            &picture_key(
                &self.capture.config["layout"],
                &self.capture.config["sources"],
            ),
            fixed,
            &facts,
        ));
        if self.clips.layout_preset.as_deref() != Some(preset.as_str()) {
            let first = self.clips.layout_preset.is_none();
            self.clips.layout_preset = Some(preset);
            if !first {
                commands.extend(self.clips.ring.note_layout_preset());
            }
        }
        snapshot.clips = self.clips_view();
        self.queue_clips(commands)
    }

    /// `recording.status`, once applied: the session that ran to Idle, the
    /// ring that died re-armed after the next session, a pass. `status` is
    /// the one that holds, or the Clips buffer's own while a waiting start
    /// keeps the Studio's.
    pub(super) fn clips_on_recording_status(
        &mut self,
        previous: &videorc_protocol::RecordingState,
        status: &videorc_protocol::RecordingStatus,
    ) -> bool {
        let ran_to_idle = idle_ends_session_that_ran(Some(previous), &status.state);
        let switch_on = self.clips_switch_on();
        let commands = self.clips.ring.on_recording_status(
            &status.state,
            session_is_replay_only(status),
            ran_to_idle,
            switch_on,
        );
        self.queue_clips(commands)
    }

    /// `replay.state`: the ring as the backend reports it (its toasts are
    /// the notices').
    pub(super) fn clips_on_replay_state(&mut self, event: &ReplayStateEvent) -> bool {
        let commands = self.clips.ring.on_replay_state(event.clone());
        self.queue_clips(commands)
    }
}

/// A transaction that crosses the orientation while only the ring runs
/// holds the ring (`replayReconcileHoldRef`) until it is done, however it
/// ends.
pub(super) struct ClipsOrientationHold<'a, B: StudioBackend>(pub(super) &'a Studio<B>);

impl<B: StudioBackend> Drop for ClipsOrientationHold<'_, B> {
    fn drop(&mut self) {
        let woke = {
            let mut inner = self.0.lock();
            let commands = inner.clips.ring.release_hold();
            inner.queue_clips(commands)
        };
        if woke {
            self.0.settings_retry.notify_one();
        }
    }
}

/// Open the room holds the ring off (`roomOpenHoldRef`) until the open is
/// answered, however it ends; then the ring follows the room
/// (`scheduleReplayReconcile`).
pub(super) struct ClipsRoomOpenHold<'a, B: StudioBackend>(&'a Studio<B>);

impl<B: StudioBackend> Drop for ClipsRoomOpenHold<'_, B> {
    fn drop(&mut self) {
        self.0.set_clips_room_opening(false);
    }
}

/// The ring's Stop is answered (`stop_answered`) however its request ends:
/// answered, failed, or dropped with the future that ran it. Electron's
/// promise can't be dropped; a Rust future can, and a "stopping" left set
/// counts as a start in flight forever.
struct ClipsStopAnswer<'a, B: StudioBackend>(&'a Studio<B>);

impl<B: StudioBackend> Drop for ClipsStopAnswer<'_, B> {
    fn drop(&mut self) {
        self.0.lock().clips.ring.stop_answered();
    }
}

impl<B: StudioBackend> Studio<B> {
    /// The previews' last status, read apart from the Studio's lock.
    pub(super) fn clips_previews(&self) -> (Option<Value>, Option<Value>) {
        let telemetry = self.telemetry.borrow();
        (
            telemetry.preview_camera.clone(),
            telemetry.preview_screen.clone(),
        )
    }

    /// `stopSessionInFlightPromiseRef !== null`.
    pub(super) fn stop_in_flight_now(&self) -> bool {
        self.stop_in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// Commands the controller answered with outside a pass: the timer
    /// moves, the rest wait for the pass.
    pub(super) fn schedule_clips(&self, commands: Vec<ClipsCommand>) {
        if self.lock().queue_clips(commands) {
            self.settings_retry.notify_one();
        }
    }

    /// The bootstrap's `replay.status` (Electron reads it beside the other
    /// reads): the ring's state, and the launch's arming once. A read that
    /// fails arms nothing.
    pub(super) async fn read_replay_status(&self, generation: u64) {
        let answer = self
            .backend
            .clips_request(REPLAY_STATUS_METHOD, Value::Null)
            .await;
        let Ok(value) = answer else {
            return;
        };
        let event = match serde_json::from_value::<ReplayStateEvent>(value) {
            Ok(event) => event,
            Err(error) => {
                self.config.logger.warn(format!(
                    "Studio: \"{REPLAY_STATUS_METHOD}\" did not read ({error})."
                ));
                return;
            }
        };
        let woke = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            if inner.bootstrap_generation != generation {
                return;
            }
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let switch_on = inner.clips_switch_on();
            let mut commands = inner.clips.ring.on_replay_status(event, switch_on);
            // A reconnect after the launch's arming passes again.
            if commands.is_empty() {
                commands.push(ClipsCommand::Schedule(clips_ring::PASS_DELAY));
            }
            inner.queue_clips(commands)
        };
        if woke {
            self.settings_retry.notify_one();
        }
        self.publish();
    }

    /// `preview.camera.status` and `preview.screen.status` (the telemetry
    /// already holds them): the camera's live edge and first frame, the
    /// portal share's latch, and the wait they change.
    pub(super) fn clips_preview_status(&self, event: &str, payload: &Value) {
        let previews = self.clips_previews();
        let (woke, changed) = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            let mut commands = Vec::new();
            if event == health::PREVIEW_CAMERA_STATUS_EVENT {
                commands.extend(
                    inner
                        .clips
                        .ring
                        .on_camera_status(&CameraReport::from_status(payload)),
                );
            } else {
                inner.clips.ring.on_screen_status(payload);
            }
            let mut changed = false;
            if inner.settings.hydrated() {
                inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
                let wait = inner.clips_wait(previews.0.as_ref(), previews.1.as_ref());
                if wait != inner.clips.wait {
                    inner.clips.wait = wait;
                    changed = true;
                    let blocked = inner.clips.record_blocked.is_some();
                    let switch_on = inner.clips_switch_on();
                    commands.extend(inner.clips.ring.note_gate(blocked, wait, switch_on));
                }
            }
            (inner.queue_clips(commands), changed)
        };
        if woke {
            self.settings_retry.notify_one();
        }
        if changed {
            self.publish();
        }
    }

    /// When the ring's next pass is due, if one is scheduled.
    pub fn clips_due_at(&self) -> Option<Instant> {
        self.lock().clips.due
    }

    /// `drive`'s timer fell due: the pass runs on its own task, so a
    /// buffer-only start the backend holds never holds the events up.
    pub(super) fn spawn_clips_pass(self: &std::sync::Arc<Self>) {
        self.lock().clips.due = None;
        let studio = self.clone();
        tokio::spawn(async move { studio.clips_due().await });
    }

    /// One pass of the ring (what `drive`'s timer runs): the queued commands
    /// (a stop, a source restart), then `reconcileReplayBuffer`'s start or
    /// stop, and what each answers with.
    pub async fn clips_due(&self) {
        let queued = std::mem::take(&mut self.lock().clips.queued);
        self.run_clips(queued).await;
        // The lock order: `in_flight` and `stop_in_flight` before `Inner`.
        let start_in_flight = self.start_in_flight();
        let stop_in_flight = self.stop_in_flight_now();
        let command = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            let facts = inner.clips_facts(start_in_flight, stop_in_flight);
            inner.clips.ring.pass(&facts)
        };
        self.run_clips(command.into_iter().collect()).await;
    }

    /// Runs the controller's commands and the ones they answer with, in
    /// order.
    pub(super) async fn run_clips(&self, commands: Vec<ClipsCommand>) {
        let mut queue: VecDeque<ClipsCommand> = commands.into();
        while let Some(command) = queue.pop_front() {
            let next = match command {
                ClipsCommand::Schedule(delay) => {
                    self.schedule_clips(vec![ClipsCommand::Schedule(delay)]);
                    Vec::new()
                }
                ClipsCommand::Start => self.start_ring().await,
                ClipsCommand::Stop => {
                    // The ring's "stopping" clears however the Stop ends,
                    // the caller's future dropped during `session.stop`
                    // included (a layout transaction's step-aside runs it
                    // inline); left set, the ring would never start again.
                    let _answered = ClipsStopAnswer(self);
                    self.stop_buffer_only_session().await;
                    Vec::new()
                }
                ClipsCommand::RestartForSources {
                    stop_ring,
                    reload_scene,
                } => self.restart_ring_for_sources(stop_ring, reload_scene).await,
                ClipsCommand::NotifyCouldNotStart(detail) => {
                    self.post(vec![NoticeCommand::Show(notices::clips_could_not_start(
                        &detail,
                    ))]);
                    Vec::new()
                }
            };
            queue.extend(next);
        }
    }

    /// `startReplayBuffer`'s request (`startBufferOnlySession`): the folder's
    /// capability, then the params from the capture config and the scene as
    /// the request goes out (#1697), the screen's capture started for them
    /// (`preview.screen.start`, as before a Record), then the controller's
    /// answer. A
    /// transaction held for this start runs once it is answered.
    async fn start_ring(&self) -> Vec<ClipsCommand> {
        let answer: Result<RecordingStatus, (Option<String>, String)> =
            match self.recordings_folder_capability().await {
                Err(message) => Err((None, message)),
                Ok(folder) => {
                    let params = {
                        let mut guard = self.lock();
                        let inner = &mut *guard;
                        let view = inner.settings_view();
                        build_start_params(
                            &view.capture,
                            &view.studio,
                            &inner.sources.devices.devices,
                            SessionStartIntent::RECORD,
                            None,
                        )
                        .map(|mut params| {
                            crate::cameras::ids::say_off_at_start(
                                &mut params.layout,
                                &view.capture.sources,
                                &inner.sources.devices.devices,
                                &view.studio,
                            );
                            // As a Record start sends it (`start_scene`), and
                            // as Electron's `startBufferOnlySession` did: the
                            // committed scene with the working background.
                            // Without it the backend rebuilds the scene from
                            // the capture config with no background, and every
                            // ring start (at launch, after each Stop) took the
                            // background and its stage margin off the Preview
                            // (owner report 2026-11-26).
                            params.scene = inner.start_scene().unwrap_or_else(|error| {
                                self.config.logger.warn(format!(
                                    "[clips] the working background isn't sendable: {error}"
                                ));
                                None
                            });
                            clips::buffer_only_params(
                                params,
                                inner.clips.smoke_seconds,
                                view.capture.replay_buffer.explicit,
                            )
                        })
                    };
                    let params = match params {
                        Ok(params) => self.ring_start_with_its_sources(
                            self.ring_scene_with_its_sources(params).await,
                        ),
                        Err(message) => Err(message),
                    };
                    match params {
                        Err(message) => Err((None, message)),
                        Ok(params) => {
                            // As a Record start does: the backend refuses a
                            // session whose screen preview produced no
                            // frames, and only Electron's renderer starts
                            // that preview at idle.
                            self.prepare_session_capture(&params).await;
                            self.backend
                                .session_start_into(params, folder)
                                .await
                                .map_err(|error| (Some(error.code), error.message))
                        }
                    }
                }
            };
        let camera = self
            .clips_previews()
            .0
            .map(|status| CameraReport::from_status(&status))
            .unwrap_or_default();
        let (effects, commands) = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            let (outcome, effects) = match answer {
                Ok(status) => (
                    clips_ring::StartOutcome::Started,
                    inner.session.apply_reported_status(status, Instant::now()),
                ),
                Err((code, message)) => {
                    self.config.logger.warn(format!(
                        "[replay-buffer] start failed: {message} ({})",
                        code.as_deref().unwrap_or("no code")
                    ));
                    (
                        clips_ring::StartOutcome::Refused { code, message },
                        Vec::new(),
                    )
                }
            };
            let chosen = inner.capture.view.config.sources.camera_id.clone();
            let commands = inner
                .clips
                .ring
                .start_answered(outcome, &camera, chosen.as_deref());
            // #1640: a layout transaction held for this start runs now, as
            // a change to the session it started.
            inner.scenes.switch.wake_waiters();
            (effects, commands)
        };
        self.publish();
        self.emit_all(effects);
        commands
    }

    /// `stopReplayBuffer`'s request: only a buffer-only session; a failure
    /// says "Couldn't turn off clips".
    pub(super) async fn stop_buffer_only_session(&self) {
        let replay_only = session_is_replay_only(self.lock().session.status());
        if !replay_only {
            return;
        }
        let answer = self
            .backend
            .session_stop(SessionStopParams {
                requested_at_ms: None,
                expected_session_id: None,
            })
            .await;
        let effects = match answer {
            Ok(status) => self
                .lock()
                .session
                .apply_reported_status(status, Instant::now()),
            Err(error) => {
                self.config.logger.warn(format!(
                    "[replay-buffer] stop failed: {} ({})",
                    error.message, error.code
                ));
                let connected = self.is_connected();
                if let Some(command) = backend_error_toast(&error, connected, TURN_OFF_CLIPS) {
                    self.post(vec![command]);
                }
                Vec::new()
            }
        };
        self.publish();
        self.emit_all(effects);
    }

    /// `restartReplayForSources`: the ring stopped first when asked, then
    /// the scene reloaded from the capture config when the picture changed
    /// and nothing records, then the controller passes again.
    async fn restart_ring_for_sources(
        &self,
        stop_ring: bool,
        reload_scene: bool,
    ) -> Vec<ClipsCommand> {
        if stop_ring {
            self.stop_buffer_only_session().await;
        }
        let active = self.lock().session.is_active();
        if reload_scene && !active {
            self.reload_scene_for_ring().await;
        }
        self.lock().clips.ring.restart_done(reload_scene)
    }

    /// `reloadSceneFromCaptureConfig` (`loadScene`): the capture config's
    /// scene with the working background, committed; the reload a switch
    /// overtook persists nothing.
    async fn reload_scene_for_ring(&self) {
        match self.load_scene_for_ring().await {
            Ok(()) => {}
            Err(error) if is_scene_reload_superseded(&error) => {}
            Err(error) => self.report_ring_reload_failure(&error),
        }
    }

    /// The ring's start sends the committed scene (`start_scene`). When
    /// that copy leaves out the screen or camera the start selects
    /// ([`clips::scene_misses_selected_sources`]), the scene is reloaded from
    /// the capture config first and the start sends the new commit: a ring
    /// started with the stale scene ran without that source until the next
    /// scene commit, and the idle reloads that would bring it are refused
    /// while the ring runs. The reload follows the idle reload's rule
    /// ([`Self::ring_may_reload_scene`]): while a start, a session, the scene
    /// editor or the performance check holds the scene, the ring keeps it. A
    /// reload that fails, or that a key or switch overtook, keeps the scene
    /// it had.
    async fn ring_scene_with_its_sources(
        &self,
        mut params: StartSessionParams,
    ) -> StartSessionParams {
        if !clips::scene_misses_selected_sources(
            params.scene.as_ref(),
            &params.sources,
            &params.layout,
        ) {
            return params;
        }
        if !self.ring_may_reload_scene() {
            self.config.logger.info(
                "[clips] the committed scene leaves out the selected screen or camera, but a start, a session, the scene editor or the performance check holds the scene; the ring keeps it",
            );
            return params;
        }
        self.config.logger.info(
            "[clips] the committed scene leaves out the selected screen or camera; reloading it before the ring starts",
        );
        match self.load_scene_for_ring().await {
            Ok(()) => {}
            Err(error) if is_scene_reload_superseded(&error) => return params,
            Err(error) => {
                self.config.logger.warn(format!(
                    "[clips] the scene reload before the ring failed: {} ({})",
                    error.message, error.code
                ));
                return params;
            }
        }
        match self.lock().start_scene() {
            Ok(Some(scene)) => params.scene = Some(scene),
            Ok(None) => {}
            Err(error) => self.config.logger.warn(format!(
                "[clips] the working background isn't sendable: {error}"
            )),
        }
        params
    }

    /// The ring's start never carries a scene that lost its sources
    /// ([`clips::scene_has_lost_its_sources`]). A Record or Go Live on its way
    /// brings its own ring, so then this one doesn't start; else the backend
    /// builds the scene from the start's own layout and sources.
    fn ring_start_with_its_sources(
        &self,
        mut params: StartSessionParams,
    ) -> Result<StartSessionParams, String> {
        if clips::scene_has_lost_its_sources(params.scene.as_ref(), &params.sources, &params.layout)
        {
            if self.start_in_flight() {
                return Err("a recording is starting".to_string());
            }
            self.config.logger.warn(
                "[clips] the committed scene still has no source; the ring starts with the selected ones, without the background",
            );
            params.scene = None;
        }
        Ok(params)
    }

    /// The ring's reload, for as long as nothing else holds the scene.
    async fn load_scene_for_ring(&self) -> Result<(), crate::client::RpcError> {
        self.load_scene_once_its_background_is_there(RING_BACKGROUND_LIMIT, || {
            !self.ring_may_reload_scene()
        })
        .await
    }

    /// [`Self::load_scene_from_capture_config`], tried again while the backend
    /// doesn't know the scene's background picture yet. The Preview's feed
    /// waits the same way; a ring that gave up at the first refusal started
    /// with the backend's empty default scene (issue #3626).
    async fn load_scene_once_its_background_is_there(
        &self,
        limit: Duration,
        gives_up: impl Fn() -> bool,
    ) -> Result<(), crate::client::RpcError> {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            match self.load_scene_from_capture_config().await {
                Err(error)
                    if is_background_unregistered(&error)
                        && tokio::time::Instant::now() < deadline
                        && !gives_up() =>
                {
                    tokio::time::sleep(BACKGROUND_WAIT).await;
                }
                answer => return answer,
            }
        }
    }

    /// A Record or Go Live start's side of the same check: the start holds
    /// the scene itself (the Preview commits none meanwhile), so it reloads a
    /// stale copy here, before its request is built. The scene editor's own
    /// arrangement is never replaced. A reload that fails keeps the copy.
    pub(super) async fn reload_stale_start_scene(&self) {
        let stale = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            let view = inner.settings_view();
            !inner.scene_edit_mode
                && clips::scene_misses_selected_sources(
                    inner.start_scene().ok().flatten().as_ref(),
                    &view.capture.sources,
                    &view.capture.layout,
                )
        };
        if !stale {
            return;
        }
        self.config.logger.info(
            "[session-start] the committed scene leaves out the selected screen or camera; reloading it before the start",
        );
        let reload = self.load_scene_once_its_background_is_there(START_BACKGROUND_LIMIT, || {
            self.lock().session.stop_pending()
        });
        match reload.await {
            Ok(()) => {}
            // A session (the Clips ring this start replaces) holds the scene.
            Err(error) if is_scene_reload_superseded(&error) => {}
            Err(error) => self.config.logger.warn(format!(
                "[session-start] the scene reload before the start failed: {} ({})",
                error.message, error.code
            )),
        }
    }

    /// `shouldReloadSceneFromCaptureConfig` as the app's follower reads it
    /// ([`preview_scene::preview_scene_request`]), plus a Record or Go Live
    /// start on its way (`start_in_flight`): the capture config's scene may
    /// be committed only while nothing else holds the scene.
    fn ring_may_reload_scene(&self) -> bool {
        // Read before the Studio's lock (the lock order).
        let start_in_flight = self.start_in_flight();
        let inner = self.lock();
        !start_in_flight
            && preview_scene::should_reload_scene_from_capture_config(preview_scene::ReloadInput {
                connected: matches!(inner.connection, Connection::Connected { .. }),
                scene_edit_mode: inner.scene_edit_mode,
                recording_state: &inner.session.status().state,
                start_pending: inner.session.start_pending(),
                stop_pending: inner.session.stop_pending(),
                performance_check_running: inner.performance.hold,
            })
    }

    /// `reloadSceneFromCaptureConfig` where no preview element commits the
    /// scene (a Windows preview that failed to start; plan 260 S2.3b gave
    /// Windows its element). Wherever the preview runs, its feed commits
    /// the Studio's scene; without it the backend held no
    /// scene at all, so the Scene page listed no sources and the Clips ring
    /// waited for a camera that never started. The app's follower calls
    /// this on the triggers the feed uses.
    pub async fn reload_scene_from_capture_config(&self) -> Result<(), crate::client::RpcError> {
        self.load_scene_from_capture_config().await
    }

    /// `loadScene` with the capture config (`reloadSceneFromCaptureConfig`):
    /// the capture config's scene with the working background is committed
    /// (`scene.load_from_capture_config`, `applyCommittedScene`), and the
    /// working setup it confirms is saved (`persistWorkingVisual`); a reload
    /// a key or switch overtook saves nothing. Nothing is asked while the
    /// backend is away. S1.6b part 5e: the Clips ring's reload and the scene
    /// editor's reload after an idle pick share it.
    pub(super) async fn load_scene_from_capture_config(
        &self,
    ) -> Result<(), crate::client::RpcError> {
        let (mark, request) = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            if !matches!(inner.connection, Connection::Connected { .. }) {
                return Ok(());
            }
            // The mark with the capture config it is read with.
            let mark: ReloadMark = inner.reload_mark();
            let view = inner.settings_view();
            let mut params = preview_scene::studio_scene_params(
                &view.capture,
                &view.studio,
                &inner.sources.devices.devices,
                false,
                &inner.exclusion.wanted,
            );
            crate::cameras::ids::say_off_at_start(
                &mut params.layout,
                &view.capture.sources,
                &inner.sources.devices.devices,
                &view.studio,
            );
            let Ok(mut params) = serde_json::to_value(&params) else {
                return Ok(());
            };
            if let Some(background) = inner.scenes.switch.working_background.clone() {
                params["background"] = background;
            }
            (
                mark,
                (
                    params,
                    view.capture_doc["layout"].clone(),
                    view.capture_doc["sources"].clone(),
                ),
            )
        };
        let (params, layout, sources) = request;
        let status = self
            .backend
            .scene_request(SCENE_LOAD_METHOD, params)
            .await?;
        let scene = status.get("scene").cloned();
        if let Some(committed) = scene
            .clone()
            .and_then(|scene| serde_json::from_value::<videorc_protocol::Scene>(scene).ok())
        {
            self.lock().land_scene(committed);
            self.publish();
        }
        let background = scene
            .as_ref()
            .and_then(|scene| scene.get("background"))
            .filter(|background| background.is_object())
            .cloned();
        self.note_scene_reloaded(mark, &layout, &sources, background)
            .await;
        Ok(())
    }

    /// `restartReplayForSources`'s `.catch`: the failed reload is logged,
    /// and reported when nothing records (`isActiveRecordingState`), so the
    /// scene doesn't silently stay on the old sources.
    fn report_ring_reload_failure(&self, error: &crate::client::RpcError) {
        self.config.logger.warn(format!(
            "[replay-buffer] the scene reload before the ring failed: {} ({})",
            error.message, error.code
        ));
        if self.lock().session.is_active() {
            return;
        }
        let connected = self.is_connected();
        if let Some(command) = backend_error_toast_without_context(error, connected) {
            self.post(vec![command]);
        }
    }

    /// `waitForRecordingIdle`: true once nothing runs, false at the deadline.
    pub(super) async fn wait_for_recording_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let active = self.lock().session.is_active();
            if !active {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(IDLE_POLL).await;
        }
    }

    // --- The app's facts ---------------------------------------------------

    /// The start-block table's facts the app works out (the same
    /// [`StartGates`] the transport reads): the ring waits while Record would
    /// be refused.
    pub fn set_clips_start_gates(&self, gates: StartGates) {
        self.lock().clips.gates = gates;
        self.publish();
    }

    /// The OS's grants (macOS): the ring waits for a grant never asked.
    pub fn set_clips_media_access(&self, media: Option<MediaAccessSnapshot>) {
        self.lock().clips.media = media;
        self.publish();
    }

    /// First-run setup is open: it holds the preview back, so the ring waits.
    pub fn set_clips_first_run_setup_open(&self, open: bool) {
        self.lock().clips.first_run_setup_open = open;
        self.publish();
    }

    /// Whether the app starts the previews itself (`replayAutoPreviewStarts`;
    /// off in a preview smoke): then the ring waits for their first frames.
    pub fn set_clips_auto_preview(&self, on: bool) {
        self.lock().clips.auto_preview = on;
        self.publish();
    }

    /// Whether a ring the compositor can't draw records the display through
    /// FFmpeg itself (a Mac does). For a test on another platform.
    #[doc(hidden)]
    pub fn set_clips_own_capture(&self, on: bool) {
        self.lock().clips.own_capture = on;
    }

    /// Updates room camera hold (`roomHoldsTheCamera`) and open-room clip
    /// availability (`room.phase === 'open'`) from `cloud.state`.
    pub(super) fn set_clips_room_state(&self, room_holds_camera: bool, room_open: bool) {
        let (hold_changed, open_changed) = {
            let mut inner = self.lock();
            let hold_changed = inner.clips.room_holds_camera != room_holds_camera;
            let open_changed = inner.clips.room_open != room_open;
            inner.clips.room_holds_camera = room_holds_camera;
            inner.clips.room_open = room_open;
            (hold_changed, open_changed)
        };
        if hold_changed {
            self.schedule_clips(vec![ClipsCommand::Schedule(Duration::ZERO)]);
        }
        if hold_changed || open_changed {
            self.publish();
        }
    }

    fn set_clips_room_opening(&self, opening: bool) {
        let changed = {
            let mut inner = self.lock();
            let changed = inner.clips.room_opening != opening;
            inner.clips.room_opening = opening;
            changed
        };
        if changed {
            self.schedule_clips(vec![ClipsCommand::Schedule(Duration::ZERO)]);
            self.publish();
        }
    }

    /// `talkShowClipsStepAside` (plan 224 D6): the room borrows the camera,
    /// and the backend refuses Open the room beside the Clips ring's
    /// buffer-only session. The ring stops first and the hold keeps it off
    /// while the room opens; once the room holds the camera, `cloud.state`
    /// keeps it off until the room closes.
    pub(super) async fn clips_step_aside_for_room(&self) -> ClipsRoomOpenHold<'_, B> {
        self.set_clips_room_opening(true);
        let hold = ClipsRoomOpenHold(self);
        let commands = {
            let mut inner = self.lock();
            let facts = inner.clips_facts(false, false);
            inner.clips.ring.step_aside(&facts)
        };
        if !commands.is_empty() {
            self.run_clips(commands).await;
            self.wait_for_recording_idle(RING_STEP_ASIDE_WAIT).await;
        }
        hold
    }

    /// A Sync check is about to be asked for: the backend refuses it beside the
    /// ring. A start on its way is answered first; the hold lets no other go.
    pub(super) async fn clips_step_aside_for_sync_check(&self) {
        let deadline = Instant::now() + RING_STEP_ASIDE_WAIT;
        while self.lock().clips.ring.start_in_flight() && Instant::now() < deadline {
            tokio::time::sleep(IDLE_POLL).await;
        }
        let (runs, commands) = {
            let mut inner = self.lock();
            let facts = inner.clips_facts(false, false);
            let commands = inner.clips.ring.step_aside(&facts);
            (facts.recording_replay_only, commands)
        };
        // A stop on its way needs no second one, but it has to be over.
        if runs {
            self.run_clips(commands).await;
            self.wait_for_recording_idle(RING_STEP_ASIDE_WAIT).await;
        }
    }

    /// Changes the Sync check's hold on the ring; one that ends lets it pass
    /// again. The delay leaves what the check found time to be sent first.
    pub(super) fn change_sync_check_hold(&self, change: impl FnOnce(&mut SyncCheckHold)) {
        let ended = {
            let mut inner = self.lock();
            let held = inner.clips.sync_check.held();
            change(&mut inner.clips.sync_check);
            held && !inner.clips.sync_check.held()
        };
        if ended {
            self.schedule_clips(vec![ClipsCommand::Schedule(clips_ring::PASS_DELAY)]);
        }
    }

    pub(super) fn clips_room_open(&self) -> bool {
        self.lock().clips.room_open
    }

    // --- The Output page and the clip action -------------------------------

    /// Output → Clips → Keep the last seconds (`setReplayEnabled`): saved as
    /// the streamer's explicit choice, so a default the backend refused is
    /// overridden on purpose, never silently.
    pub async fn set_clips_enabled(&self, enabled: bool) {
        let commands = self.lock().clips.ring.set_enabled(enabled);
        self.schedule_clips(commands);
        if let Err(error) = self
            .update_capture_config(|config| {
                capture_config::set_path(
                    config,
                    &["replayBuffer", "enabled"],
                    Some(Value::Bool(enabled)),
                );
                capture_config::set_path(
                    config,
                    &["replayBuffer", "explicit"],
                    Some(Value::Bool(true)),
                );
            })
            .await
            && !super::settings_write_kept(&error)
        {
            self.config.logger.warn(format!(
                "Studio: the Clips switch was not saved: {}",
                error.message
            ));
        }
    }

    /// The smokes' `__videorcSmokeSetReplayBuffer(armed, seconds)`: this
    /// run's arming with a shorter ring, never saved.
    pub fn set_clips_for_run(&self, armed: bool, seconds: Option<u32>) {
        let commands = {
            let mut inner = self.lock();
            inner.clips.smoke_seconds = seconds;
            inner.clips.ring.smoke_set_armed(armed)
        };
        self.schedule_clips(commands);
        self.publish();
    }

    /// `markClip(seconds)`, the one clip action (the Stream Manager's Clip,
    /// its keys, ⌘K, a deck key): 30 s ([`clips::DEFAULT_CLIP_SECONDS`]) or
    /// the minute ([`clips::LONG_CLIP_SECONDS`]); `None` is 30 s with no
    /// params, as before plan 199. With no ring holding frames and nothing
    /// recording, the toast says which switch to turn on and nothing is
    /// sent; a failed request says "Couldn't save the clip".
    /// Whether a clip can be saved now ([`clips::clip_has_target`]): the
    /// Stream Manager shows its Clip buttons only then (`stream-manager.tsx`
    /// `clipAvailable`).
    pub fn clip_available_now(&self) -> bool {
        let guard = self.lock();
        #[cfg(debug_assertions)]
        if let Some(available) = guard.smoke_clip_available_override {
            return available;
        }
        clips::clip_has_target(
            guard.clips.ring.replay().state,
            &guard.session.status().state,
            guard.clips.room_open,
        )
    }

    pub async fn mark_clip(&self, seconds: Option<u32>) -> Option<ClipMarkedEvent> {
        let (connected, nothing) = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let connected = matches!(inner.connection, Connection::Connected { .. });
            let ring = inner.clips.ring.replay().state;
            let has_target =
                clips::clip_has_target(ring, &inner.session.status().state, inner.clips.room_open);
            let nothing = (!has_target).then(|| {
                notices::nothing_to_clip(
                    clips_state(ring),
                    inner.clips_switch_on(),
                    inner.clips.ring.blocked_reason(),
                )
            });
            (connected, nothing)
        };
        if !connected {
            self.post(vec![toast_offline(SAVE_THE_CLIP)]);
            return None;
        }
        if let Some(notice) = nothing {
            self.post(vec![NoticeCommand::Show(notice)]);
            return None;
        }
        let error = match self.request_clip_mark(seconds).await {
            Ok(event) => return Some(event),
            Err(error) => error,
        };
        self.config.logger.warn(format!(
            "[clips] the clip was not saved: {} ({})",
            error.message, error.code
        ));
        let connected = self.is_connected();
        if let Some(command) = backend_error_toast(&error, connected, SAVE_THE_CLIP) {
            self.post(vec![command]);
        }
        None
    }

    /// `clip.mark` with the length, its answer read as the event. Says
    /// nothing itself: [`Self::mark_clip`] toasts, a remote's key answers
    /// with the words.
    pub(super) async fn request_clip_mark(
        &self,
        seconds: Option<u32>,
    ) -> Result<ClipMarkedEvent, crate::client::RpcError> {
        let params = serde_json::to_value(ClipMarkParams { seconds }).unwrap_or(Value::Null);
        let value = self.backend.clips_request(CLIP_MARK_METHOD, params).await?;
        serde_json::from_value::<ClipMarkedEvent>(value).map_err(|error| {
            crate::client::RpcError::new(
                CLIP_MARK_METHOD,
                crate::client::codes::INVALID_RESPONSE,
                format!("The {CLIP_MARK_METHOD} answer did not read: {error}"),
            )
        })
    }
}

#[cfg(test)]
#[path = "start_scene_tests.rs"]
mod start_scene_tests;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::client::RpcError;
    use crate::studio::test_support::Silent;
    use crate::studio::{Studio, StudioConfig};

    /// W132: at 4K 60 on a Mac the ring records the display through FFmpeg
    /// itself and never reads the scene again. Camera only then restarts it,
    /// or the next saved clip would still show the whole screen. A ring the
    /// compositor draws follows the layout and keeps its last seconds.
    #[test]
    fn a_ring_with_a_fixed_picture_restarts_when_the_layout_draws_something_else() {
        for (own_capture, fps, restarts) in
            [(true, 60, true), (true, 30, false), (false, 60, false)]
        {
            let studio = Studio::new(Arc::new(Silent), StudioConfig::default());
            let layout = |preset: &str| {
                serde_json::json!({
                    "video": { "width": 3840, "height": 2160, "fps": fps, "bitrateKbps": 60000 },
                    "layout": { "layoutPreset": preset },
                })
                .to_string()
            };
            let mut guard = studio.lock();
            let inner = &mut *guard;
            inner.clips.own_capture = own_capture;
            inner
                .settings
                .hydrate(videorc_protocol::ui_settings::UiSettingsSnapshot {
                    entries: [(
                        keys::CAPTURE_CONFIG.to_string(),
                        Value::String(layout("screen-only")),
                    )]
                    .into(),
                    revision: 1,
                    local_storage_migrated: true,
                });
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            assert_eq!(inner.capture.view.config.video.fps, fps);
            let note = |inner: &mut crate::studio::Inner| {
                let mut snapshot = crate::studio::test_support::fresh_snapshot();
                inner.clips_note(&mut snapshot, false, false, &(None, None));
            };
            note(inner);
            let mut status = inner.session.status().clone();
            status.state = videorc_protocol::RecordingState::Recording;
            status.replay_only = true;
            // As the backend says it, for a Clips ring too.
            status.accepts_live_scene_edits = Some(!restarts);
            inner.session.set_status_for_test(status);
            assert!(!inner.picture_is_fixed(), "the streamer is idle");
            inner.clips.queued.clear();
            note(inner);
            assert!(inner.clips.queued.is_empty(), "nothing changed");
            inner.capture.config["layout"]["layoutPreset"] = serde_json::json!("camera-only");
            note(inner);
            let restart = ClipsCommand::RestartForSources {
                stop_ring: true,
                reload_scene: false,
            };
            assert_eq!(
                inner.clips.queued.contains(&restart),
                restarts,
                "own capture {own_capture}, {fps} fps"
            );
        }
    }

    /// Plan 279: at 4K 60 on a Mac the ring has one whole camera, as a
    /// recording does, so a scene with more keeps it off and says why. At
    /// 30 fps, and where the compositor draws the ring, it starts.
    #[test]
    fn a_ring_with_a_fixed_picture_waits_while_the_scene_shows_two_cameras_or_a_close_up() {
        use serde_json::json;
        let refused = Some(ClipsWait::Reason(clips::copy::RECORDS_ONE_CAMERA));
        let wait = |own_capture: bool, fps: u32, layout: Value, more: Value| {
            let studio = Studio::new(Arc::new(Silent), StudioConfig::default());
            let mut sources = json!({
                "cameraId": "camera:1", "cameraName": "Desk",
                "screenId": "screen:screencapturekit:1", "screenName": "Screen",
            });
            for (key, value) in more.as_object().unwrap() {
                sources[key] = value.clone();
            }
            let config = json!({
                "video": { "width": 3840, "height": 2160, "fps": fps, "bitrateKbps": 60000 },
                "layout": layout,
                "sources": sources,
            });
            let close_ups = json!({ "cameraCloseUps": { "camera:1": { "zoomPct": 160 } } });
            let mut guard = studio.lock();
            let inner = &mut *guard;
            inner.clips.own_capture = own_capture;
            inner
                .settings
                .hydrate(videorc_protocol::ui_settings::UiSettingsSnapshot {
                    entries: [
                        (
                            keys::CAPTURE_CONFIG.to_string(),
                            Value::String(config.to_string()),
                        ),
                        (
                            keys::SETTINGS.to_string(),
                            Value::String(close_ups.to_string()),
                        ),
                    ]
                    .into(),
                    revision: 1,
                    local_storage_migrated: true,
                });
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            inner.clips_wait(None, None)
        };

        let second = json!({ "cameras": ["camera:2"] });
        let close_up = json!({ "cameraCloseUp": "camera:1" });
        let freeform = json!({ "layoutPreset": "screen-camera", "arrangementMode": "freeform" });
        for (layout, sources) in [
            (json!({ "layoutPreset": "dual-split" }), second.clone()),
            (json!({ "layoutPreset": "camera-pip" }), second.clone()),
            (freeform.clone(), second.clone()),
            (json!({ "layoutPreset": "camera-only" }), close_up.clone()),
            (json!({ "layoutPreset": "screen-camera" }), close_up.clone()),
        ] {
            let ask = |own, fps| wait(own, fps, layout.clone(), sources.clone());
            assert_eq!(ask(true, 60), refused, "{layout} {sources}");
            assert_ne!(ask(true, 30), refused, "30 fps: {layout} {sources}");
            assert_ne!(ask(false, 60), refused, "drawn: {layout} {sources}");
        }
        for (layout, sources) in [
            (json!({ "layoutPreset": "camera-only" }), json!({})),
            (freeform, json!({})),
            // Only ready, or in a close-up the scene doesn't show.
            (json!({ "layoutPreset": "screen-camera" }), second),
            (json!({ "layoutPreset": "screen-only" }), close_up),
        ] {
            assert_ne!(
                wait(true, 60, layout.clone(), sources.clone()),
                refused,
                "{layout} {sources}"
            );
        }
    }

    /// Adding a camera in Freeform or a cut to the close-up changes the
    /// picture too, so a ring that keeps the old one ends.
    #[test]
    fn a_second_camera_and_a_close_up_are_part_of_the_picture() {
        use serde_json::json;
        let layout = json!({ "layoutPreset": "screen-camera", "arrangementMode": "freeform" });
        let plain = picture_key(&layout, &json!({ "cameraId": "a" }));
        for sources in [
            json!({ "cameraId": "a", "cameras": ["b"] }),
            json!({ "cameraId": "a", "cameraCloseUp": "a" }),
        ] {
            assert_ne!(picture_key(&layout, &sources), plain, "{sources}");
        }
    }

    #[test]
    fn set_clips_start_gates_and_room_state_propagate_to_clips_facts() {
        let studio = Studio::new(Arc::new(Silent), StudioConfig::default());
        {
            let mut inner = studio.lock();
            inner.connection = crate::studio::Connection::Connected { pid: 1 };
            inner.bootstrapped = true;
            inner.health = crate::studio::test_support::health(true);
            inner
                .settings
                .hydrate(videorc_protocol::ui_settings::UiSettingsSnapshot {
                    entries: std::collections::BTreeMap::new(),
                    revision: 1,
                    local_storage_migrated: true,
                });
        }
        studio.set_clips_start_gates(StartGates {
            recording_profile: Some("4K recording requires Premium.".into()),
            ..StartGates::default()
        });
        assert!(studio.lock().clips_facts(false, false).record_blocked);

        studio.set_clips_start_gates(StartGates::default());
        assert!(!studio.lock().clips_facts(false, false).record_blocked);

        assert!(!studio.clips_room_open());
        studio.set_clips_room_state(true, true);
        assert!(studio.lock().clips_facts(false, false).room_holds_camera);
        assert!(studio.clips_room_open());
    }

    /// A backend that answers nothing and counts the scene reloads asked.
    #[derive(Default)]
    struct CountsSceneLoads(std::sync::atomic::AtomicUsize);

    impl CountsSceneLoads {
        fn loads(&self) -> usize {
            self.0.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl StudioBackend for CountsSceneLoads {
        async fn health(&self) -> Result<videorc_protocol::BackendHealth, RpcError> {
            Silent.health().await
        }
        async fn devices(&self) -> Result<videorc_protocol::DeviceList, RpcError> {
            Silent.devices().await
        }
        async fn recording_status(&self) -> Result<RecordingStatus, RpcError> {
            Silent.recording_status().await
        }
        async fn scene(&self) -> Result<videorc_protocol::Scene, RpcError> {
            Silent.scene().await
        }
        async fn settings_get(
            &self,
            params: videorc_protocol::ui_settings::UiSettingsGetParams,
        ) -> Result<videorc_protocol::ui_settings::UiSettingsSnapshot, RpcError> {
            Silent.settings_get(params).await
        }
        async fn settings_set(
            &self,
            params: videorc_protocol::ui_settings::UiSettingsSetParams,
        ) -> Result<videorc_protocol::ui_settings::UiSettingsChange, RpcError> {
            Silent.settings_set(params).await
        }
        async fn session_start(
            &self,
            params: StartSessionParams,
        ) -> Result<RecordingStatus, RpcError> {
            Silent.session_start(params).await
        }
        async fn session_stop(
            &self,
            params: videorc_protocol::SessionStopParams,
        ) -> Result<RecordingStatus, RpcError> {
            Silent.session_stop(params).await
        }
        async fn audio_processing_update(
            &self,
            params: videorc_protocol::AudioProcessingUpdateParams,
        ) -> Result<videorc_protocol::AudioProcessingUpdateResult, RpcError> {
            Silent.audio_processing_update(params).await
        }
        async fn remote_intent_ack(
            &self,
            params: crate::client::methods::RemoteIntentAckParams,
        ) -> Result<(), RpcError> {
            Silent.remote_intent_ack(params).await
        }
        async fn remote_surface_publish(&self, snapshot: Value) -> Result<(), RpcError> {
            Silent.remote_surface_publish(snapshot).await
        }
        async fn preview_screen_start(
            &self,
            params: videorc_protocol::PreviewScreenStartParams,
        ) -> Result<videorc_protocol::PreviewScreenStatus, RpcError> {
            Silent.preview_screen_start(params).await
        }
        async fn scene_request(
            &self,
            method: &'static str,
            _params: Value,
        ) -> Result<Value, RpcError> {
            if method == SCENE_LOAD_METHOD {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            Err(RpcError::not_connected(method))
        }
    }

    /// W209 (#3038 follow-up): the ring's reload before its start follows the
    /// idle reload's rule. While a Record or Go Live start is on its way the
    /// ring keeps the committed scene, even one that left out its camera;
    /// once nothing holds the scene, the same start reloads it.
    #[tokio::test]
    async fn the_ring_keeps_the_scene_while_a_start_is_in_flight() {
        use videorc_protocol::{LayoutPreset, SceneSourceKind};

        let backend = Arc::new(CountsSceneLoads::default());
        let studio = Studio::new(backend.clone(), StudioConfig::default());
        let params = {
            let mut inner = studio.lock();
            inner.connection = crate::studio::Connection::Connected { pid: 1 };
            let view = inner.settings_view();
            build_start_params(
                &view.capture,
                &view.studio,
                &inner.sources.devices.devices,
                SessionStartIntent::RECORD,
                None,
            )
            .expect("the default capture config starts")
        };
        let mut params = params;
        params.sources.camera_id = Some("camera:1".to_string());
        params.layout.layout_preset = LayoutPreset::ScreenCamera;
        params.layout.arrangement_mode = videorc_protocol::ArrangementMode::Preset;
        let stale: videorc_protocol::Scene = serde_json::from_value(serde_json::json!({
            "id": "scene",
            "name": "Scene",
            "sources": [],
            "outputs": [],
        }))
        .expect("scene");
        assert!(
            stale
                .sources
                .iter()
                .all(|source| source.kind != SceneSourceKind::Camera)
        );
        params.scene = Some(stale);
        assert!(clips::scene_misses_selected_sources(
            params.scene.as_ref(),
            &params.sources,
            &params.layout
        ));

        *studio.in_flight.lock().unwrap() = Some(crate::studio::InFlightStart {
            intent: SessionStartIntent::RECORD,
            streaming: None,
            rpc: crate::studio::StartRpc::SessionStart,
            answer: tokio::sync::watch::channel(None).1,
        });
        let kept = studio.ring_scene_with_its_sources(params.clone()).await;
        assert_eq!(backend.loads(), 0, "no reload while a start is in flight");
        assert_eq!(
            kept.scene, params.scene,
            "the ring keeps the committed scene"
        );

        *studio.in_flight.lock().unwrap() = None;
        studio.ring_scene_with_its_sources(params).await;
        assert_eq!(
            backend.loads(),
            1,
            "with nothing in flight the ring reloads"
        );
    }
}
