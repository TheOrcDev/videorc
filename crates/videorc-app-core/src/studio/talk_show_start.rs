//! Record and Go Live while the talk-show room is open (plan 224 C-G6, D10;
//! `use-studio.tsx`' `startWithIntent` and `runStartSession`).
//!
//! The backend refuses `session.start` while the room is open
//! (`cloud-talk-show-open`): the runner composes the program from the room,
//! so no local session, leg or file starts.
//!
//! - **Record** starts the cloud recording (`cloud.recording.start`).
//! - **Go Live** runs the same dialog, preflight and platform setup as
//!   ever, then hands the prepared destinations to the runner
//!   (`cloud.show.goLive`), the recording first when the Output page says
//!   Go Live records too (`startTalkShowLivestream`). The destinations'
//!   platform owner is the show, so the YouTube and X activations run
//!   against the show id, and End livestream
//!   (`Studio::end_talk_show_livestream`) settles them the same way.

use serde_json::{Value, json};
use tokio::sync::watch;

use super::cloud::CloudState;
use super::screen_views::cloud_recording_active;
use super::session::SessionStartIntent;
use super::{StartOutcome, Studio, StudioBackend};
use crate::guests::session::talk_show_starts_recording_first;
use crate::livestream::platform_owner::Owner;
use crate::notices::{NoticeCommand, ToastRequest};

pub(super) const RECORDING_START: &str = "cloud.recording.start";
pub(super) const SHOW_GO_LIVE: &str = "cloud.show.goLive";

/// `startTalkShowLivestream`'s refusal when the answer names no show.
pub const NO_OWNING_SHOW: &str = "The cloud did not return the owning show.";
/// A `cloud.recording.start` that answered without a recording running.
pub const CLOUD_RECORDING_DID_NOT_START: &str = "The cloud recording didn't start.";

/// A Record or Go Live on its way to the open room
/// ([`CloudState::room_start_pending`]), held from before the Go Live
/// dialog lets go of the transport until the room answered. Clears the flag
/// however the start ends, a dropped future included.
pub(super) struct RoomStart<'a>(&'a watch::Sender<CloudState>);

impl Drop for RoomStart<'_> {
    fn drop(&mut self) {
        self.0
            .send_if_modified(|state| std::mem::take(&mut state.room_start_pending));
    }
}

impl<B: StudioBackend> Studio<B> {
    /// `startBlockedReasonFor(intent)` with the room open, over the
    /// Studio's own state ([`super::inspector::room_start_blocked_reason`]).
    pub(super) fn room_start_blocked_reason(&self, intent: SessionStartIntent) -> Option<String> {
        let snapshot = self.snapshot();
        self.with_cloud(|state| {
            super::inspector::room_start_blocked_reason(&snapshot, state.status.as_ref(), intent)
        })
    }

    /// A Record or Go Live is on its way to the room: every other start
    /// (Record, Go Live, an agent's, a Retry, the cloud's Resume) waits.
    pub(super) fn room_start_in_flight(&self) -> bool {
        self.with_cloud(|state| state.room_start_pending)
    }

    /// Claims the room's one start; `None` while another holds it.
    pub(super) fn claim_room_start(&self) -> Option<RoomStart<'_>> {
        let mut claimed = false;
        self.cloud_tx.send_if_modified(|state| {
            if state.room_start_pending {
                return false;
            }
            state.room_start_pending = true;
            claimed = true;
            true
        });
        // Built only when claimed: a guard made and dropped on a failed claim
        // would clear the start that holds it.
        claimed.then(|| RoomStart(&self.cloud_tx))
    }

    /// `refuseStart(reason)` for a start in the room: the answer to the
    /// press that asked for it.
    fn refuse_room_start(&self, reason: &str) {
        self.post_press_answers(vec![NoticeCommand::Show(
            ToastRequest::warning(reason)
                .id("session-start-blocked")
                .finish(),
        )]);
    }

    /// `startWithIntent(RECORD_INTENT)` in an open room (D10): Record starts
    /// the cloud recording; nothing starts on this computer. Busy while Go
    /// Live owns the transport or another start runs, as a local Record is;
    /// while its request is out, Record and Go Live wait
    /// (`startRequestPending`). `caller_shows_refusal`: a refusal is left to
    /// the caller's dialog, with no toast of its own (the menu bar item).
    pub(super) async fn start_cloud_recording(&self, caller_shows_refusal: bool) -> StartOutcome {
        let state = self.go_live_now();
        if state.open || state.pending || self.start_in_flight() {
            return StartOutcome::Busy;
        }
        let Some(_room_start) = self.claim_room_start() else {
            return StartOutcome::Busy;
        };
        let _running = self.start_lock.lock().await;
        // Asked under the lock: what a start that ran meanwhile left.
        if let Some(reason) = self.room_start_blocked_reason(SessionStartIntent::RECORD) {
            if !caller_shows_refusal {
                self.refuse_room_start(&reason);
            }
            return StartOutcome::Refused { message: reason };
        }
        match self.cloud_request(RECORDING_START, Value::Null).await {
            Ok(status) => {
                let recording = cloud_recording_active(Some(&status));
                self.commit_cloud(status).await;
                if recording {
                    StartOutcome::Started
                } else {
                    StartOutcome::Refused {
                        message: CLOUD_RECORDING_DID_NOT_START.to_string(),
                    }
                }
            }
            Err(error) => {
                // `toastUserError(error, { action: 'start', object: 'the
                // cloud recording' }, { id: CLOUD_TOAST_ID })`.
                if !caller_shows_refusal {
                    self.toast_cloud_error(&error, "start", "the cloud recording");
                }
                StartOutcome::Refused {
                    message: error.message,
                }
            }
        }
    }

    /// `runStartSession`'s talk-show branch (plan 224 C-G6), for the Go Live
    /// dialog: [`Self::go_live_in_room`], and a start that fails is the same
    /// refused Go Live as a local one (Retry opens Go Live again).
    pub(super) async fn start_talk_show_livestream(
        &self,
        room_start: RoomStart<'_>,
        streaming: Value,
        record: bool,
        run: u64,
    ) {
        if let Err(message) = self
            .go_live_in_room(room_start, streaming, record, run)
            .await
        {
            self.go_live_failed(message);
        }
    }

    /// The prepared destinations go to the runner; the recording starts
    /// first when this Go Live records too and it isn't running yet. The show
    /// owns the destinations from the answer on, and YouTube and X go live
    /// against it. A start that fails leaves no broadcast behind; its reason
    /// is the caller's to say (the dialog's refused Go Live, an agent's
    /// answer).
    ///
    /// `room_start` was claimed before the dialog let go of the transport,
    /// and holds every other start until the room answered (and, on a
    /// failure, until what was prepared is settled). The room's reasons are
    /// asked again under the start lock: a start that ran meanwhile (the
    /// show went live, the recording started) refuses this one before
    /// anything is sent.
    pub(super) async fn go_live_in_room(
        &self,
        room_start: RoomStart<'_>,
        streaming: Value,
        record: bool,
        run: u64,
    ) -> Result<(), String> {
        let answer = {
            let _running = self.start_lock.lock().await;
            match self.room_start_blocked_reason(SessionStartIntent::livestream(record)) {
                Some(reason) => Err(reason),
                None => {
                    // `noteSessionStartAttempt`: the last refusal and its
                    // toast go.
                    let attempted = {
                        let mut inner = self.lock();
                        inner.session.dismiss_start_failure();
                        inner.last_error = None;
                        inner.notices.start_attempted()
                    };
                    self.publish();
                    self.post(attempted);
                    self.hand_streaming_to_room(&streaming, record).await
                }
            }
        };
        match answer {
            Ok(show_id) => {
                // On air: the room's own state holds Go Live from here.
                drop(room_start);
                self.activate_platforms(streaming, Some(show_id), run).await;
                Ok(())
            }
            Err(message) => {
                self.settle_prepared_platforms(streaming).await;
                drop(room_start);
                Err(message)
            }
        }
    }

    /// `startTalkShowLivestream`: the recording (when asked and not running),
    /// then `cloud.show.goLive`, each answer committed. The show owns the
    /// destinations before its live status is committed, so an End
    /// livestream pressed the moment it reads live finds them. The show's
    /// id, or why it didn't go live.
    async fn hand_streaming_to_room(
        &self,
        streaming: &Value,
        record: bool,
    ) -> Result<String, String> {
        let recording = cloud_recording_active(self.cloud_now().status.as_ref());
        if talk_show_starts_recording_first(record, recording) {
            let status = self
                .cloud_request(RECORDING_START, Value::Null)
                .await
                .map_err(|error| error.message)?;
            self.commit_cloud(status).await;
        }
        let status = self
            .cloud_request(SHOW_GO_LIVE, json!({ "streaming": streaming }))
            .await
            .map_err(|error| error.message)?;
        let show_id = status
            .show
            .as_ref()
            .map(|show| show.id.clone())
            .filter(|id| !id.is_empty());
        if let Some(show_id) = &show_id {
            self.platform.install(Owner {
                session_id: show_id.clone(),
                streaming: streaming.clone(),
            });
        }
        self.commit_cloud(status).await;
        show_id.ok_or_else(|| NO_OWNING_SHOW.to_string())
    }
}
