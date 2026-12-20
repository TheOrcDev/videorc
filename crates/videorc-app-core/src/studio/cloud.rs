//! S1.6c: Videorc Cloud in the Studio: the status `cloud.state` keeps current
//! (`commitCloudStatus` in `use-studio.tsx`) and the user's actions on it
//! (`lib/cloud-notices.ts`). What the cloud reports on its own (a fallback,
//! a lost show, a restart, the cap, the announcement) is a notification since
//! plan 250 and lands with the notification centre (S1.6e).
//!
//! Back in the room by itself after a backend restart (owner call
//! 2026-11-19; `use-talk-show-room.ts`' rejoin effect over
//! `lib/talk-show-auto-rejoin.ts`, here `guests::session::run_auto_rejoin`):
//! the room this app had open is asked for again once per connection, and
//! [`CloudState::talk_rejoining`] (`talkShow.rejoining`) says so meanwhile.
//!
//! The status also drives the platform cleanup (`platform_lifecycle`): a
//! hand-off drops the session's owner, and the show's end settles its
//! cleanup unless the show was handed off (`cloudTerminalOwner`).

use serde_json::{Value, json};
use tokio::sync::watch;
use videorc_protocol::cloud_recording_run::CloudRecordingRun;

use super::screen_views::{cloud_recording_active, talk_show_room};
use super::{Studio, StudioBackend};
use crate::client::RpcError;
use crate::guests::session::{
    AutoRejoinFailure, AutoRejoinHeld, AutoRejoinIo, AutoRejoinOutcome, TalkShowFacts,
    run_auto_rejoin,
};
use crate::livestream::cloud_outputs::{self, CloudTestOutput};
use crate::livestream::cloud_provider::cloud_terminal_owner;
use crate::livestream::cloud_show::HAND_OFF_UNCONFIRMED;
use crate::livestream::cloud_status::CloudStatus;
use crate::livestream::cloud_view::{CLOUD_TOAST_ID, UploadPlan};
use crate::livestream::platform_owner::Owner;
use crate::notices::{NoticeCommand, ToastRequest};
use crate::user_error::{Failure, UserErrorContext, backend_error_toast, toast_user_error};

/// The backend's push of the whole status.
pub const CHANGED_EVENT: &str = "cloud.state";
/// Plan 243 D10: focus asks videorc.com at most this often.
pub const CHECK_INTERVAL_MS: u64 = 10_000;

const STATUS: &str = "cloud.status";
const SETTINGS_SET: &str = "cloud.settings.set";
const ALLOWANCE_REFRESH: &str = "cloud.allowance.refresh";
const ANNOUNCE_SEEN: &str = "cloud.announce.seen";
const SHOW_END: &str = "cloud.show.end";
const SHOW_LEGS_END: &str = "cloud.show.legs.end";
const SHOW_HAND_OFF: &str = "cloud.show.handOff";
const SHOW_CHECK: &str = "cloud.show.check";
const SELFTEST_RUN: &str = "cloud.selftest.run";
const RECORDING_STOP: &str = "cloud.recording.stop";
const ROOM_RESUME: &str = "cloud.room.resume";
/// `stopCloudRecording`'s failure: "Couldn't stop the cloud recording".
const STOP_THE_CLOUD_RECORDING: UserErrorContext = UserErrorContext {
    action: "stop the cloud recording",
    object: "",
};

/// What the Destinations' cloud section and the Studio read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CloudState {
    /// `None` until the backend answered; an older one has no cloud and the
    /// section stays away.
    pub status: Option<CloudStatus>,
    /// Plan 243 D7: the session, recording and show ids a hand-off stopped.
    /// Their platform cleanup is the other device's (`latchHandOff`).
    pub handed_off: Vec<String>,
    /// Stop recording's `cloud.recording.stop` is out (`stopRequestPending`
    /// in a talk show): Record reads "Stopping…" and a second click waits.
    pub recording_stop_pending: bool,
    /// Record or Go Live in the open room is on its way
    /// (`startRequestPending` in a talk show): `cloud.recording.start` or
    /// `cloud.show.goLive` is out, or about to be. Every other start waits,
    /// so a second press never prepares broadcasts again or sends the room
    /// a second Go Live.
    pub room_start_pending: bool,
    /// `talkShow.rejoining`: the Studio is going back into its talk show's
    /// room by itself after a backend restart. The Resume notice reads
    /// "Reconnecting to your show…" and its Resume waits.
    pub talk_rejoining: bool,
    /// Gallery/smoke only (`gallery-seed-show-stage`): synthetic room media
    /// so Show stage tiles and the host camera-off avatar paint without a
    /// LiveKit room. Cleared when the seed is `closed`. Never set from a
    /// real `cloud.room.presentation`.
    pub gallery_room_media: Option<crate::studio::room_media::RoomMedia>,
    /// Gallery/smoke only: synthetic presentation topics (the avatar, the
    /// graphics, the scene) for the `program` seed's Program lines and
    /// chips. Never set from a real `cloud.room.presentation`.
    pub gallery_room_presentation: Option<crate::studio::room_presentation::RoomPresentation>,
    /// Gallery/smoke only (`kind=portrait`): the identity whose camera the
    /// host draws from a synthetic upright picture. Never set by a real room.
    pub gallery_portrait: Option<String>,
    /// Gallery/smoke only: the `program` seed's graphics content, drawn in
    /// place of `cloud.graphics.snapshot` (which needs a real room).
    pub gallery_room_graphics: Option<crate::studio::program_graphics::GraphicsContent>,
    /// Gallery/smoke only: the `program` seed's avatar content, drawn in
    /// place of `cloud.room.avatar.get`'s (which needs a real room).
    pub gallery_room_avatar: Option<serde_json::Value>,
    /// `heldRoomRef`: the show whose room this app has open, and the
    /// connection (the bootstrap generation) that held it.
    held_room: Option<(String, u64)>,
    /// `autoResumedRef`: the connection this app already sent its own
    /// resume to.
    auto_resumed: Option<u64>,
    /// The show a status ended, its platform cleanup not yet taken up: a
    /// stop in flight does it ([`Studio::settle_show_ended_meanwhile`]).
    ended_show: Option<String>,
    checked_at_ms: u64,
}

/// Ends `talk_rejoining` however the rejoin ends, a replaced (dropped)
/// attempt included (the effect's cleanup: `setRejoining(false)`).
struct TalkRejoining<'a>(&'a watch::Sender<CloudState>);

impl Drop for TalkRejoining<'_> {
    fn drop(&mut self) {
        self.0
            .send_if_modified(|state| std::mem::take(&mut state.talk_rejoining));
    }
}

/// `cloudStatus.room.phase === 'open'`.
pub(crate) fn room_open(status: &CloudStatus) -> bool {
    status
        .room
        .as_ref()
        .and_then(|room| room.get("phase"))
        .and_then(Value::as_str)
        == Some("open")
}

/// `roomHoldsTheCamera` (`replay-buffer-reconcile.ts`): true from Open the
/// room until the room has closed (any non-`"closed"` phase).
pub(crate) fn room_holds_camera(status: &CloudStatus) -> bool {
    status
        .room
        .as_ref()
        .and_then(|room| room.get("phase"))
        .and_then(Value::as_str)
        .is_some_and(|phase| phase != "closed")
}

/// How [`Studio::end_talk_show_livestream`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TalkShowEnd {
    /// The cloud confirmed the show's platform legs stopped.
    Ended,
    /// It did not end: a toast said why, or nothing was on air.
    Failed,
    /// The show the stop was held to is over or another one is the room's:
    /// nothing was ended.
    Gone,
}

/// Active talk-show livestream session id (`talkShowSessionRef.current` with
/// `streamUrl` live): `show.id` while the room's platform legs are on air.
pub(crate) fn talk_show_live_session_id(status: Option<&CloudStatus>) -> Option<String> {
    let status = status?;
    let live = status
        .room
        .as_ref()
        .and_then(|room| room.get("live"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !live {
        return None;
    }
    status
        .show
        .as_ref()
        .map(|show| show.id.clone())
        .filter(|id| !id.is_empty())
}

/// What one connection's rejoin needs from the Studio (`runAutoRejoin`'s
/// callbacks).
struct RejoinIo<'a, B: StudioBackend> {
    studio: &'a Studio<B>,
    generation: u64,
    /// The resume's answer, for the commit after it.
    resumed: Option<CloudStatus>,
}

impl<B: StudioBackend> RejoinIo<'_, B> {
    async fn ask(&mut self, method: &'static str) -> anyhow::Result<(Value, TalkShowFacts)> {
        let answer = self
            .studio
            .backend
            .livestream_request(method, Value::Null)
            .await
            .map_err(|error| anyhow::anyhow!(error.message))?;
        let facts = serde_json::from_value::<TalkShowFacts>(answer.clone())?;
        Ok((answer, facts))
    }
}

impl<B: StudioBackend> AutoRejoinIo for RejoinIo<'_, B> {
    async fn read_status(&mut self) -> anyhow::Result<TalkShowFacts> {
        let (answer, facts) = self.ask(STATUS).await?;
        // `onStatus`: each status the backend answered, for the Studio to
        // show (never one a newer connection overtook).
        if !self.cancelled()
            && let Some(status) = CloudStatus::from_value(&answer)
        {
            self.studio.commit_cloud(status).await;
        }
        Ok(facts)
    }

    async fn resume(&mut self) -> anyhow::Result<TalkShowFacts> {
        let generation = self.generation;
        self.studio.edit_cloud(|state| {
            state.auto_resumed = Some(generation);
            false
        });
        let (answer, facts) = self.ask(ROOM_RESUME).await?;
        self.resumed = CloudStatus::from_value(&answer);
        Ok(facts)
    }

    async fn sleep(&mut self, ms: u64) {
        tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
    }

    fn cancelled(&self) -> bool {
        self.studio.lock().bootstrap_generation != self.generation
    }

    fn on_reconnecting(&mut self) {
        self.studio.edit_cloud(|state| {
            let changed = !state.talk_rejoining;
            state.talk_rejoining = true;
            changed
        });
    }
}

/// Clears `recording_stop_pending` however the stop ends, a dropped future
/// included.
struct RecordingStopPending<'a>(&'a watch::Sender<CloudState>);

impl Drop for RecordingStopPending<'_> {
    fn drop(&mut self) {
        self.0
            .send_if_modified(|state| std::mem::take(&mut state.recording_stop_pending));
    }
}

/// `here`: this computer is on air, not waiting for a device.
fn on_air_here(status: Option<&CloudStatus>) -> bool {
    status
        .and_then(|status| status.on_air.as_ref())
        .is_some_and(|on_air| on_air.this_device && !on_air.waiting)
}

/// `checkCloudShow`'s gate: a clock set back never blocks the check.
pub fn cloud_check_due(checked_at_ms: u64, now_ms: u64) -> bool {
    now_ms < checked_at_ms || now_ms - checked_at_ms >= CHECK_INTERVAL_MS
}

impl<B: StudioBackend> Studio<B> {
    pub fn cloud(&self) -> watch::Receiver<CloudState> {
        self.cloud_tx.subscribe()
    }

    pub fn cloud_now(&self) -> CloudState {
        self.cloud_tx.borrow().clone()
    }

    /// Reads the cloud state in place, without the clone `cloud_now` makes
    /// (the whole status, the gallery seeds included). For readers on a
    /// timer or a frame loop. `read` must not edit the cloud: the watch
    /// stays borrowed while it runs.
    pub fn with_cloud<R>(&self, read: impl FnOnce(&CloudState) -> R) -> R {
        read(&self.cloud_tx.borrow())
    }

    fn edit_cloud(&self, edit: impl FnOnce(&mut CloudState) -> bool) {
        if self.cloud_tx.send_if_modified(edit) {
            // Plan 267 P1: the remotes' `room` block follows the status.
            self.note_remote_room();
        }
    }

    /// `cloudUploadPlan(captureConfig)`: the section's upload line.
    pub fn cloud_upload_plan(&self) -> Option<UploadPlan> {
        cloud_outputs::cloud_upload_plan(&self.snapshot().settings.capture_doc)
    }

    /// `cloudTestOutputs(captureConfig)`: what Test pushes.
    pub fn cloud_test_outputs(&self) -> Vec<CloudTestOutput> {
        cloud_outputs::cloud_test_outputs(&self.snapshot().settings.capture_doc)
    }

    /// `commitCloudStatus`: a hand-off (`stoppedBy` new) latches the ids it
    /// stopped, sent before the session stops so its stop completes nothing,
    /// and drops the session's platform owner; this computer back on air
    /// (Continue here) ends the latch. A show that ended (not handed off,
    /// no stop running) gives its owner back to be settled; while a stop runs
    /// the show waits in `ended_show` for that stop.
    fn commit_cloud_status(&self, next: CloudStatus) -> Option<Owner> {
        let (recording_session, generation) = {
            let inner = self.lock();
            (
                inner.session.status().session_id.clone(),
                inner.bootstrap_generation,
            )
        };
        // `heldRoomRef`: the room this app has open, under this connection.
        let open_show = next
            .show
            .as_ref()
            .map(|show| show.id.clone())
            .filter(|id| !id.is_empty() && room_open(&next));
        let mut latched = None;
        let mut ends_now = false;
        self.edit_cloud(|state| {
            let previous = state.status.take();
            let stopped_before = previous
                .as_ref()
                .is_some_and(|previous| previous.stopped_by.is_some());
            if next.stopped_by.is_some() && !stopped_before {
                state.handed_off = [
                    next.session_id.clone(),
                    recording_session,
                    next.show.as_ref().map(|show| show.id.clone()),
                ]
                .into_iter()
                .flatten()
                .filter(|id| !id.is_empty())
                .collect();
                latched = Some(state.handed_off.clone());
            } else if on_air_here(Some(&next)) && !on_air_here(previous.as_ref()) {
                state.handed_off.clear();
            }
            if let Some(ended) = cloud_terminal_owner(previous.as_ref(), &next) {
                state.ended_show = Some(ended);
                ends_now = true;
            } else if state.ended_show.is_some()
                && state.ended_show == talk_show_live_session_id(Some(&next))
            {
                // On air again: nothing of it is due.
                state.ended_show = None;
            }
            if state
                .ended_show
                .as_ref()
                .is_some_and(|id| state.handed_off.contains(id))
            {
                state.ended_show = None;
            }
            match open_show {
                Some(show) => state.held_room = Some((show, generation)),
                // Closed, ended or taken over under the connection that held
                // it: nothing is owed to a later restart.
                None => {
                    if state
                        .held_room
                        .as_ref()
                        .is_some_and(|(_, held)| *held == generation)
                    {
                        state.held_room = None;
                    }
                }
            }
            state.status = Some(next);
            true
        });
        if let Some(handed_off) = latched {
            self.platform.drop_handed_off(&handed_off);
        }
        // Read after the edit: a stop that ends now finds the show above, or
        // this does, never neither.
        if self.lock().session.stop_pending() {
            return None;
        }
        if ends_now {
            // The show's end moves the run on, whoever owns it by now.
            self.platform.next_run();
        }
        self.claim_ended_show()
    }

    /// The owner of the show a status ended, for whoever settles it. It can
    /// be taken up late (after a stop), when a Go Live that waited for the
    /// stop has settled that owner itself: then nothing is due, and that Go
    /// Live's run goes on.
    fn claim_ended_show(&self) -> Option<Owner> {
        let mut ended = None;
        self.edit_cloud(|state| {
            ended = state.ended_show.take();
            false
        });
        self.platform.claim_ended(&ended?)
    }

    /// The end of a stop: the platform cleanup of a show that ended while it
    /// ran, unless the stop did it. Without this the show's broadcasts would
    /// stay up until the next start.
    pub(super) async fn settle_show_ended_meanwhile(&self) {
        if let Some(owner) = self.claim_ended_show() {
            self.settle_cloud_terminal(owner).await;
        }
    }

    /// Whether a status heard since this stop began ended the show `show`.
    fn show_ended_meanwhile(&self, show: &str) -> bool {
        self.with_cloud(|state| state.ended_show.as_deref() == Some(show))
    }

    /// The stop completes the show `show` itself.
    async fn complete_stopped_show(&self, show: &str) {
        self.edit_cloud(|state| {
            state.ended_show.take_if(|ended| ended == show);
            false
        });
        self.complete_talk_show_after_legs_end(show).await;
    }

    /// `commitCloudStatus`, then the ended show's platform cleanup.
    pub(super) async fn commit_cloud(&self, next: CloudStatus) {
        let holds_camera = room_holds_camera(&next);
        let open = room_open(&next);
        self.feed_dashboard_cloud(&next);
        let owner = self.commit_cloud_status(next);
        self.set_clips_room_state(holds_camera, open);
        if let Some(owner) = owner {
            self.settle_cloud_terminal(owner).await;
        }
    }

    /// The status once per connection; an older backend has no cloud.
    pub(super) async fn read_cloud(&self) {
        if let Ok(status) = self.cloud_request(STATUS, Value::Null).await {
            self.commit_cloud(status).await;
        }
    }

    /// The show whose room an earlier connection held and this one was not
    /// asked to resume yet (`held.client !== client && autoResumedRef.current
    /// !== client`): the rejoin's work.
    pub(super) fn talk_room_rejoin_due(&self) -> Option<(String, u64)> {
        let generation = self.lock().bootstrap_generation;
        let state = self.cloud_tx.borrow();
        match &state.held_room {
            Some((show, held)) if *held != generation && state.auto_resumed != Some(generation) => {
                Some((show.clone(), generation))
            }
            _ => None,
        }
    }

    /// Back in the room by itself after a backend restart: a restarted
    /// backend takes the host out of the room and holds the show as
    /// resumable until someone asks for it. This asks, once per connection,
    /// when the room it had open is still this computer's
    /// (`auto_rejoin_decision`); the resume it sends is the one the notice's
    /// button sends. [`Studio::drive`] runs it beside the events, and a
    /// newer connection's attempt replaces (drops) it.
    pub(super) async fn rejoin_talk_room(&self) {
        let Some((show_id, generation)) = self.talk_room_rejoin_due() else {
            return;
        };
        let _rejoining = TalkRejoining(&self.cloud_tx);
        let mut io = RejoinIo {
            studio: self,
            generation,
            resumed: None,
        };
        let outcome = run_auto_rejoin(&AutoRejoinHeld { show_id }, &mut io).await;
        let resumed = io.resumed.take();
        match outcome {
            AutoRejoinOutcome::Cancelled => {}
            AutoRejoinOutcome::Resumed(_) => {
                self.edit_cloud(|state| std::mem::take(&mut state.talk_rejoining));
                if let Some(status) = resumed {
                    self.commit_cloud(status).await;
                }
            }
            ended => {
                // Whatever ended it, this room is not asked for again by
                // itself.
                self.edit_cloud(|state| {
                    if state
                        .held_room
                        .as_ref()
                        .is_some_and(|(_, held)| *held != generation)
                    {
                        state.held_room = None;
                    }
                    std::mem::take(&mut state.talk_rejoining)
                });
                if let AutoRejoinOutcome::Failed(failure) = ended {
                    let reason = match failure {
                        AutoRejoinFailure::Unconfirmed => {
                            "the show was not confirmed as this computer's".to_string()
                        }
                        AutoRejoinFailure::ResumeFailed(reason) => {
                            reason.unwrap_or_else(|| "the resume failed".to_string())
                        }
                    };
                    self.config.logger.warn(format!(
                        "[talk-show] could not rejoin the room by itself: {reason}"
                    ));
                }
            }
        }
    }

    pub(super) async fn handle_cloud_event(&self, event: &str, payload: &Value) -> bool {
        if event != CHANGED_EVENT {
            return false;
        }
        match CloudStatus::from_value(payload) {
            Some(status) => self.commit_cloud(status).await,
            None => self
                .config
                .logger
                .warn(format!("Studio: \"{CHANGED_EVENT}\" did not read.")),
        }
        true
    }

    pub(super) async fn cloud_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<CloudStatus, RpcError> {
        let answer = self.backend.livestream_request(method, params).await?;
        CloudStatus::from_value(&answer).ok_or_else(|| {
            RpcError::new(method, "unreadable", "Videorc Cloud's answer did not read.")
        })
    }

    /// `cloud.show.legs.end`: the status, and the show whose livestream it
    /// ended. That one can have left the status by then, and a status that
    /// names another show also answers a stop that sent nothing.
    async fn request_legs_end(
        &self,
        params: Value,
    ) -> Result<(CloudStatus, Option<String>), RpcError> {
        let answer = self
            .backend
            .livestream_request(SHOW_LEGS_END, params)
            .await?;
        let status = CloudStatus::from_value(&answer).ok_or_else(|| {
            RpcError::new(
                SHOW_LEGS_END,
                "unreadable",
                "Videorc Cloud's answer did not read.",
            )
        })?;
        let ended = answer["endedShowId"].as_str().map(str::to_string);
        Ok((status, ended))
    }

    /// `toastUserError(error, context, { id: CLOUD_TOAST_ID })`.
    pub(super) fn toast_cloud_error(
        &self,
        error: &RpcError,
        action: &'static str,
        object: &'static str,
    ) {
        let connected = self.is_connected();
        if let Some(NoticeCommand::Show(mut notice)) =
            backend_error_toast(error, connected, UserErrorContext { action, object })
        {
            notice.id = Some(CLOUD_TOAST_ID.to_string());
            self.post_press_answers(vec![NoticeCommand::Show(notice)]);
        }
    }

    /// An action that answers with the status: committed, or its error
    /// toasted.
    async fn cloud_action(
        &self,
        method: &'static str,
        params: Value,
        action: &'static str,
        object: &'static str,
    ) {
        match self.cloud_request(method, params).await {
            Ok(status) => self.commit_cloud(status).await,
            Err(error) => self.toast_cloud_error(&error, action, object),
        }
    }

    /// `setCloudSettings`: a `CloudSettingsPatch` (`enabled`,
    /// `holdMaxSeconds`, `holdImageScreenId`).
    pub async fn set_cloud_settings(&self, patch: Value) {
        self.cloud_action(SETTINGS_SET, patch, "save", "the Videorc Cloud setting")
            .await;
    }

    /// `refreshCloudAllowance`: silent; the section keeps the hours it last
    /// had, and signed out says so itself.
    pub async fn refresh_cloud_allowance(&self) {
        if let Ok(status) = self.cloud_request(ALLOWANCE_REFRESH, Value::Null).await {
            self.commit_cloud(status).await;
        }
    }

    /// `announceCloud`'s `cloud.announce.seen` (plan 222 U1): the notice
    /// showed, so the backend forgets it for this account. Silent: a failure
    /// asks again on the next launch.
    pub async fn cloud_announce_seen(&self) {
        if let Ok(status) = self.cloud_request(ANNOUNCE_SEEN, Value::Null).await {
            self.commit_cloud(status).await;
        }
    }

    /// `endCloudShow`.
    pub async fn end_cloud_show(&self) {
        self.cloud_action(SHOW_END, Value::Null, "end", "the stream on Videorc Cloud")
            .await;
    }

    /// `endTalkShowLivestream` (plan 247 D4, `lib/talk-show-end.ts`): in a live
    /// talk show, end X broadcasts while the feed is live, call
    /// `cloud.show.legs.end`, verify `room.live == false`, and only then
    /// complete YouTube broadcasts and release saved X preparations. A failed
    /// or unconfirmed leg stop completes nothing and leaves the platform owner
    /// intact for retry.
    ///
    /// `expected` holds it to that show (a stop named for one, or one that
    /// runs after another one's, plan 265): another show is left on air, with
    /// no toast, and the backend holds it to that show too, since our status
    /// can lag a show it has already moved on from.
    pub(super) async fn end_talk_show_livestream(&self, expected: Option<&str>) -> TalkShowEnd {
        let state = self.cloud_now();
        let live = talk_show_live_session_id(state.status.as_ref());
        if expected.is_some() && live.as_deref() != expected {
            return TalkShowEnd::Gone;
        }
        let Some(session_id) = live else {
            return TalkShowEnd::Failed;
        };
        if state.handed_off.contains(&session_id) {
            return TalkShowEnd::Failed;
        }
        self.platform.next_run();
        self.end_x_for_talk_show(&session_id).await;
        if self.cloud_now().handed_off.contains(&session_id) {
            self.post_press_answers(vec![NoticeCommand::Show(
                ToastRequest::error("Couldn't end the livestream")
                    .description("The show continues on another device.")
                    .id(CLOUD_TOAST_ID)
                    .finish(),
            )]);
            return TalkShowEnd::Failed;
        }
        let params = expected.map_or(Value::Null, |show| json!({ "showId": show }));
        let (ended, ended_show) = match self.request_legs_end(params).await {
            Ok(answer) => answer,
            Err(error) => {
                // The show ended, or its legs went down with its room still
                // open, while the request was out, and only the answer was
                // lost: not a failed stop.
                let now = self.cloud_now().status;
                let gone = expected.is_some_and(|show| show_gone(now.as_ref(), show));
                let over = self.show_ended_meanwhile(&session_id)
                    || now.is_some_and(|now| show_over(state.status.as_ref(), &now, &session_id));
                if gone || over {
                    self.config.logger.warn(format!(
                        "Studio: \"{SHOW_LEGS_END}\" failed for a show that is over ({}).",
                        error.message
                    ));
                    if over {
                        self.complete_stopped_show(&session_id).await;
                    }
                    return if gone {
                        TalkShowEnd::Gone
                    } else {
                        TalkShowEnd::Ended
                    };
                }
                self.toast_cloud_error(&error, "end", "the livestream");
                return TalkShowEnd::Failed;
            }
        };
        // While the status still holds the show, it says whether its legs are
        // down; once it has left, only the answer's own word for it does.
        let legs_stopped =
            if ended.show.as_ref().map(|show| show.id.as_str()) == Some(session_id.as_str()) {
                ended
                    .room
                    .as_ref()
                    .and_then(|room| room.get("live"))
                    .and_then(Value::as_bool)
                    == Some(false)
            } else {
                ended_show.as_deref() == Some(session_id.as_str())
            };
        if !legs_stopped && expected.is_some_and(|show| show_gone(Some(&ended), show)) {
            // While a stop runs, a status that ends its show leaves the
            // show's cleanup to it (`commit_cloud_status`). Read against the
            // status from before the request: the event that ended the show
            // can land ahead of this answer.
            let over = show_over(state.status.as_ref(), &ended, &session_id);
            self.commit_cloud(ended).await;
            if over || self.show_ended_meanwhile(&session_id) {
                self.complete_stopped_show(&session_id).await;
            }
            return TalkShowEnd::Gone;
        }
        let holds_camera = room_holds_camera(&ended);
        let open = room_open(&ended);
        self.feed_dashboard_cloud(&ended);
        let terminal = self.commit_cloud_status(ended);
        self.set_clips_room_state(holds_camera, open);
        if !legs_stopped {
            if let Some(owner) = terminal {
                self.platform.retain(owner);
            }
            self.post_press_answers(vec![NoticeCommand::Show(
                ToastRequest::error("Couldn't end the livestream")
                    .description("The cloud livestream has not stopped.")
                    .id(CLOUD_TOAST_ID)
                    .finish(),
            )]);
            return TalkShowEnd::Failed;
        }
        if let Some(owner) = terminal {
            if let Err(message) = self.settle_claimed_owner_with_skip_x(owner, true).await {
                self.report_still_settling(&message);
            }
        } else {
            self.complete_stopped_show(&session_id).await;
        }
        TalkShowEnd::Ended
    }

    /// `handOffCloudShow` (plan 243 C5): true when this computer stopped
    /// feeding, so a leaving app may go. An answer videorc.com did not
    /// confirm is still a hand-off, said once; only an error keeps the app.
    pub async fn hand_off_cloud_show(&self) -> bool {
        match self
            .backend
            .livestream_request(SHOW_HAND_OFF, Value::Null)
            .await
        {
            Ok(answer) => {
                if !answer["confirmed"].as_bool().unwrap_or(false) {
                    self.post_press_answers(vec![NoticeCommand::Show(
                        ToastRequest::info(HAND_OFF_UNCONFIRMED)
                            .id(CLOUD_TOAST_ID)
                            .finish(),
                    )]);
                }
                true
            }
            Err(error) => {
                self.toast_cloud_error(&error, "continue on another device", "");
                false
            }
        }
    }

    /// `checkCloudShow` (plan 243 D10): on focus, a show live from another
    /// device, at most once per 10 s. The caller skips it while this
    /// computer is live.
    pub async fn check_cloud_show(&self, now_ms: u64) {
        let mut due = false;
        self.edit_cloud(|state| {
            due = cloud_check_due(state.checked_at_ms, now_ms);
            if due {
                state.checked_at_ms = now_ms;
            }
            false
        });
        if due {
            let _ = self
                .backend
                .livestream_request(SHOW_CHECK, Value::Null)
                .await;
        }
    }

    /// `runCloudTest`: the row shows the result; only a refused click
    /// toasts.
    pub async fn run_cloud_test(&self) {
        let outputs = self.cloud_test_outputs();
        self.cloud_action(
            SELFTEST_RUN,
            json!({ "outputs": outputs }),
            "test",
            "Videorc Cloud",
        )
        .await;
    }

    /// `talkShow.stopCloudRecording`: Record's Stop recording while the room
    /// is open (`stopOutput('recording')` in a talk show). True once the
    /// answer says this show's cloud recording stopped.
    ///
    /// As in Electron, a stop that did not happen (not recording, the show
    /// handed off, an error or an answer that still records) ends on one
    /// toast under the cloud's id: "Couldn't stop the cloud recording". A
    /// click while the request is out does nothing.
    pub async fn stop_cloud_recording(&self) -> bool {
        self.stop_cloud_recording_of(None, None).await
    }

    /// [`Self::stop_cloud_recording`] for the show `expected` names and its
    /// recording `run` (`CloudStatus.recording.run`), when the caller saw
    /// them (the menu bar item's click): another show's recording, or a later one of the
    /// same show, is left alone, with no toast (the click was for one that
    /// ended).
    pub async fn stop_cloud_recording_of(
        &self,
        expected: Option<String>,
        run: Option<CloudRecordingRun>,
    ) -> bool {
        let mut waiting = false;
        let mut other = false;
        let mut began = false;
        let mut show_id = None;
        self.edit_cloud(|state| {
            if state.recording_stop_pending {
                waiting = true;
                return false;
            }
            show_id = state
                .status
                .as_ref()
                .and_then(|status| status.show.as_ref())
                .map(|show| show.id.clone())
                .filter(|id| !id.is_empty());
            if expected.is_some() && show_id != expected
                || recording_replaced(state.status.as_ref(), run)
            {
                other = true;
                return false;
            }
            began = cloud_recording_active(state.status.as_ref())
                && show_id
                    .as_ref()
                    .is_some_and(|id| !state.handed_off.contains(id));
            state.recording_stop_pending = began;
            began
        });
        if waiting || other {
            return false;
        }
        if !began {
            self.toast_recording_not_stopped();
            return false;
        }
        let _pending = RecordingStopPending(&self.cloud_tx);
        // A named recording goes with the request, so the backend stops only
        // it: our status can lag one the backend has already moved on from.
        let params = match (&expected, run) {
            (Some(show), Some(run)) => json!({ "showId": show, "recordingRun": run }),
            (Some(show), None) => json!({ "showId": show }),
            (None, _) => Value::Null,
        };
        let stopped = match self.cloud_request(RECORDING_STOP, params).await {
            Ok(status) => {
                let answered_show = status.show.as_ref().map(|show| show.id.clone());
                let stopped = answered_show == show_id && !cloud_recording_active(Some(&status));
                let gone = expected
                    .as_deref()
                    .is_some_and(|expected| show_gone(Some(&status), expected))
                    || recording_replaced(Some(&status), run);
                self.commit_cloud(status).await;
                // The backend sent nothing because the click's recording is
                // gone (another show or recording, or its room closed while
                // the cloud ended it, the status still naming it): not a
                // failed stop.
                if !stopped && gone {
                    return false;
                }
                stopped
            }
            Err(error) => {
                self.config.logger.warn(format!(
                    "Studio: \"{RECORDING_STOP}\" failed ({}).",
                    error.message
                ));
                // Nothing was stopped either way, but when the show ended while
                // the stop was out, or another recording runs by now, the
                // request failed with it: no toast.
                let now = self.cloud_now().status;
                let gone = expected
                    .as_deref()
                    .is_some_and(|expected| show_gone(now.as_ref(), expected))
                    || recording_replaced(now.as_ref(), run);
                if !gone {
                    self.toast_recording_not_stopped();
                }
                return false;
            }
        };
        if !stopped {
            self.toast_recording_not_stopped();
        }
        stopped
    }

    /// `onError(new Error('The cloud recording has not stopped.'), …)`: the
    /// generic reason, under the cloud's id.
    fn toast_recording_not_stopped(&self) {
        let error = RpcError::new(
            RECORDING_STOP,
            "not-stopped",
            "The cloud recording has not stopped.",
        );
        if let Some(command) = toast_user_error(
            Failure::Rpc(&error),
            STOP_THE_CLOUD_RECORDING,
            CLOUD_TOAST_ID,
        ) {
            // Only Record's Stop (a press) asks: its answer pops (W189).
            self.post_press_answers(vec![command]);
        }
    }

    /// `cloud.room.open` (Guests ⌘7).
    ///
    /// Plan 249 S17 (`talkShowOutputs`): the room opens with the outputs
    /// `talk_show_output_plan` decides from the saved settings, and a plan
    /// with a problem refuses before anything is created, toasted like any
    /// refusal.
    pub async fn open_talk_room(&self, title: Option<String>, platforms: Vec<String>) {
        let plan = crate::livestream::talk_show_outputs::talk_show_output_plan(
            &self.snapshot().settings.capture_doc,
        );
        if let Some(problem) = plan.problem {
            // The plan's problem is already Videorc's sentence.
            let failure = Failure::Sentence {
                text: &problem,
                warning: false,
            };
            let context = UserErrorContext {
                action: "open",
                object: "the room",
            };
            if let Some(command) = toast_user_error(failure, context, CLOUD_TOAST_ID) {
                // Only Guests' Open room (a press) asks (W189).
                self.post_press_answers(vec![command]);
            }
            return;
        }
        let mut params = json!({ "platforms": platforms, "outputs": plan.outputs });
        if let Some(title) = title.filter(|t| !t.trim().is_empty()) {
            params["title"] = json!(title);
        }
        // The Clips ring steps aside first, held off until the open is
        // answered (`talkShowClipsStepAside`).
        let _ring_held = self.clips_step_aside_for_room().await;
        self.cloud_action("cloud.room.open", params, "open", "the room")
            .await;
    }

    /// `talkShow.resumeRoom` (plan 224 C-G8): the Studio's Resume notice for
    /// a talk show rejoins its room (`cloud.room.resume`). No local session
    /// starts, so no local source can block it.
    pub async fn resume_talk_room(&self) {
        self.cloud_action("cloud.room.resume", Value::Null, "resume", "the show")
            .await;
    }

    /// `cloud.room.close`.
    pub async fn close_talk_room(&self) {
        self.cloud_action("cloud.room.close", Value::Null, "close", "the room")
            .await;
    }

    /// Gallery/smoke only: commit a synthetic talk-show `CloudStatus` and
    /// optional room media (plan 260 C4). No LiveKit, X or YouTube.
    ///
    /// Room media is written **before** the status commit so the host's
    /// cloud watch applies tiles / camera-off on the same open pulse (a
    /// media-after-commit race left open/screens/host-camera-off identical).
    pub async fn seed_gallery_show_stage(
        &self,
        kind: crate::studio::gallery_show_stage::GalleryShowStage,
    ) {
        let status = crate::studio::gallery_show_stage::gallery_cloud_status(kind);
        let media = crate::studio::gallery_show_stage::gallery_room_media(kind);
        let presentation = crate::studio::gallery_show_stage::gallery_room_presentation(kind);
        let portrait =
            crate::studio::gallery_show_stage::gallery_portrait_identity(kind).map(str::to_string);
        let graphics = crate::studio::gallery_show_stage::gallery_room_graphics(kind);
        let avatar = crate::studio::gallery_show_stage::gallery_room_avatar(kind);
        self.edit_cloud(|state| {
            let changed = state.gallery_room_media != media
                || state.gallery_room_presentation != presentation
                || state.gallery_portrait != portrait;
            state.gallery_room_media = media;
            state.gallery_room_presentation = presentation;
            state.gallery_portrait = portrait;
            let changed = changed || state.gallery_room_graphics != graphics;
            state.gallery_room_graphics = graphics;
            let changed = changed || state.gallery_room_avatar != avatar;
            state.gallery_room_avatar = avatar;
            changed
        });
        self.commit_cloud(status).await;
    }

    /// `cloud.room.invite.rotate`.
    pub async fn rotate_talk_invite(&self) {
        self.cloud_action(
            "cloud.room.invite.rotate",
            Value::Null,
            "make",
            "a new link",
        )
        .await;
    }

    /// `cloud.room.door.set`.
    pub async fn set_talk_door(&self, open: bool) {
        self.cloud_action(
            "cloud.room.door.set",
            json!({ "open": open }),
            "change",
            "the door",
        )
        .await;
    }

    /// Plan 267 G2: `cloud.room.guestChannels.set`, the host's "Guests can
    /// stream the show to their channels".
    pub async fn set_talk_guest_channels(&self, enabled: bool) {
        self.cloud_action(
            "cloud.room.guestChannels.set",
            json!({ "enabled": enabled }),
            "change",
            "guest channels",
        )
        .await;
    }

    /// `cloud.guest.decide` (`let-in` / `decline`).
    pub async fn decide_talk_guest(&self, request_id: &str, decision: &str) {
        let action = if decision == "let-in" {
            "let the guest in"
        } else {
            "decline the guest"
        };
        self.cloud_action(
            "cloud.guest.decide",
            json!({ "requestId": request_id, "decision": decision }),
            action,
            "",
        )
        .await;
    }

    /// `cloud.guest.act` (mute / unmute / remove / ban / rename /
    /// allow-screen-share / disallow-screen-share). True once the web
    /// answers; false when toasted.
    pub async fn act_talk_guest(&self, guest_id: &str, action: &str, name: Option<String>) -> bool {
        let mut params = json!({ "guestId": guest_id, "action": action });
        if let Some(name) = name.filter(|n| !n.is_empty()) {
            params["name"] = json!(name);
        }
        let (verb, object) = match action {
            "mute" => ("mute", "the guest"),
            "unmute" => ("unmute", "the guest"),
            "remove" => ("remove", "the guest"),
            "ban" => ("ban", "the guest"),
            "rename" => ("rename", "the guest"),
            "allow-screen-share" => ("allow", "screen sharing"),
            "disallow-screen-share" => ("stop", "screen sharing"),
            // Plan 267 G2: end a guest's own channel.
            "stop-channel" => ("stop", "their channel"),
            _ => ("change", "the guest"),
        };
        match self.cloud_request("cloud.guest.act", params).await {
            Ok(status) => {
                self.commit_cloud(status).await;
                true
            }
            Err(error) => {
                self.toast_cloud_error(&error, verb, object);
                false
            }
        }
    }
}

/// Whether the show `expected` names is gone from `status`: another show is
/// the room's, or its room has closed. A room still closing is not gone (a
/// Close that fails opens it again), nor is one another device took over:
/// that show runs on. Pure.
fn show_gone(status: Option<&CloudStatus>, expected: &str) -> bool {
    let show = status
        .and_then(|status| status.show.as_ref())
        .map(|show| show.id.as_str());
    if show != Some(expected) {
        return true;
    }
    talk_show_room(status).phase == "closed"
        && status.is_some_and(|status| status.stopped_by.is_none())
}

/// Whether the recording running in `status` is known to be another than
/// `run` ([`CloudRecordingRun::is_another_than`]). Unknown on either side is
/// not. Pure.
fn recording_replaced(status: Option<&CloudStatus>, run: Option<CloudRecordingRun>) -> bool {
    let room = talk_show_room(status);
    room.recording
        && run
            .zip(room.recording_run)
            .is_some_and(|(meant, runs)| runs.is_another_than(meant))
}

/// Whether `now` says the show `show`, on air in `before`, ended, so its
/// platform cleanup is due. Pure.
fn show_over(before: Option<&CloudStatus>, now: &CloudStatus, show: &str) -> bool {
    cloud_terminal_owner(before, now).as_deref() == Some(show)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn a_show_is_gone_once_another_holds_the_room_or_its_room_has_closed() {
        let status = |value: serde_json::Value| -> CloudStatus {
            serde_json::from_value(value).expect("a cloud status")
        };
        let open = status(json!({
            "phase": "live", "show": { "id": "a", "kind": "talk" },
            "room": { "phase": "open" }, "recording": { "active": true }
        }));
        assert!(!show_gone(Some(&open), "a"));
        assert!(show_gone(Some(&open), "b"), "another show holds the room");
        let closing = status(json!({
            "phase": "live", "show": { "id": "a", "kind": "talk" },
            "room": { "phase": "closing" }, "recording": { "active": true }
        }));
        assert!(
            !show_gone(Some(&closing), "a"),
            "a failed Close opens it again"
        );
        let closed = status(json!({
            "phase": "live", "show": { "id": "a", "kind": "talk" },
            "recording": { "active": true }
        }));
        assert!(show_gone(Some(&closed), "a"), "the room came down first");
        let taken_over = status(json!({
            "phase": "resumable", "show": { "id": "a", "kind": "talk" },
            "stoppedBy": "taken-over"
        }));
        assert!(!show_gone(Some(&taken_over), "a"), "it runs on elsewhere");
        assert!(show_gone(None, "a"));
    }
    use crate::studio::test_support::Silent;
    use crate::studio::{StopOrigin, StopOutcome, StopTarget, Studio, StudioConfig};

    #[test]
    fn the_focus_check_waits_ten_seconds_unless_the_clock_went_back() {
        assert!(cloud_check_due(0, 10_000));
        assert!(!cloud_check_due(10_000, 19_999));
        assert!(cloud_check_due(10_000, 20_000));
        assert!(cloud_check_due(10_000, 5_000));
    }

    struct TalkShowStopBackend {
        calls: Mutex<Vec<String>>,
        /// What each `cloud.show.legs.end` was sent with.
        legs_params: Mutex<Vec<Value>>,
        legs_answer: Mutex<Result<Value, RpcError>>,
        /// Holds that answer until the test lets go.
        legs_gate: tokio::sync::Mutex<()>,
    }

    impl TalkShowStopBackend {
        fn new(legs_answer: Result<Value, RpcError>) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                legs_params: Mutex::new(Vec::new()),
                legs_answer: Mutex::new(legs_answer),
                legs_gate: tokio::sync::Mutex::new(()),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl StudioBackend for TalkShowStopBackend {
        async fn health(&self) -> Result<videorc_protocol::BackendHealth, RpcError> {
            Silent.health().await
        }
        async fn devices(&self) -> Result<videorc_protocol::DeviceList, RpcError> {
            Silent.devices().await
        }
        async fn recording_status(&self) -> Result<videorc_protocol::RecordingStatus, RpcError> {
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
            params: videorc_protocol::StartSessionParams,
        ) -> Result<videorc_protocol::RecordingStatus, RpcError> {
            Silent.session_start(params).await
        }
        async fn session_stop(
            &self,
            params: videorc_protocol::SessionStopParams,
        ) -> Result<videorc_protocol::RecordingStatus, RpcError> {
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
        async fn livestream_request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
            self.calls.lock().unwrap().push(method.to_string());
            match method {
                SHOW_LEGS_END => {
                    self.legs_params.lock().unwrap().push(params);
                    let _let_go = self.legs_gate.lock().await;
                    self.legs_answer.lock().unwrap().clone()
                }
                crate::livestream::methods::X_END => Ok(json!({ "message": "X broadcast ended." })),
                crate::livestream::methods::YOUTUBE_TRANSITION => {
                    Ok(json!({ "lifecycleStatus": "complete" }))
                }
                _ => Err(RpcError::not_connected(method)),
            }
        }
    }

    fn live_talk_show_status(id: &str, live: bool, phase: &str) -> CloudStatus {
        CloudStatus::from_value(&json!({
            "show": { "id": id, "state": "live" },
            "room": { "phase": phase, "live": live }
        }))
        .expect("valid cloud status")
    }

    fn prepared_x_and_youtube_streaming() -> Value {
        json!({
            "targets": [
                {
                    "id": "x-1",
                    "platform": "x",
                    "authMode": "oauth",
                    "enabled": true,
                    "platformBroadcastId": "x-bc-1",
                    "accountId": "x-acct-1",
                    "status": { "state": "live", "message": "Live on X" }
                },
                {
                    "id": "yt-1",
                    "platform": "youtube",
                    "authMode": "oauth",
                    "enabled": true,
                    "platformBroadcastId": "yt-bc-1",
                    "accountId": "yt-acct-1",
                    "status": { "state": "live", "message": "Live on YouTube" }
                }
            ]
        })
    }

    fn connect_test_studio<B: StudioBackend>(studio: &Studio<B>) {
        studio.lock().connection = crate::studio::Connection::Connected { pid: 1 };
    }

    #[tokio::test]
    async fn with_cloud_reads_each_commit_in_place() {
        let studio = Studio::new(Arc::new(Silent), StudioConfig::default());
        let phase = |studio: &Studio<Silent>| {
            studio.with_cloud(|state| {
                state
                    .status
                    .as_ref()
                    .and_then(|status| status.room.as_ref())
                    .and_then(|room| room.get("phase"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        };
        assert_eq!(phase(&studio), None);
        studio
            .commit_cloud(live_talk_show_status("show-1", true, "open"))
            .await;
        assert_eq!(phase(&studio).as_deref(), Some("open"));
        assert_eq!(studio.with_cloud(CloudState::clone), studio.cloud_now());
        studio
            .commit_cloud(live_talk_show_status("show-1", false, "closed"))
            .await;
        assert_eq!(phase(&studio).as_deref(), Some("closed"));
    }

    #[tokio::test]
    async fn room_holds_camera_and_open_room_clip_target_follow_cloud_status() {
        let studio = Studio::new(Arc::new(Silent), StudioConfig::default());
        assert!(!studio.clip_available_now());
        assert!(!studio.lock().clips_facts(false, false).room_holds_camera);

        studio
            .commit_cloud(live_talk_show_status("show-1", false, "opening"))
            .await;
        assert!(studio.lock().clips_facts(false, false).room_holds_camera);
        assert!(!studio.clip_available_now());

        studio
            .commit_cloud(live_talk_show_status("show-1", true, "open"))
            .await;
        assert!(studio.lock().clips_facts(false, false).room_holds_camera);
        assert!(studio.clip_available_now());
        assert!(studio.clips_room_open());

        studio
            .commit_cloud(live_talk_show_status("show-1", false, "closed"))
            .await;
        assert!(!studio.lock().clips_facts(false, false).room_holds_camera);
        assert!(!studio.clip_available_now());
    }

    #[tokio::test]
    async fn end_talk_show_livestream_ends_x_then_legs_then_completes_youtube() {
        let backend = Arc::new(TalkShowStopBackend::new(Ok(json!({
            "show": { "id": "show-42", "state": "open" },
            "room": { "phase": "open", "live": false }
        }))));
        let studio = Studio::new(backend.clone(), StudioConfig::default());
        connect_test_studio(&studio);
        studio
            .commit_cloud(live_talk_show_status("show-42", true, "open"))
            .await;
        studio.platform.install(Owner {
            session_id: "show-42".into(),
            streaming: prepared_x_and_youtube_streaming(),
        });

        assert_eq!(
            studio.end_talk_show_livestream(None).await,
            TalkShowEnd::Ended
        );
        assert_eq!(
            backend.calls(),
            vec![
                crate::livestream::methods::X_END,
                SHOW_LEGS_END,
                crate::livestream::methods::YOUTUBE_TRANSITION,
            ]
        );
        assert!(studio.platform.claim("show-42").is_none());
    }

    #[tokio::test]
    async fn end_talk_show_livestream_skips_youtube_and_keeps_owner_when_legs_fail() {
        let backend = Arc::new(TalkShowStopBackend::new(Err(RpcError::new(
            SHOW_LEGS_END,
            "cloud-error",
            "Legs failed to stop",
        ))));
        let studio = Studio::new(backend.clone(), StudioConfig::default());
        connect_test_studio(&studio);
        studio
            .commit_cloud(live_talk_show_status("show-99", true, "open"))
            .await;
        studio.platform.install(Owner {
            session_id: "show-99".into(),
            streaming: prepared_x_and_youtube_streaming(),
        });

        assert_eq!(
            studio.end_talk_show_livestream(None).await,
            TalkShowEnd::Failed
        );
        assert_eq!(
            backend.calls(),
            vec![crate::livestream::methods::X_END, SHOW_LEGS_END]
        );
        // Owner stays intact so a retry still completes YouTube.
        assert!(studio.platform.claim("show-99").is_some());
    }

    #[tokio::test]
    async fn end_talk_show_livestream_does_nothing_for_handed_off_show() {
        let backend = Arc::new(TalkShowStopBackend::new(Ok(json!({
            "show": { "id": "show-77", "state": "open" },
            "room": { "phase": "open", "live": false }
        }))));
        let studio = Studio::new(backend.clone(), StudioConfig::default());
        studio
            .commit_cloud(live_talk_show_status("show-77", true, "open"))
            .await;
        studio.edit_cloud(|state| {
            state.handed_off.push("show-77".into());
            true
        });

        assert_eq!(
            studio.end_talk_show_livestream(None).await,
            TalkShowEnd::Failed
        );
        assert!(backend.calls().is_empty());
    }

    /// A Studio with the talk show "show-a" on air and its YouTube and X
    /// broadcasts prepared; `legs.end` answers `answer`.
    async fn show_a_on_air(
        answer: Result<Value, RpcError>,
    ) -> (Arc<TalkShowStopBackend>, Studio<TalkShowStopBackend>) {
        let backend = Arc::new(TalkShowStopBackend::new(answer));
        let studio = Studio::new(backend.clone(), StudioConfig::default());
        connect_test_studio(&studio);
        studio
            .commit_cloud(live_talk_show_status("show-a", true, "open"))
            .await;
        studio.platform.install(Owner {
            session_id: "show-a".into(),
            streaming: prepared_x_and_youtube_streaming(),
        });
        (backend, studio)
    }

    /// The menu bar's End livestream for "show-a", asked and answered.
    async fn confirm_end_of_show_a(studio: &Studio<TalkShowStopBackend>) -> bool {
        let target = Some(StopTarget::Show("show-a".to_string()));
        assert!(matches!(
            studio.request_stop_of(StopOrigin::MenuBar, target).await,
            StopOutcome::Confirm(_)
        ));
        studio.confirm_stop().await.0
    }

    #[tokio::test]
    async fn only_a_stop_held_to_a_show_names_it_to_the_backend() {
        let ended = json!({
            "show": { "id": "show-a", "state": "open" },
            "room": { "phase": "open", "live": false }
        });
        let (backend, studio) = show_a_on_air(Ok(ended.clone())).await;
        assert!(confirm_end_of_show_a(&studio).await);
        assert_eq!(
            *backend.legs_params.lock().unwrap(),
            [json!({ "showId": "show-a" })]
        );

        // The Studio's own button names nothing.
        let (backend, studio) = show_a_on_air(Ok(ended)).await;
        assert!(studio.stop().await);
        assert_eq!(*backend.legs_params.lock().unwrap(), [Value::Null]);
    }

    #[tokio::test]
    async fn a_confirmed_end_the_backend_finds_for_another_show_ends_nothing() {
        // Our status still reads "show-a"; the backend has moved on to
        // "show-b", sends nothing for the named show and answers its status.
        let (backend, studio) = show_a_on_air(Ok(json!({
            "show": { "id": "show-b", "state": "live" },
            "room": { "phase": "open", "live": true }
        })))
        .await;
        let mut notices = studio.notices();
        assert!(confirm_end_of_show_a(&studio).await, "not a failed stop");
        assert!(
            !backend
                .calls()
                .iter()
                .any(|method| method == crate::livestream::methods::YOUTUBE_TRANSITION),
            "nothing says show-a ended, so its broadcast is not completed"
        );
        assert!(studio.platform.claim("show-a").is_some());
        assert_eq!(
            talk_show_live_session_id(studio.cloud_now().status.as_ref()).as_deref(),
            Some("show-b"),
            "show-b reads on air at once"
        );
        while let Ok(command) = notices.try_recv() {
            let said = format!("{command:?}");
            assert!(!said.contains("Couldn't end"), "{said}");
        }
        assert!(!studio.snapshot().session.stop_pending);
    }

    #[tokio::test]
    async fn an_ended_show_is_completed_though_another_took_the_room_since() {
        // The runner ended "show-a", and "show-b" had the room by the time
        // the answer was read: only the answer's own word says so.
        let answer = json!({
            "show": { "id": "show-b", "state": "live" },
            "room": { "phase": "open", "live": true },
            "endedShowId": "show-a"
        });
        for named in [true, false] {
            let (backend, studio) = show_a_on_air(Ok(answer.clone())).await;
            let mut notices = studio.notices();
            assert!(if named {
                confirm_end_of_show_a(&studio).await
            } else {
                studio.stop().await
            });
            assert_eq!(
                backend.calls().last().map(String::as_str),
                Some(crate::livestream::methods::YOUTUBE_TRANSITION)
            );
            assert!(studio.platform.claim("show-a").is_none());
            assert_eq!(
                talk_show_live_session_id(studio.cloud_now().status.as_ref()).as_deref(),
                Some("show-b"),
                "show-b stays on air"
            );
            while let Ok(command) = notices.try_recv() {
                let said = format!("{command:?}");
                assert!(!said.contains("Couldn't end"), "{said}");
            }
        }
    }

    #[tokio::test]
    async fn a_confirmed_end_for_a_show_that_ended_meanwhile_still_completes_it() {
        // The show ended while the question was up: the stop in flight keeps
        // the status's own cleanup away, so this one does it.
        let (backend, studio) = show_a_on_air(Ok(json!({
            "phase": "off", "endReason": "host"
        })))
        .await;
        assert!(confirm_end_of_show_a(&studio).await);
        assert_eq!(
            backend.calls().last().map(String::as_str),
            Some(crate::livestream::methods::YOUTUBE_TRANSITION)
        );
        assert!(studio.platform.claim("show-a").is_none());
    }

    #[tokio::test]
    async fn an_end_overtaken_by_the_show_s_own_end_still_completes_it() {
        // The status that ended the show lands before the request's answer,
        // which is that status again, or the failure of a dropped socket.
        let over = json!({ "phase": "off", "endReason": "host" });
        let dropped = RpcError::new(SHOW_LEGS_END, "cloud-legs-end-failed", "Not connected");
        for answer in [Ok(over.clone()), Err(dropped)] {
            let (backend, studio) = show_a_on_air(answer).await;
            let gate = backend.legs_gate.lock().await;
            let mut end = std::pin::pin!(confirm_end_of_show_a(&studio));
            assert!(futures_util::poll!(end.as_mut()).is_pending());
            assert!(backend.calls().iter().any(|method| method == SHOW_LEGS_END));
            studio
                .commit_cloud(CloudStatus::from_value(&over).unwrap())
                .await;
            drop(gate);
            assert!(end.await);
            assert_eq!(
                backend.calls().last().map(String::as_str),
                Some(crate::livestream::methods::YOUTUBE_TRANSITION)
            );
            assert!(studio.platform.claim("show-a").is_none());
        }
    }

    #[tokio::test]
    async fn legs_already_down_complete_the_show_though_the_answer_was_lost() {
        // The runner says every leg is down, with the room still open, and
        // only then the request fails.
        let timed_out = RpcError::new(SHOW_LEGS_END, "cloud-legs-end-failed", "No answer");
        for named in [true, false] {
            let (backend, studio) = show_a_on_air(Err(timed_out.clone())).await;
            let mut notices = studio.notices();
            let gate = backend.legs_gate.lock().await;
            let mut end = std::pin::pin!(async {
                if named {
                    confirm_end_of_show_a(&studio).await
                } else {
                    studio.stop().await
                }
            });
            assert!(futures_util::poll!(end.as_mut()).is_pending());
            studio
                .commit_cloud(
                    CloudStatus::from_value(&json!({
                        "connected": true,
                        "show": { "id": "show-a", "state": "live" },
                        "room": { "phase": "open", "live": false }
                    }))
                    .unwrap(),
                )
                .await;
            drop(gate);
            assert!(end.await);
            assert_eq!(
                backend.calls().last().map(String::as_str),
                Some(crate::livestream::methods::YOUTUBE_TRANSITION)
            );
            assert!(studio.platform.claim("show-a").is_none());
            while let Ok(command) = notices.try_recv() {
                let said = format!("{command:?}");
                assert!(!said.contains("Couldn't end"), "{said}");
            }
        }
    }

    #[tokio::test]
    async fn a_show_that_ends_before_its_stop_reads_it_is_still_completed() {
        // The stop is marked and waits for the start lock; the show ends by
        // itself meanwhile, with or without another taking the room.
        for next in [false, true] {
            let (backend, studio) = show_a_on_air(Err(RpcError::not_connected("unused"))).await;
            let start = studio.start_lock.lock().await;
            let mut end = std::pin::pin!(confirm_end_of_show_a(&studio));
            assert!(futures_util::poll!(end.as_mut()).is_pending());
            assert!(studio.snapshot().session.stop_pending);
            studio
                .commit_cloud(
                    CloudStatus::from_value(&json!({ "phase": "off", "endReason": "host" }))
                        .unwrap(),
                )
                .await;
            if next {
                studio
                    .commit_cloud(live_talk_show_status("show-b", true, "open"))
                    .await;
            }
            drop(start);
            assert!(end.await);
            assert!(!backend.calls().iter().any(|method| method == SHOW_LEGS_END));
            assert!(
                backend
                    .calls()
                    .iter()
                    .any(|method| method == crate::livestream::methods::YOUTUBE_TRANSITION),
                "{:?}",
                backend.calls()
            );
            assert!(studio.platform.claim("show-a").is_none());
        }
    }

    #[tokio::test]
    async fn an_ended_show_settled_by_the_next_go_live_leaves_its_run_alone() {
        let (_backend, studio) = show_a_on_air(Err(RpcError::not_connected("unused"))).await;
        let ends = |studio: &Studio<_>| {
            studio.edit_cloud(|state| {
                state.ended_show = Some("show-a".to_string());
                false
            });
        };
        // The stop's own late cleanup takes the owner, and the run with it.
        let run = studio.platform.run();
        ends(&studio);
        let owner = studio.claim_ended_show().expect("show-a's owner");
        assert_eq!(studio.platform.run(), run + 1);
        // A Go Live that waited for the stop has settled it already, and is
        // activating its own broadcasts.
        drop(owner);
        let run = studio.platform.run();
        ends(&studio);
        studio.settle_show_ended_meanwhile().await;
        assert_eq!(studio.platform.run(), run);
        assert!(studio.platform.begin_mutation(Some("next"), run).is_some());
    }

    #[tokio::test]
    async fn an_end_for_a_show_another_device_took_over_is_not_a_success() {
        // Taken over while the request was out: the backend holds no room,
        // but the show is still on air from the other device.
        let (backend, studio) = show_a_on_air(Ok(json!({
            "phase": "resumable",
            "show": { "id": "show-a", "state": "live" },
            "stoppedBy": "taken-over"
        })))
        .await;
        let mut notices = studio.notices();
        assert!(!confirm_end_of_show_a(&studio).await);
        let mut said = Vec::new();
        while let Ok(command) = notices.try_recv() {
            said.push(format!("{command:?}"));
        }
        assert!(
            said.iter()
                .any(|line| line.contains("Couldn't end the livestream")),
            "{said:?}"
        );
        assert!(
            !backend
                .calls()
                .iter()
                .any(|method| method == crate::livestream::methods::YOUTUBE_TRANSITION)
        );
    }

    #[tokio::test]
    async fn an_end_for_a_show_no_longer_on_air_sends_nothing() {
        let (backend, studio) = show_a_on_air(Err(RpcError::not_connected(SHOW_LEGS_END))).await;
        studio
            .commit_cloud(live_talk_show_status("show-b", true, "open"))
            .await;
        assert_eq!(
            studio.end_talk_show_livestream(Some("show-a")).await,
            TalkShowEnd::Gone
        );
        assert!(backend.calls().is_empty());
    }

    #[tokio::test]
    async fn a_failed_end_of_the_named_show_is_still_a_failure() {
        let (_backend, studio) = show_a_on_air(Err(RpcError::new(
            SHOW_LEGS_END,
            "cloud-error",
            "Legs failed to stop",
        )))
        .await;
        assert_eq!(
            studio.end_talk_show_livestream(Some("show-a")).await,
            TalkShowEnd::Failed
        );
        assert!(
            studio.platform.claim("show-a").is_some(),
            "kept for a retry"
        );
    }

    /// Answers the ring's Stop with an idle status, refuses every cloud
    /// request, and records the order they were asked in.
    struct RoomOpenBackend {
        calls: Mutex<Vec<String>>,
    }

    impl StudioBackend for RoomOpenBackend {
        async fn health(&self) -> Result<videorc_protocol::BackendHealth, RpcError> {
            Silent.health().await
        }
        async fn devices(&self) -> Result<videorc_protocol::DeviceList, RpcError> {
            Silent.devices().await
        }
        async fn recording_status(&self) -> Result<videorc_protocol::RecordingStatus, RpcError> {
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
            params: videorc_protocol::StartSessionParams,
        ) -> Result<videorc_protocol::RecordingStatus, RpcError> {
            Silent.session_start(params).await
        }
        async fn session_stop(
            &self,
            _params: videorc_protocol::SessionStopParams,
        ) -> Result<videorc_protocol::RecordingStatus, RpcError> {
            self.calls.lock().unwrap().push("session.stop".to_string());
            Ok(crate::studio::session::initial_status())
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
        async fn livestream_request(
            &self,
            method: &str,
            _params: Value,
        ) -> Result<Value, RpcError> {
            self.calls.lock().unwrap().push(method.to_string());
            Err(RpcError::not_connected(method))
        }
    }

    #[tokio::test]
    async fn open_the_room_stops_the_clips_ring_first_and_holds_it_until_answered() {
        let backend = Arc::new(RoomOpenBackend {
            calls: Mutex::new(Vec::new()),
        });
        let studio = Studio::new(backend.clone(), StudioConfig::default());
        connect_test_studio(&studio);
        let run_the_ring = |studio: &Studio<RoomOpenBackend>| {
            let ring = videorc_protocol::RecordingStatus {
                state: videorc_protocol::RecordingState::Recording,
                session_id: Some("ring".to_string()),
                replay_only: true,
                ..crate::studio::session::initial_status()
            };
            let _ = studio
                .lock()
                .session
                .apply_reported_status(ring, std::time::Instant::now());
        };
        let calls = || backend.calls.lock().unwrap().clone();

        // Only the Clips ring runs: it stops before the room is asked for.
        run_the_ring(&studio);
        studio.open_talk_room(None, Vec::new()).await;
        assert_eq!(calls(), ["session.stop", "cloud.room.open"]);
        assert!(
            !studio.lock().clips_facts(false, false).room_holds_camera,
            "a room that didn't open lets the ring come back"
        );

        // While the open is on its way, the ring stays off.
        backend.calls.lock().unwrap().clear();
        run_the_ring(&studio);
        let held = studio.clips_step_aside_for_room().await;
        assert_eq!(calls(), ["session.stop"]);
        assert!(!studio.lock().session.is_active(), "the ring stepped aside");
        assert!(studio.lock().clips_facts(false, false).room_holds_camera);
        drop(held);
        assert!(!studio.lock().clips_facts(false, false).room_holds_camera);

        // Nothing runs: the open goes straight to the backend.
        backend.calls.lock().unwrap().clear();
        studio.open_talk_room(None, Vec::new()).await;
        assert_eq!(calls(), ["cloud.room.open"]);
    }
}
