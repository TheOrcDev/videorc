//! S3.5c: Go Live as the Studio runs it (`use-studio.tsx`:
//! `runGoLivePreflight` and `openGoLiveConfirmation` ~16069–16190,
//! `runGoLiveConfirmation` ~16299, `startOnReadyDestinations`,
//! `cancelGoLiveConfirmation`, `prepareOauthTargetsForGoLive` ~15725,
//! `activatePreparedYouTubeBroadcasts` ~14428, `activatePreparedXBroadcasts`,
//! `endPreparedXBroadcasts` and the YouTube completion in the stop).
//!
//! - **The dialog's state** (`GoLiveState`) lives on its own watch: open,
//!   pending with its phase, the preflight, a partial setup, the
//!   destinations left out of this livestream.
//! - **Opening** settles the output check, saves the stream details and asks
//!   the backend to judge every destination
//!   (`streamTargets.confirmation.validate`); a refusal says why.
//! - **Go live** asks again (a scheduled event that changed holds the
//!   start), prepares each signed-in destination on its platform (YouTube's
//!   broadcast, Twitch's and Kick's channel, X's source; a stream-key
//!   Twitch or Kick takes the title and category), then starts the session
//!   with what was prepared. A destination that couldn't be prepared leaves
//!   the dialog open with the ready ones offered.
//! - **On air**: YouTube's broadcast goes live once its ingest is active,
//!   X's is published; with the talk-show room open, each waits for the
//!   cloud's leg first. What the stop and the cleanup do is
//!   `platform_lifecycle`'s.

use std::time::Duration;

use serde_json::{Map, Value, json};

use super::platform_lifecycle::Mutation;
use super::{Studio, StudioBackend};
use crate::client::RpcError;
use crate::livestream::golive::{Phase, Preflight};
use crate::livestream::lifecycle::{
    self, PartialSetup, SetupDecision, SetupFailure, patch_prepared_target, status_patch,
};
use crate::livestream::platform_owner::{Owner, broadcast_key};
use crate::livestream::session_output::{self, SessionOutput};
use crate::livestream::{go_live_copy, lifecycle_copy, methods, plan, ready::Topology};
use crate::notices::{NoticeAction, NoticeCommand, ToastRequest, XPlaybackEvent};
use crate::studio::session::SessionStartIntent;
use crate::user_error::{Failure, START_THE_X_BROADCAST, user_error_message};

/// S3.5e: X's playback check (`streamTargets.x.playback`), which the
/// backend sends after `x.publish` and again while it polls.
pub const X_PLAYBACK_EVENT: &str = "streamTargets.x.playback";

/// The captions' readiness read (`ai.capabilities.get`).
pub const AI_CAPABILITIES_GET: &str = "ai.capabilities.get";

/// Live captions can't run on this platform (Linux), as if "Go live without
/// captions" were chosen for every session.
pub fn captions_platform_unavailable() -> bool {
    super::captions_readiness::captions_platform_unavailable_reason(
        super::health_page::current_platform(),
    )
    .is_some()
}

/// A Go Live's captions as the dialog shows them and an agent's `go_live`
/// decides on them (`decideGoLiveCaptionsReadiness`): the saved switch,
/// "Go live without captions", this Go Live's output against the caption
/// rules, the deployment's readiness ([`GoLiveState::ai_capabilities`]) and
/// the platform.
pub fn go_live_captions_readiness(
    capture: &Value,
    suppress_for_session: bool,
    ai_capabilities: Option<&Value>,
) -> crate::livestream::captions_preflight::Readiness {
    go_live_captions_readiness_on(
        super::health_page::current_platform(),
        capture,
        suppress_for_session,
        ai_capabilities,
    )
}

/// [`go_live_captions_readiness`] on `platform` (`process.platform`'s
/// names): Linux can't caption, so captions on read as skipped there.
pub fn go_live_captions_readiness_on(
    platform: &str,
    capture: &Value,
    suppress_for_session: bool,
    ai_capabilities: Option<&Value>,
) -> crate::livestream::captions_preflight::Readiness {
    use crate::livestream::captions_preflight::{self, BurnTarget};

    let enabled = capture["captions"]["enabled"].as_bool().unwrap_or(false);
    let recording = plan::recording_video(capture);
    let stream_plan = plan::go_live_plan(capture, &recording, false);
    let output_rule = captions_preflight::session_output_readiness(
        BurnTarget::Stream,
        capture["recordEnabled"].as_bool().unwrap_or(true),
        capture["streamEnabled"].as_bool().unwrap_or(true),
        &recording,
        std::slice::from_ref(&stream_plan.stream_video),
    );
    captions_preflight::go_live_readiness(
        enabled,
        suppress_for_session,
        ai_capabilities,
        output_rule,
        super::captions_readiness::captions_platform_unavailable_reason(platform),
    )
}

/// Plan 083: the Broadcast info thumbnail, asked again.
pub const YOUTUBE_THUMBNAIL_RETRY: &str = "streamTargets.youtube.thumbnail.retry";

/// What the bell's thumbnail Retry came to.
#[derive(Debug, Clone, PartialEq)]
pub enum ThumbnailRetry {
    /// The thumbnail is on YouTube now: the entry resolves.
    Set,
    /// It still isn't: the entry, said again with this answer's words.
    Failed(crate::notices::Input),
}

/// `streamTargets.youtube.prepare`'s quota refusal (plan 094, G5).
pub const YOUTUBE_QUOTA_PAUSED_CODE: &str = "youtube-quota-paused";
/// How long YouTube's ingest is waited for (`attempt < 8`, 2 s apart).
const YOUTUBE_INGEST_ATTEMPTS: usize = 8;
const YOUTUBE_INGEST_INTERVAL: Duration = Duration::from_secs(2);

/// P833: what the settle remembers between attempts
/// (`rejectedStreamOutputSplitKeys`, `streamOutputTopologySessionResults`):
/// the split requests this backend rejected, for this app's life, and the
/// answers to session-only checks (the shared fallback, a stepped stream),
/// until the next Go Live opens.
#[derive(Debug, Default)]
pub struct OutputMemory {
    pub(super) rejected: std::collections::BTreeSet<String>,
    pub(super) results: std::collections::HashMap<String, Value>,
}

/// The Go Live dialog's state.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GoLiveState {
    pub open: bool,
    /// The preflight or a confirmed Go Live runs ("Checking…").
    pub pending: bool,
    pub phase: Option<Phase>,
    pub preflight: Option<Preflight>,
    /// Some destinations couldn't be set up; the ready ones are offered.
    pub partial: Option<PartialSetup>,
    /// Left out of this livestream only (B-8).
    pub excluded: Vec<String>,
    /// Destinations sent to sign in again: their row offers Check again.
    pub reconnected: Vec<String>,
    /// `ai.capabilities.get`'s answer, asked beside the destinations' check
    /// while Live captions are on (`runGoLivePreflight`'s `capabilities`):
    /// the captions' readiness reads it. `None` while unknown or unread.
    pub ai_capabilities: Option<Value>,
    /// The output check's answer for what this Go Live sends
    /// (`streamOutputTopologyPreflight.result` once it is `ready`): its
    /// bridge output says whether the vertical leg can run
    /// (`verticalLegUnsupported`), and its stream profile, encode backend
    /// and roles feed the output advice. `None` until the check settled.
    pub output_check: Option<Value>,
    /// `overlays.layout.get`'s answer, read beside the destinations' check:
    /// "Overlays this time" names the switch pairs this session can't
    /// honour (P834). `None` while unread or when the read failed.
    pub overlay_layout: Option<Value>,
    /// The showing banners' "Appears in" switches (`banners.list`).
    pub banners: Vec<crate::livestream::start_notices::Switches>,
    /// What this session records and streams at (P833): settled with the
    /// output check, before anything is prepared on a platform. Its
    /// step-down and shared encode are the dialog's "Streaming at …" and
    /// "Recording will match the stream", and its recording profile goes to
    /// the start.
    pub session_output: Option<SessionOutput>,
}

/// One prepared answer's fields (`Prepared*` in `shared/capture-state.ts`).
pub(super) fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

pub(super) fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub(super) fn target_value<'a>(streaming: &'a Value, id: &str) -> Option<&'a Value> {
    streaming
        .get("targets")
        .and_then(Value::as_array)?
        .iter()
        .find(|t| t.get("id").and_then(Value::as_str) == Some(id))
}

impl<B: StudioBackend> Studio<B> {
    /// S3.5c: the Go Live dialog's state, as it changes.
    pub fn go_live(&self) -> tokio::sync::watch::Receiver<GoLiveState> {
        self.go_live_tx.subscribe()
    }

    pub fn go_live_now(&self) -> GoLiveState {
        self.go_live_tx.borrow().clone()
    }

    fn edit_go_live(&self, edit: impl FnOnce(&mut GoLiveState)) {
        self.go_live_tx.send_if_modified(|state| {
            let before = state.clone();
            edit(state);
            *state != before
        });
    }

    pub(super) fn edit_go_live_state(&self, edit: impl FnOnce(&mut GoLiveState)) {
        self.edit_go_live(edit);
    }

    /// `refuseStart`: Go Live asked while it cannot run. No destination
    /// ready gets the one fix (Open Destinations); anything else its reason.
    fn refuse_go_live(&self, reason: String) {
        let capture = self.snapshot().settings.capture_doc;
        let ready = lifecycle::ready_labels(&capture["streaming"]);
        let toast = if ready.is_empty() {
            ToastRequest::warning(go_live_copy::GO_LIVE_NO_DESTINATION_TITLE)
                .id("go-live-no-destination")
                .action(
                    go_live_copy::OPEN_DESTINATIONS_LABEL,
                    NoticeAction::OpenPage(crate::nav::PageId::Live),
                )
        } else {
            ToastRequest::warning(reason).id("session-start-blocked")
        };
        self.post_press_answers(vec![NoticeCommand::Show(toast.finish())]);
    }

    /// `reportSessionStartFailure(…, goLive)`: a Go Live that failed before
    /// the start is a refused Go Live; Retry opens the dialog again.
    pub(super) fn go_live_failed(&self, message: String) {
        let effects = {
            let mut inner = self.lock();
            inner.last_error = Some(message.clone());
            let intent =
                SessionStartIntent::livestream(inner.settings_view().capture.record_enabled);
            inner
                .session
                .fail_go_live(message, intent, std::time::Instant::now())
        };
        self.publish();
        self.emit_all(effects);
    }

    /// What this Go Live sends: the saved destinations minus the left-out.
    pub(super) fn sent_streaming(&self, excluded: &[String]) -> Value {
        let capture = self.snapshot().settings.capture_doc;
        lifecycle::streaming_without_targets(&capture["streaming"], excluded)
    }

    /// `settleStreamOutputTopology` (P833, plans 088 S6 and 090 D2): what this
    /// Go Live session records and streams at, settled before anything is
    /// created on a platform. A rejected split is planned again as one shared
    /// encode, a stream this computer can't hold steps down, and the reason
    /// it can't go live is said when neither fits. The check's last answer
    /// comes back too (the dialog keeps it on [`GoLiveState::output_check`]).
    pub(super) async fn settle_go_live_session_output(
        &self,
        sent: &Value,
    ) -> (SessionOutput, Option<Value>) {
        let snapshot = self.snapshot();
        let mut saved = snapshot.settings.capture_doc;
        saved["streaming"] = sent.clone();
        // The talk-show room composes the stream: no local check applies.
        if self.talk_show_room_open() {
            return (SessionOutput::saved(&saved), None);
        }
        // `suppressCaptionsForSession`: captions skipped for this start (or
        // a platform that can't caption) only pre-arm the separate leg.
        let suppress_captions = crate::livestream::captions_preflight::suppress_for_session(
            snapshot.captions_suppressed_for_session,
            captions_platform_unavailable(),
        );
        let performance = snapshot.performance.state;
        // The request the panel's check owns: joined, never asked twice.
        let saved_key = plan::probe_params(&saved, suppress_captions, false)
            .map(|params| crate::livestream::ready::probe_key(&params));
        let mut config = saved.clone();
        let mut stepped = None;
        for _ in 0..session_output::SETTLE_ATTEMPTS {
            let rejected = self.output_memory().rejected.clone();
            let Some(request) =
                session_output::topology_request(&config, suppress_captions, &rejected)
            else {
                // A destination not ready to start: the preflight names it.
                return (SessionOutput::saved(&config), None);
            };
            let result = match self
                .probe_for_session(&request.params, saved_key.as_deref())
                .await
            {
                Ok(result) => result,
                Err(message) => {
                    let mut blocked = SessionOutput::saved(&saved);
                    blocked.reason = Some(go_live_copy::output_check_failed(&message));
                    return (blocked, None);
                }
            };
            match session_output::decide(
                &session_output::Settle {
                    saved: &saved,
                    suppress_captions,
                    rejected: &rejected,
                    performance: performance.as_ref(),
                },
                &config,
                &request,
                &result,
                stepped.as_ref(),
            ) {
                session_output::Step::SplitRejected(key) => {
                    self.output_memory().rejected.insert(key);
                }
                session_output::Step::StepDown {
                    config: next,
                    stepped: step,
                } => {
                    config = next;
                    stepped = Some(step);
                }
                session_output::Step::Done(output) => return (output, Some(result)),
            }
        }
        let mut blocked = SessionOutput::saved(&saved);
        blocked.reason = Some(go_live_copy::OUTPUT_DIDNT_SETTLE.to_string());
        (blocked, None)
    }

    /// Forget what the settle remembers. An explicit re-check
    /// (`refreshStreamOutputTopology`, Destinations' "Check again") asks for
    /// the separate encode from scratch, so `rejections` go too; a reconnect
    /// (a different backend build may answer differently) forgets the
    /// session-only checks alone.
    pub(super) fn forget_session_output_checks(&self, rejections: bool) {
        let mut memory = self.output_memory();
        memory.results.clear();
        if rejections {
            memory.rejected.clear();
        }
    }

    /// The split keys and session-only checks this Studio remembers.
    fn output_memory(&self) -> std::sync::MutexGuard<'_, OutputMemory> {
        self.go_live_output
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// `probeForSession`: the panel's own request joins its check (a check
    /// already running for it is joined; one that couldn't settle is no
    /// pass); any other profile (the shared fallback, a stepped stream) is
    /// asked for once and remembered, leaving the panel's check alone.
    async fn probe_for_session(
        &self,
        params: &Value,
        saved_key: Option<&str>,
    ) -> Result<Value, String> {
        let key = crate::livestream::ready::probe_key(params);
        if saved_key == Some(key.as_str()) {
            return match self.check_stream_output(params.clone(), false).await {
                Some(Topology::Ready { result, .. }) => Ok(result),
                Some(Topology::Failed { message, .. }) => Err(message),
                _ => Err(go_live_copy::OUTPUT_CHECK_UNSETTLED.to_string()),
            };
        }
        if let Some(cached) = self.output_memory().results.get(&key).cloned() {
            return Ok(cached);
        }
        if !self.is_connected() {
            return Err(go_live_copy::OUTPUT_CHECK_UNSETTLED.to_string());
        }
        let result = self
            .backend
            .livestream_request(methods::TOPOLOGY_PROBE, params.clone())
            .await
            .map_err(|error| error.message)?;
        self.output_memory().results.insert(key, result.clone());
        Ok(result)
    }

    /// The settled recording profile as `session.start` takes it. A preset
    /// the protocol can't name can't come from the plan (its presets are
    /// the protocol's); should one, the start records at the saved Output and
    /// the log says so, never silently.
    pub(super) fn session_output_video(
        &self,
        output: &SessionOutput,
    ) -> Option<videorc_protocol::VideoSettings> {
        let video = session_output::settings(&output.video);
        if video.is_none() {
            self.config.logger.warn(format!(
                "[go-live] the settled recording profile {:?} didn't read; the start records at the saved Output.",
                output.video
            ));
        }
        video
    }

    /// The session's notice when its output differs from the saved settings
    /// (`publishStreamOutputAdjusted`).
    pub(super) fn note_session_output(&self, output: &SessionOutput) {
        if let Some((title, description)) = session_output::session_output_notice(output) {
            self.post(vec![NoticeCommand::Show(
                ToastRequest::info(title)
                    .id("stream-output-adjusted")
                    .description(description)
                    .finish(),
            )]);
        }
    }

    /// `streamTargets.confirmation.validate` for what this Go Live sends.
    pub(super) async fn validate_go_live(&self, sent: &Value) -> Result<Preflight, RpcError> {
        let params = json!({
            "scheduledEventIds": lifecycle::scheduled_event_ids(sent),
            "streaming": sent,
        });
        let answer = self
            .backend
            .livestream_request(methods::CONFIRMATION_VALIDATE, params)
            .await?;
        super::backend::read_json(methods::CONFIRMATION_VALIDATE, answer)
    }

    /// `runGoLivePreflight`: the output check, the details saved and
    /// validated, every destination judged and, while Live captions are on,
    /// the captions' readiness asked beside it (`ai.capabilities.get`, kept
    /// on [`GoLiveState::ai_capabilities`]; a read that fails leaves none).
    pub(super) async fn go_live_preflight(&self, excluded: &[String]) -> Result<Preflight, String> {
        let sent = self.sent_streaming(excluded);
        let (output, output_check) = self.settle_go_live_session_output(&sent).await;
        if let Some(reason) = output.reason.clone() {
            self.edit_go_live(|state| {
                state.output_check = output_check;
                state.session_output = None;
            });
            return Err(reason);
        }
        self.edit_go_live(|state| {
            state.output_check = output_check;
            state.session_output = Some(output);
        });
        self.save_draft_for_go_live()
            .await
            .map_err(|error| error.message)?;
        let captions_on = self.snapshot().settings.capture.captions.enabled;
        let (preflight, capabilities, overlay_layout, banners) = tokio::join!(
            self.validate_go_live(&sent),
            async {
                if !captions_on {
                    return None;
                }
                self.backend
                    .captions_request(AI_CAPABILITIES_GET, json!({}))
                    .await
                    .ok()
                    .filter(Value::is_object)
            },
            // "Overlays this time" (P834): what each overlay and banner shows
            // on the stream and in the recording. A read that fails says
            // nothing, as Electron's dialog with no layout yet.
            async { self.overlay_layout().await.ok().filter(Value::is_object) },
            async {
                self.banners()
                    .await
                    .map(|list| crate::livestream::start_notices::shown_banner_switches(&list))
                    .unwrap_or_default()
            },
        );
        self.edit_go_live(|state| {
            state.ai_capabilities = capabilities;
            state.overlay_layout = overlay_layout;
            state.banners = banners;
        });
        preflight.map_err(|error| error.message)
    }

    /// `openGoLiveConfirmation`: "Checking…" from the first click; the
    /// dialog opens on the preflight's answer. One at a time.
    pub async fn open_go_live(&self) {
        self.open_go_live_with(Vec::new(), false).await;
    }

    /// [`Self::open_go_live`] as the attempt `excluded` and
    /// `without_captions` belong to: empty on a first open, kept when a
    /// refused start asks again (plan 255 D15).
    pub(super) async fn open_go_live_with(&self, excluded: Vec<String>, without_captions: bool) {
        let state = self.go_live_now();
        if state.open
            || state.pending
            || self.session_owns_transport()
            || self.room_start_in_flight()
        {
            return;
        }
        if let Some(reason) = self.live_start_blocked_reason() {
            self.refuse_go_live(reason);
            return;
        }
        // "Go live without captions" belongs to one attempt; a dialog
        // reopened for the same attempt keeps it, for the output check too.
        self.set_captions_suppressed_for_session(without_captions);
        // Session-only checks are asked again for each Go Live.
        self.output_memory().results.clear();
        self.edit_go_live(|state| {
            *state = GoLiveState {
                pending: true,
                excluded: excluded.clone(),
                ..GoLiveState::default()
            };
        });
        match self.go_live_preflight(&excluded).await {
            Ok(preflight) => {
                self.edit_go_live(|state| {
                    state.pending = false;
                    state.preflight = Some(preflight);
                    state.open = true;
                });
            }
            Err(message) => {
                self.set_captions_suppressed_for_session(false);
                self.edit_go_live(|state| state.pending = false);
                self.go_live_failed(message);
            }
        }
    }

    /// The preflight again (a destination left out or added back, Check
    /// again after a reconnect, a resolution); the dialog stays open.
    pub async fn recheck_go_live(&self) {
        let state = self.go_live_now();
        if !state.open || state.pending {
            return;
        }
        self.edit_go_live(|state| state.pending = true);
        let answer = self.go_live_preflight(&state.excluded).await;
        self.edit_go_live(|state| state.pending = false);
        match answer {
            Ok(preflight) => self.edit_go_live(|state| state.preflight = Some(preflight)),
            Err(message) => self.go_live_failed(message),
        }
    }

    /// `runGoLivePreflight`'s `startBlockedReasonFor(intent)`: the
    /// connection, a scene source turned off, the plan's gates, a destination
    /// not on or not ready, the recorder (`inspector::live_stream_blocked_reason`
    /// over the gates the app holds). The dialog, an agent's `go_live` and the
    /// cloud's Resume all ask it before anything is checked or prepared. With
    /// a talk show's room open the room composes the stream, so the scene's
    /// own sources never block it: the connection and the room's own
    /// reasons do (already live, its output profile, its recording).
    pub(super) fn live_start_blocked_reason(&self) -> Option<String> {
        if self.talk_show_room_open() {
            let record = self.snapshot().settings.capture.record_enabled;
            return self.room_start_blocked_reason(SessionStartIntent::livestream(record));
        }
        let snapshot = self.snapshot();
        let gates = super::inspector::StartGates::of_snapshot(&snapshot);
        super::inspector::live_stream_blocked_reason(&snapshot, &gates)
    }

    /// `cancelGoLiveConfirmation`: closes it (ignored while a confirmed Go
    /// Live runs); what a partial setup prepared is settled. True when it
    /// closed: an ignored cancel leaves the dialog open, so a dialog that
    /// asked for it shows again rather than staying open unseen.
    pub async fn cancel_go_live(&self) -> bool {
        let state = self.go_live_now();
        if state.pending {
            return false;
        }
        self.edit_go_live(|state| *state = GoLiveState::default());
        self.set_captions_suppressed_for_session(false);
        if let Some(partial) = state.partial {
            self.settle_prepared_platforms(partial.streaming).await;
        }
        true
    }

    /// Leave a destination out of this livestream, add it back, or switch
    /// it to its stream key (`onResolveBlocker`), then check again.
    ///
    /// A partial setup's card goes with it: what that setup prepared (a
    /// YouTube or X broadcast, a scheduled lease) is settled first, as a
    /// cancel settles it, so nothing prepared is left behind on a platform.
    /// The dialog holds ("Checking…") meanwhile. A destination the setup
    /// turned off for its failure goes back on when the streamer switches it
    /// to its stream key: that is the way it goes live now.
    pub async fn resolve_go_live_blocker(&self, target_id: &str, resolution: &str) {
        if !matches!(resolution, "exclude" | "include" | "manual-rtmp") {
            return;
        }
        let mut busy = false;
        let mut partial = None;
        self.edit_go_live(|state| {
            if !state.open || state.pending {
                busy = true;
                return;
            }
            partial = state.partial.take();
            state.pending = partial.is_some();
        });
        if busy {
            return;
        }
        if let Some(partial) = &partial {
            self.settle_prepared_platforms(partial.streaming.clone())
                .await;
            self.edit_go_live(|state| state.pending = false);
        }
        if resolution == "manual-rtmp" {
            let mut patch = crate::livestream::targets::TargetPatch::default()
                .set("authMode", Value::String("manual-rtmp".into()));
            let turned_off_by_setup = partial.as_ref().is_some_and(|partial| {
                partial
                    .failures
                    .iter()
                    .any(|failure| failure.target_id == target_id)
            });
            if turned_off_by_setup {
                patch = patch.set("enabled", Value::Bool(true));
            }
            self.patch_stream_target(target_id, patch).await;
        } else {
            let exclude = resolution == "exclude";
            self.edit_go_live(|state| {
                state.excluded = crate::livestream::golive::update_exclusions(
                    &state.excluded,
                    target_id,
                    exclude,
                );
            });
        }
        self.recheck_go_live().await;
    }

    /// Debug-only smoke seam (`studio-go-live {action: "seed"}`): the dialog
    /// open on `preflight`, the output check's answer, the overlay layout
    /// and the banners, as an opening that settled, with nothing asked of
    /// the backend or a platform.
    #[cfg(debug_assertions)]
    pub fn seed_go_live_for_smoke(
        &self,
        preflight: Preflight,
        output_check: Option<Value>,
        overlay_layout: Option<Value>,
        banners: Option<&Value>,
        performance: Option<videorc_protocol::PerformanceCheckState>,
        partial: Option<crate::livestream::lifecycle::PartialSetup>,
    ) {
        // A fake measurement for the output advice (P833), as the check's
        // `completed` event would leave it.
        if let Some(performance) = performance {
            self.lock().performance.state = Some(performance);
            self.publish();
        }
        self.edit_go_live(|state| {
            *state = GoLiveState {
                open: true,
                preflight: Some(preflight),
                output_check,
                overlay_layout,
                banners: banners
                    .map(crate::livestream::start_notices::shown_banner_switches)
                    .unwrap_or_default(),
                partial,
                ..GoLiveState::default()
            };
        });
    }

    /// The streamer was sent to sign the platform in again.
    pub fn note_go_live_reconnect(&self, target_id: &str) {
        self.edit_go_live(|state| {
            if !state.reconnected.iter().any(|id| id == target_id) {
                state.reconnected.push(target_id.to_string());
            }
        });
    }

    /// `runGoLiveConfirmation`: Go live. `go_live_anyway`: the streamer
    /// chose "Go live anyway" for the SRT Camera's no-signal facts.
    pub async fn confirm_go_live(&self, go_live_anyway: bool) {
        let state = self.go_live_now();
        if !state.open || state.pending || state.partial.is_some() {
            return;
        }
        self.edit_go_live(|state| {
            state.pending = true;
            state.phase = Some(Phase::Checking);
        });
        let outcome = self
            .confirm_once(state.preflight.as_ref(), &state.excluded)
            .await;
        self.edit_go_live(|state| {
            state.pending = false;
            state.phase = None;
        });
        match outcome {
            Ok(Some(streaming)) => self.start_prepared(streaming, go_live_anyway).await,
            Ok(None) => {}
            Err(message) => self.go_live_failed(message),
        }
    }

    /// The confirmation up to the start: `Some(streaming)` to start with.
    async fn confirm_once(
        &self,
        previous: Option<&Preflight>,
        excluded: &[String],
    ) -> Result<Option<Value>, String> {
        let sent = self.sent_streaming(excluded);
        self.save_draft_for_go_live()
            .await
            .map_err(|error| error.message)?;
        let preflight = self
            .validate_go_live(&sent)
            .await
            .map_err(|error| error.message)?;
        let fingerprint = |preflight: Option<&Preflight>, id: &str| {
            preflight
                .and_then(|p| p.destinations.iter().find(|d| d.target_id == id))
                .and_then(|d| d.scheduled.as_ref())
                .and_then(|s| s.get("fingerprint").cloned())
        };
        let changed = preflight.destinations.iter().any(|destination| {
            destination.scheduled.is_some()
                && fingerprint(previous, &destination.target_id)
                    != destination
                        .scheduled
                        .as_ref()
                        .and_then(|s| s.get("fingerprint").cloned())
        });
        self.edit_go_live(|state| state.preflight = Some(preflight.clone()));
        if changed {
            self.post_press_answers(vec![NoticeCommand::Show(
                ToastRequest::warning(go_live_copy::SCHEDULED_EVENT_CHANGED)
                    .description(go_live_copy::SCHEDULED_EVENT_CHANGED_DESCRIPTION)
                    .finish(),
            )]);
            return Ok(None);
        }
        // Blocked: the fresh preflight says what to fix.
        if !preflight.valid {
            return Ok(None);
        }
        // Settled before anything is created on a platform, so a refused start
        // leaves no broadcast behind and a prepared one advertises the
        // profile this session sends (plan 090).
        let (output, output_check) = self.settle_go_live_session_output(&sent).await;
        if let Some(reason) = output.reason.clone() {
            // The open dialog never says "Streaming at …" beside a refusal.
            self.edit_go_live(|state| {
                state.output_check = output_check;
                state.session_output = None;
            });
            return Err(reason);
        }
        self.edit_go_live(|state| {
            state.output_check = output_check;
            state.session_output = Some(output.clone());
        });
        let setup = self
            .prepare_targets(&preflight, excluded, Some(&output))
            .await?;
        match lifecycle::decide_prepared_setup(setup) {
            SetupDecision::Start(streaming) => Ok(Some(streaming)),
            SetupDecision::Partial(setup) => {
                self.edit_go_live(|state| state.partial = Some(setup));
                Ok(None)
            }
            SetupDecision::NoReadyDestinations => {
                Err(go_live_copy::NO_READY_AFTER_SETUP.to_string())
            }
        }
    }

    /// `continueGoLiveWithReadyDestinations`: "Go live on {ready}".
    pub async fn continue_go_live_partial(&self, go_live_anyway: bool) {
        let state = self.go_live_now();
        let Some(partial) = state.partial.clone() else {
            return;
        };
        if state.pending {
            return;
        }
        self.start_prepared(partial.streaming, go_live_anyway).await;
    }

    /// The start with what was prepared; then YouTube and X go live.
    /// Without "Go live anyway", the start checks the SRT Camera last; its
    /// refusal asks again (plan 255 D15).
    async fn start_prepared(&self, streaming: Value, go_live_anyway: bool) {
        self.edit_go_live(|state| {
            state.pending = true;
            state.phase = Some(Phase::Starting);
        });
        let typed = match serde_json::from_value::<videorc_protocol::streaming::StreamingSettings>(
            streaming.clone(),
        ) {
            Ok(typed) => typed,
            Err(error) => {
                self.edit_go_live(|state| {
                    state.pending = false;
                    state.phase = None;
                });
                self.go_live_failed(format!("The livestream settings didn't read: {error}"));
                return;
            }
        };
        // What this session records at (P833), read before the dialog's
        // state goes; its notice says what changed from the saved settings.
        let output = self.go_live_now().session_output;
        if let Some(output) = &output {
            self.note_session_output(output);
        }
        // Plan 224 C-G6: in an open talk-show room the runner takes the
        // destinations; no local session starts (the backend refuses one).
        // The room's start is claimed before the dialog lets go of the
        // transport, so no second Go Live or Record slips in between.
        let room_start = if self.talk_show_room_open() {
            match self.claim_room_start() {
                Some(room_start) => Some(room_start),
                None => {
                    // Another start is on its way to the room: this one
                    // leaves nothing prepared behind.
                    self.edit_go_live(|state| *state = GoLiveState::default());
                    self.settle_prepared_platforms(streaming).await;
                    return;
                }
            }
        } else {
            None
        };
        // The dialog closes as the start goes (`setGoLiveConfirmationOpen(false)`).
        self.edit_go_live(|state| *state = GoLiveState::default());
        let record = self.snapshot().settings.capture.record_enabled;
        // The run this Go Live's activations belong to, read before the
        // start (`lifecycleRunId`): a stop that waited for the start claims
        // the owner it installed and moves the run on, and no activation
        // starts after it.
        let run = self.platform.run();
        if let Some(room_start) = room_start {
            self.start_talk_show_livestream(room_start, streaming, record, run)
                .await;
            return;
        }
        let srt_refusal = (!go_live_anyway).then_some(super::srt_input::copy::NO_SIGNAL);
        // The start installs the session's owner from its answer, before a
        // waiting stop runs (`sessionStartInFlightRef`).
        let outcome = self
            .start_via(
                SessionStartIntent::livestream(record),
                Some(typed),
                super::StartVia {
                    rpc: super::StartRpc::SessionStart,
                    owner: Some(streaming.clone()),
                    output_video: output
                        .as_ref()
                        .and_then(|output| self.session_output_video(output)),
                    srt_refusal,
                    ..super::StartVia::default()
                },
            )
            .await;
        let session_id = self
            .snapshot()
            .session
            .status
            .session_id
            .clone()
            .filter(|id| !id.is_empty());
        let (super::StartOutcome::Started, Some(session_id)) = (&outcome, session_id) else {
            // A refused start leaves no broadcast behind.
            self.settle_prepared_platforms(streaming.clone()).await;
            if super::srt_input::refused_by(&outcome, srt_refusal) {
                let saved = self.snapshot().settings.capture_doc;
                let left_out = super::srt_input::targets_left_out(&saved["streaming"], &streaming);
                self.ask_again_after_srt_refusal(left_out).await;
            }
            return;
        };
        self.activate_platforms(streaming, Some(session_id), run)
            .await;
    }

    /// The bell's Retry on "Thumbnail not set on YouTube" (plan 083,
    /// `publishYouTubeThumbnailFailure`'s `retry`): the draft's current
    /// thumbnail goes up again (`streamTargets.youtube.thumbnail.retry`).
    pub async fn retry_youtube_thumbnail(
        &self,
        broadcast_id: &str,
        account_id: Option<&str>,
        target_id: Option<&str>,
    ) -> ThumbnailRetry {
        use crate::notices::sources::platforms::{
            youtube_thumbnail_failure, youtube_thumbnail_failure_of,
        };
        let answer = self
            .backend
            .livestream_request(
                YOUTUBE_THUMBNAIL_RETRY,
                json!({
                    "accountId": account_id,
                    "broadcastId": broadcast_id,
                    "targetId": target_id,
                }),
            )
            .await;
        match answer {
            Ok(result) => match youtube_thumbnail_failure_of(&result) {
                Some(again) => ThumbnailRetry::Failed(again),
                None => ThumbnailRetry::Set,
            },
            Err(error) => {
                let copy = user_error_message(crate::user_error::Failure::Rpc(&error), None);
                self.config.logger.warn(format!(
                    "[youtube] thumbnail retry failed: {}",
                    error.message
                ));
                ThumbnailRetry::Failed(youtube_thumbnail_failure(
                    broadcast_id,
                    account_id,
                    target_id,
                    &copy.description,
                    true,
                ))
            }
        }
    }

    /// The scripted tests' Go Live from the start on: what the dialog
    /// prepared goes out, the owner is installed by the start, then the
    /// activation.
    #[doc(hidden)]
    pub async fn start_prepared_for_tests(&self, streaming: Value) {
        self.start_prepared(streaming, false).await;
    }

    /// `resumeCloudShow` (plan 184 C5b): the Resume notice for a solo show
    /// that is live on Videorc Cloud. The runner holds every platform leg,
    /// so nothing is set up again: no dialog, no preflight, no metadata
    /// update, no broadcast (a new YouTube broadcast here split the live one
    /// and its VOD). The saved destinations go along as rows only; the
    /// backend binds the start to the show (`cloud.show.resume`) and feeds
    /// its ingest. Same guards as Go Live: busy, or blocked for a reason.
    /// True when the session runs.
    pub async fn resume_cloud_show(&self) -> bool {
        let state = self.go_live_now();
        if state.open || state.pending || self.start_in_flight() || self.room_start_in_flight() {
            return false;
        }
        if let Some(reason) = self.live_start_blocked_reason() {
            self.refuse_go_live(reason);
            return false;
        }
        let (intent, streaming) = {
            let capture = self.snapshot().settings.capture;
            (
                SessionStartIntent::livestream(capture.record_enabled),
                capture.streaming,
            )
        };
        let outcome = self
            .start_via(
                intent,
                streaming,
                super::StartVia {
                    rpc: super::StartRpc::CloudShowResume,
                    ..super::StartVia::default()
                },
            )
            .await;
        outcome == super::StartOutcome::Started
    }

    /// The scripted tests' way onto the air without a whole Go Live: the
    /// session's owner installed with `streaming`, then the activation, as
    /// after a Go Live's start.
    #[doc(hidden)]
    pub async fn activate_prepared_for_tests(&self, streaming: Value, session_id: &str) {
        self.platform.install(Owner {
            session_id: session_id.to_string(),
            streaming: streaming.clone(),
        });
        let run = self.platform.run();
        self.activate_platforms(streaming, Some(session_id.to_string()), run)
            .await;
    }

    /// The prepared statuses into the saved config too.
    pub(super) async fn save_target_patch(&self, target_id: &str, patch: Map<String, Value>) {
        let id = target_id.to_string();
        let now = now_iso();
        let _ = self
            .update_capture_config(move |config| {
                if let Some(streaming) = config.get_mut("streaming") {
                    patch_prepared_target(streaming, &id, &patch, &now);
                }
                crate::livestream::targets::bridge_streaming_to_legacy(config);
            })
            .await;
    }

    /// `prepareOauthTargetsForGoLive`.
    pub(super) async fn prepare_targets(
        &self,
        preflight: &Preflight,
        excluded: &[String],
        output: Option<&SessionOutput>,
    ) -> Result<PartialSetup, String> {
        if !self.settle_previous_platform_lifecycle().await {
            return Err(lifecycle_copy::LIVESTREAM_STILL_SETTLING.to_string());
        }
        let capture = self.snapshot().settings.capture_doc;
        let mut next = capture["streaming"].clone();
        // What this session really sends (plan 090): a broadcast prepared at
        // the saved profile would advertise a size the stream never reaches.
        let mut session = capture.clone();
        if let Some(output) = output {
            session["video"] = session_output::video_json(&output.video);
            session["streaming"] = output.streaming.clone();
        }
        let recording = plan::recording_video(&session);
        let go_live = plan::go_live_plan(&session, &recording, false);
        let mut failures = Vec::new();
        let targets = crate::livestream::targets::targets(&capture);
        let sent: Vec<_> = targets
            .iter()
            .filter(|t| t.enabled && !excluded.contains(&t.id))
            .collect();
        for target in sent.iter().filter(|t| t.auth_mode == "oauth") {
            self.edit_go_live(|state| {
                state.phase = Some(Phase::Preparing(target.platform.clone()))
            });
            let video = go_live
                .targets
                .iter()
                .find(|(id, ..)| *id == target.id)
                .map(|(.., vertical, video)| {
                    let video = if *vertical {
                        video.vertical()
                    } else {
                        video.clone()
                    };
                    json!({
                        "preset": video.preset,
                        "width": video.width,
                        "height": video.height,
                        "fps": video.fps,
                        "bitrateKbps": video.bitrate_kbps,
                    })
                });
            let fingerprint = preflight
                .destinations
                .iter()
                .find(|d| d.target_id == target.id)
                .and_then(|d| d.scheduled.as_ref())
                .and_then(|s| s.get("fingerprint").cloned());
            let answer = self.prepare_target(target, video, fingerprint).await;
            let now = now_iso();
            match answer {
                Ok(patch) => {
                    patch_prepared_target(&mut next, &target.id, &patch, &now);
                    self.save_target_patch(&target.id, patch).await;
                }
                Err(error) => {
                    let quota = error.code == YOUTUBE_QUOTA_PAUSED_CODE;
                    let mut patch =
                        status_patch(if quota { "warning" } else { "failed" }, &error.message);
                    patch.insert("enabled".into(), Value::Bool(false));
                    patch_prepared_target(&mut next, &target.id, &patch, &now);
                    // As Electron's: the saved destination goes off, saying why.
                    self.save_target_patch(&target.id, patch).await;
                    failures.push(SetupFailure {
                        target_id: target.id.clone(),
                        platform: target.platform.clone(),
                        label: target.label.clone(),
                        message: error.message,
                        manual_fallback: quota,
                    });
                }
            }
        }
        // A stream-key Twitch or Kick still takes the title and category
        // through the signed-in account (best effort).
        let platforms = self.platforms_now();
        for target in sent
            .iter()
            .filter(|t| t.auth_mode != "oauth" && matches!(t.platform.as_str(), "twitch" | "kick"))
        {
            let twitch = target.platform == "twitch";
            let Some(account) = platforms.account(&target.platform) else {
                if twitch {
                    let patch = status_patch("ready", go_live_copy::TWITCH_KEY_NO_ACCOUNT);
                    patch_prepared_target(&mut next, &target.id, &patch, &now_iso());
                }
                continue;
            };
            let method = if twitch {
                methods::TWITCH_APPLY_METADATA
            } else {
                methods::KICK_APPLY_METADATA
            };
            let message = match self
                .backend
                .livestream_request(method, json!({ "accountId": account.account_id }))
                .await
            {
                Ok(applied) => go_live_copy::channel_metadata_updated(
                    twitch,
                    &text(&applied, "title").unwrap_or_default(),
                ),
                Err(error) => go_live_copy::channel_metadata_failed(&error.message),
            };
            let patch = status_patch("ready", &message);
            patch_prepared_target(&mut next, &target.id, &patch, &now_iso());
        }
        let _ = self.refresh_platform_accounts().await;
        // The saved settings keep their preferences; the start carries the
        // exact profiles used for the platforms' preparation.
        let source = match output {
            Some(output) => session_prepared_streaming(&next, &output.streaming),
            None => next,
        };
        let prepared = lifecycle::streaming_without_targets(&source, excluded);
        Ok(PartialSetup {
            ready_labels: lifecycle::ready_labels(&prepared),
            streaming: prepared,
            failures,
        })
    }

    /// One signed-in destination prepared on its platform: the target's
    /// patch.
    async fn prepare_target(
        &self,
        target: &crate::livestream::targets::Target,
        video: Option<Value>,
        fingerprint: Option<Value>,
    ) -> Result<Map<String, Value>, RpcError> {
        let account = target.account_id.clone();
        let scheduled = target.scheduled_event_id.clone();
        let attempt = scheduled.as_ref().map(|_| uuid::Uuid::new_v4().to_string());
        let scheduled_prepare = json!({
            "accountId": account,
            "confirmationFingerprint": fingerprint,
            "attemptId": attempt,
            "targetId": target.id,
            "video": video,
        });
        let mut patch = Map::new();
        let ready = |message: &str| json!({ "state": "ready", "message": message });
        match target.platform.as_str() {
            "youtube" => {
                if let Some(reason) =
                    crate::livestream::accounts::oauth_unavailable_reason("youtube")
                {
                    return Err(RpcError::new(
                        "streamTargets.youtube.prepare",
                        "unavailable",
                        reason,
                    ));
                }
                let prepared = match &scheduled {
                    Some(event) => {
                        self.scheduled_operation(
                            "prepareForGoLive",
                            event,
                            scheduled_prepare.clone(),
                        )
                        .await?
                    }
                    None => self
                        .backend
                        .livestream_request(
                            methods::YOUTUBE_PREPARE,
                            json!({ "accountId": account, "targetId": target.id, "video": video }),
                        )
                        .await?,
                };
                // A fresh broadcast's completion is due again.
                if let Some(broadcast) = prepared.get("broadcastId").and_then(Value::as_str) {
                    self.platform.forget_youtube_completion(&broadcast_key(
                        prepared.get("accountId").and_then(Value::as_str),
                        broadcast,
                    ));
                }
                if scheduled.is_some() {
                    patch.insert("scheduledAttemptId".into(), json!(attempt));
                    patch.insert("scheduledEventTitle".into(), json!(prepared.get("title")));
                    patch.insert("scheduledPrivacy".into(), json!(prepared.get("privacy")));
                    patch.insert(
                        "scheduledStartUtc".into(),
                        json!(prepared.get("scheduledStartTime")),
                    );
                }
                patch.insert(
                    "platformBroadcastId".into(),
                    json!(prepared.get("broadcastId")),
                );
                patch.insert("platformStreamId".into(), json!(prepared.get("streamId")));
                patch.insert("status".into(), ready(go_live_copy::YOUTUBE_PREPARED));
                Self::prepared_common(&mut patch, &prepared);
            }
            "twitch" | "kick" => {
                let twitch = target.platform == "twitch";
                let prepared = self
                    .backend
                    .livestream_request(
                        if twitch {
                            methods::TWITCH_PREPARE
                        } else {
                            methods::KICK_PREPARE
                        },
                        json!({ "accountId": account }),
                    )
                    .await?;
                patch.insert("platformBroadcastId".into(), Value::Null);
                patch.insert("platformStreamId".into(), Value::Null);
                patch.insert(
                    "status".into(),
                    ready(if twitch {
                        go_live_copy::TWITCH_PREPARED
                    } else {
                        go_live_copy::KICK_PREPARED
                    }),
                );
                Self::prepared_common(&mut patch, &prepared);
            }
            "x" => {
                let prepared = match &scheduled {
                    Some(event) => {
                        self.scheduled_operation(
                            "prepareForGoLive",
                            event,
                            scheduled_prepare.clone(),
                        )
                        .await?
                    }
                    None => {
                        self.backend
                            .livestream_request(methods::X_PREPARE, json!({ "accountId": account }))
                            .await?
                    }
                };
                if scheduled.is_some() {
                    patch.insert("scheduledAttemptId".into(), json!(attempt));
                }
                patch.insert("platformBroadcastId".into(), json!(prepared.get("region")));
                patch.insert("platformStreamId".into(), json!(prepared.get("sourceId")));
                let message = if scheduled.is_some() {
                    go_live_copy::SAVED_X_PREPARED
                } else if prepared.get("isStreamActive").and_then(Value::as_bool) == Some(true) {
                    go_live_copy::X_PREPARED_ACTIVE
                } else {
                    go_live_copy::X_PREPARED
                };
                patch.insert("status".into(), ready(message));
                Self::prepared_common(&mut patch, &prepared);
            }
            _ => {}
        }
        Ok(patch)
    }

    /// The fields every prepared answer carries.
    fn prepared_common(patch: &mut Map<String, Value>, prepared: &Value) {
        for key in [
            "accountId",
            "accountLabel",
            "serverUrl",
            "streamKeySecretRef",
        ] {
            if let Some(value) = prepared.get(key).filter(|v| !v.is_null()) {
                patch.insert(key.into(), value.clone());
            }
        }
        patch.insert("streamKeyPresent".into(), Value::Bool(true));
    }

    /// On air: YouTube's broadcasts go live once their ingest is active
    /// (`activatePreparedYouTubeBroadcasts`), X's are published.
    /// `run` is the lifecycle run the activations belong to: once a stop, a
    /// hand-off or the show's end moved it on, nothing more is activated.
    pub(super) async fn activate_platforms(
        &self,
        mut streaming: Value,
        session_id: Option<String>,
        run: u64,
    ) {
        let talk_show = self.talk_show_room_open();
        for id in lifecycle::youtube_activation_targets(&streaming) {
            if self.platform.run() != run {
                return;
            }
            let Some(target) = target_value(&streaming, &id).cloned() else {
                continue;
            };
            let account = text(&target, "accountId");
            let broadcast = text(&target, "platformBroadcastId");
            let stream = text(&target, "platformStreamId");
            let scheduled = text(&target, "scheduledEventId");
            self.save_target_patch(
                &id,
                status_patch("connecting", go_live_copy::WAITING_FOR_YOUTUBE_INGEST),
            )
            .await;
            // `Ok(None)`: a stop, a hand-off or the show's end overtook it,
            // and the cleanup owns the destination's status from here.
            let result: Result<Option<Mutation>, RpcError> = async {
                if let (true, Some(show)) = (talk_show, &session_id) {
                    self.wait_for_cloud_provider_output(show, &id, run).await?;
                }
                if scheduled.is_none() {
                    let mut active = false;
                    let mut last = None;
                    for attempt in 0..YOUTUBE_INGEST_ATTEMPTS {
                        // A talk show has no local session: its End
                        // livestream moves the run on instead.
                        if !(talk_show || self.session_owns_transport())
                            || self.platform.run() != run
                        {
                            return Ok(None);
                        }
                        let status = self
                            .backend
                            .livestream_request(
                                methods::YOUTUBE_STREAM_STATUS,
                                json!({ "accountId": account, "streamId": stream }),
                            )
                            .await?;
                        // A stop that finished during the read wrote the
                        // destination's last status; a late reply never
                        // overwrites it.
                        if !(talk_show || self.session_owns_transport())
                            || self.platform.run() != run
                        {
                            return Ok(None);
                        }
                        active = status.get("active").and_then(Value::as_bool) == Some(true);
                        last = text(&status, "message");
                        self.save_target_patch(
                            &id,
                            status_patch(
                                if active { "connecting" } else { "warning" },
                                last.as_deref().unwrap_or_default(),
                            ),
                        )
                        .await;
                        if active {
                            break;
                        }
                        if attempt + 1 < YOUTUBE_INGEST_ATTEMPTS {
                            tokio::time::sleep(YOUTUBE_INGEST_INTERVAL).await;
                        }
                    }
                    if !active {
                        return Err(RpcError::new(
                            methods::YOUTUBE_STREAM_STATUS,
                            "not-active",
                            last.unwrap_or_else(|| go_live_copy::YOUTUBE_INGEST_NOT_ACTIVE.to_string()),
                        ));
                    }
                }
                // The LIVE transition (or the saved event's activate) is the
                // session's mutation: a stop that began during the ingest
                // reads stops it here, and a later one completes only after
                // it answers, so LIVE and COMPLETE never overlap.
                let Some(mutation) = self.platform.begin_mutation(session_id.as_deref(), run)
                else {
                    return Ok(None);
                };
                match &scheduled {
                    Some(event) => {
                        self.scheduled_operation(
                            "activate",
                            event,
                            json!({
                                "attemptId": text(&target, "scheduledAttemptId"),
                                "sessionId": session_id,
                            }),
                        )
                        .await?;
                    }
                    None => {
                        let result = self
                            .backend
                            .livestream_request(
                                methods::YOUTUBE_TRANSITION,
                                json!({ "accountId": account, "broadcastId": broadcast, "status": "live" }),
                            )
                            .await?;
                        // `assertYouTubeTransitionConfirmed(result, 'live')`.
                        lifecycle::youtube_transition_confirmed(&result, "live").map_err(
                            |message| {
                                RpcError::new(methods::YOUTUBE_TRANSITION, "not-confirmed", message)
                            },
                        )?;
                    }
                }
                Ok(Some(mutation))
            }
            .await;
            let patch = match result {
                Ok(None) => return,
                Ok(Some(mutation)) => {
                    let patch = status_patch("live", go_live_copy::YOUTUBE_LIVE);
                    patch_prepared_target(&mut streaming, &id, &patch, &now_iso());
                    mutation.finish(&streaming, None);
                    if self.platform.run() != run {
                        return;
                    }
                    self.save_target_patch(&id, patch).await;
                    continue;
                }
                Err(_) if self.platform.run() != run => return,
                Err(error) => {
                    let message = if error.code == YOUTUBE_QUOTA_PAUSED_CODE {
                        error.message.clone()
                    } else {
                        go_live_copy::youtube_needs_review(&error.message)
                    };
                    self.toast_youtube_broadcast(true, &id, &target, &error.message);
                    status_patch("warning", &message)
                }
            };
            patch_prepared_target(&mut streaming, &id, &patch, &now_iso());
            if let Some(session_id) = &session_id {
                self.platform.update_streaming(session_id, &streaming);
            }
            self.save_target_patch(&id, patch).await;
        }
        for id in lifecycle::x_activation_targets(&streaming) {
            if self.platform.run() != run {
                return;
            }
            let Some(target) = target_value(&streaming, &id).cloned() else {
                continue;
            };
            if text(&target, "platformStreamId").is_none()
                || text(&target, "platformBroadcastId").is_none()
            {
                continue;
            }
            self.save_target_patch(
                &id,
                status_patch("connecting", go_live_copy::WAITING_FOR_X_INGEST),
            )
            .await;
            let waited = match (talk_show, &session_id) {
                (true, Some(show)) => self.wait_for_cloud_provider_output(show, &id, run).await,
                _ => Ok(()),
            };
            if self.platform.run() != run {
                return;
            }
            // The publish is the session's mutation, admitted after every
            // awaited preparation and right before the request: a stop that
            // began during the save or the cloud wait stops it here, and a
            // later one ends the broadcast only after the publish answers.
            let mutation = match &waited {
                Ok(()) => match self.platform.begin_mutation(session_id.as_deref(), run) {
                    Some(mutation) => Some(mutation),
                    None => return,
                },
                Err(_) => None,
            };
            // S3.5d: a saved X broadcast goes live through its schedule
            // (`scheduledStreams.activate`, as Electron's
            // `scheduledTargetOperation('activate')`), never through the
            // instant publish.
            let published = match (waited, text(&target, "scheduledEventId")) {
                (Err(error), _) => Err(error),
                (Ok(()), Some(event)) => {
                    self.scheduled_operation(
                        "activate",
                        &event,
                        json!({
                            "attemptId": text(&target, "scheduledAttemptId"),
                            "sessionId": session_id,
                        }),
                    )
                    .await
                }
                (Ok(()), None) => {
                    let params = json!({
                        "accountId": text(&target, "accountId"),
                        "sourceId": text(&target, "platformStreamId"),
                        "sessionId": session_id,
                    });
                    self.backend
                        .livestream_request(methods::X_PUBLISH, params)
                        .await
                }
            };
            match published {
                Ok(published) => {
                    let share_url = published["shareUrl"].as_str().unwrap_or_default();
                    let mut patch = status_patch("live", &go_live_copy::x_live(share_url));
                    patch["status"]["redactedUrl"] = Value::String(share_url.to_string());
                    if let Some(account) = published.get("accountId").filter(|v| !v.is_null()) {
                        patch.insert("accountId".into(), account.clone());
                    }
                    if let Some(broadcast) = published.get("broadcastId").filter(|v| !v.is_null()) {
                        patch.insert("platformBroadcastId".into(), broadcast.clone());
                    }
                    if let Some(media_key) = published.get("mediaKey").filter(|v| !v.is_null()) {
                        patch.insert("platformStreamId".into(), media_key.clone());
                    }
                    patch_prepared_target(&mut streaming, &id, &patch, &now_iso());
                    // The published broadcast's END is due again, committed
                    // with the owner before a waiting cleanup hears of it.
                    let x_end_due =
                        published
                            .get("broadcastId")
                            .and_then(Value::as_str)
                            .map(|broadcast| {
                                broadcast_key(
                                    published.get("accountId").and_then(Value::as_str),
                                    broadcast,
                                )
                            });
                    if let Some(mutation) = mutation {
                        mutation.finish(&streaming, x_end_due.as_deref());
                    }
                    if self.platform.run() != run {
                        return;
                    }
                    self.save_target_patch(&id, patch).await;
                    // S3.2f: X's chat follows the broadcast (`liveChat.x.start`,
                    // only with a session); when it can't, the stream goes on
                    // and a warning says so (`showXBroadcastProblem('chat')`).
                    let Some(chat_session) = session_id.as_ref() else {
                        continue;
                    };
                    if let Err(error) = self
                        .backend
                        .livestream_request(
                            methods::X_CHAT_START,
                            json!({
                                "sessionId": chat_session,
                                "broadcastId": published.get("broadcastId").cloned().unwrap_or(Value::Null),
                                "mediaKey": published.get("mediaKey").cloned().unwrap_or(Value::Null),
                                "targetId": id,
                            }),
                        )
                        .await
                    {
                        let label = text(&target, "label").unwrap_or_else(|| id.clone());
                        self.config
                            .logger
                            .warn(format!("[x] chat failed for {label}: {}", error.message));
                        self.post(vec![NoticeCommand::Show(
                            ToastRequest::warning(go_live_copy::x_chat_not_connected(&label))
                            .id(format!("x-chat:{id}"))
                            .description(go_live_copy::X_CHAT_NOT_CONNECTED_DESCRIPTION)
                            .action(
                                go_live_copy::OPEN_DESTINATIONS_LABEL,
                                NoticeAction::OpenPage(crate::nav::PageId::Live),
                            )
                            .finish(),
                        )]);
                    }
                }
                Err(error) => {
                    if let Some(mutation) = mutation {
                        mutation.finish(&streaming, None);
                    }
                    // `showXBroadcastProblem('start')`: a warning, the
                    // stream goes on.
                    let copy =
                        user_error_message(Failure::Rpc(&error), Some(START_THE_X_BROADCAST));
                    self.post(vec![NoticeCommand::Show(
                        ToastRequest::warning(copy.title)
                            .id(format!("x-broadcast-start:{id}"))
                            .description(copy.description)
                            .finish(),
                    )]);
                    let patch =
                        status_patch("warning", &go_live_copy::x_needs_review(&error.message));
                    patch_prepared_target(&mut streaming, &id, &patch, &now_iso());
                    self.save_target_patch(&id, patch).await;
                }
            }
        }
        self.remind_x_producer(&streaming);
    }

    /// The X producer reminder: an X stream key only feeds X; the broadcast
    /// starts in Media Studio. Once per livestream (its activation).
    fn remind_x_producer(&self, streaming: &Value) {
        let x_feed = lifecycle::typed_targets(streaming)
            .iter()
            .any(|t| t.platform == "x" && t.enabled && t.auth_mode == "manual-rtmp");
        if !x_feed {
            return;
        }
        self.post(vec![NoticeCommand::Show(
            ToastRequest::info(go_live_copy::X_FEED_CONNECTED)
                .description(go_live_copy::X_FEED_CONNECTED_DESCRIPTION)
                .duration(crate::notices::NoticeLifetime::For(Duration::from_secs(20)))
                .action(
                    go_live_copy::OPEN_MEDIA_STUDIO,
                    NoticeAction::OpenUrl {
                        url: go_live_copy::X_MEDIA_STUDIO_URL.to_string(),
                    },
                )
                .finish(),
        )]);
    }

    /// S3.5e: X's playback check (`streamTargets.x.playback`): the signed-in
    /// X destination's line says whether viewers can watch, and a toast
    /// says it once per broadcast and status.
    pub(super) async fn apply_x_playback(&self, payload: &Value) {
        let event = match serde_json::from_value::<XPlaybackEvent>(payload.clone()) {
            Ok(event) => event,
            Err(error) => {
                self.config.logger.warn(format!(
                    "Studio: \"{X_PLAYBACK_EVENT}\" did not read ({error})."
                ));
                return;
            }
        };
        let (state, message) = match event.status.as_str() {
            "verified" => ("live", lifecycle_copy::x_watchable(&event.share_url)),
            "pending" => ("warning", lifecycle_copy::X_PROVISIONING.to_string()),
            _ => ("warning", lifecycle_copy::X_NEVER_PLAYED.to_string()),
        };
        let capture = self.snapshot().settings.capture_doc;
        let target = crate::livestream::targets::targets(&capture)
            .into_iter()
            .find(|t| t.platform == "x" && t.enabled && t.auth_mode == "oauth");
        if let Some(target) = target {
            let mut patch = status_patch(state, &message);
            patch["status"]["redactedUrl"] = Value::String(event.share_url.clone());
            self.save_target_patch(&target.id, patch).await;
        }
        let commands = self
            .lock()
            .notices
            .on_x_playback(&event, std::time::Instant::now());
        self.post(commands);
    }

    /// `showYouTubeBroadcastToast`.
    pub(super) fn toast_youtube_broadcast(
        &self,
        start: bool,
        id: &str,
        target: &Value,
        message: &str,
    ) {
        let (title, description) = go_live_copy::youtube_broadcast_toast(
            start,
            &text(target, "label").unwrap_or_default(),
            message,
        );
        let step = if start { "start" } else { "end" };
        self.post(vec![NoticeCommand::Show(
            ToastRequest::warning(title)
                .id(format!("youtube-broadcast-{step}:{id}"))
                .description(description)
                .finish(),
        )]);
    }

    /// `scheduledTargetOperation`: the event's revision, the operation, and
    /// its answer once it settles (500 ms polls, three minutes at most).
    pub(crate) async fn scheduled_operation(
        &self,
        action: &str,
        event_id: &str,
        fields: Value,
    ) -> Result<Value, RpcError> {
        let event = self
            .backend
            .livestream_request(methods::SCHEDULED_GET, json!({ "eventId": event_id }))
            .await?;
        let mut params = json!({
            "eventId": event_id,
            "expectedRevision": event.get("revision"),
        });
        if let (Some(params), Some(fields)) = (params.as_object_mut(), fields.as_object()) {
            for (key, value) in fields {
                params.insert(key.clone(), value.clone());
            }
        }
        // S3.5d: Upcoming's operation runner follows it to its end.
        self.run_scheduled_operation(action, params).await
    }

    /// Whether the platform lifecycle holds a prepared livestream.
    pub fn go_live_prepared(&self) -> bool {
        self.platform.holds_owner()
    }
}

/// The prepared destinations at this session's profiles (`preparedStreaming`):
/// the session's streaming settings with the prepared targets (their
/// platform answers), each at the profile the session settled for it.
fn session_prepared_streaming(prepared: &Value, session: &Value) -> Value {
    let mut merged = session.clone();
    let targets: Vec<Value> = prepared["targets"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|target| {
                    let mut target = target.clone();
                    let id = target["id"].clone();
                    let profile = session["targets"]
                        .as_array()
                        .and_then(|list| list.iter().find(|t| t["id"] == id))
                        .cloned()
                        .unwrap_or_default();
                    for key in ["outputPreset", "outputBitrateKbps", "outputOrientation"] {
                        target[key] = profile.get(key).cloned().unwrap_or(Value::Null);
                    }
                    target
                })
                .collect()
        })
        .unwrap_or_default();
    merged["targets"] = Value::Array(targets);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prepared_targets_carry_the_session_profiles() {
        let prepared = json!({
            "defaultOutputPreset": "stream-safe-1080p30",
            "targets": [
                { "id": "yt", "platformBroadcastId": "b1", "outputPreset": "stream-safe-1080p30" },
                { "id": "v", "outputOrientation": "vertical" },
            ],
        });
        let session = json!({
            "defaultOutputPreset": "tutorial-720p30",
            "defaultBitrateKbps": 4000,
            "targets": [
                { "id": "yt", "outputPreset": "tutorial-720p30", "outputBitrateKbps": 4000 },
                { "id": "v", "outputOrientation": "vertical" },
            ],
        });
        let merged = session_prepared_streaming(&prepared, &session);
        assert_eq!(merged["defaultOutputPreset"], json!("tutorial-720p30"));
        assert_eq!(merged["targets"][0]["platformBroadcastId"], json!("b1"));
        assert_eq!(
            merged["targets"][0]["outputPreset"],
            json!("tutorial-720p30")
        );
        assert_eq!(merged["targets"][0]["outputBitrateKbps"], json!(4000));
        assert_eq!(merged["targets"][1]["outputOrientation"], json!("vertical"));
        assert_eq!(merged["targets"][1]["outputPreset"], Value::Null);
    }

    #[test]
    fn a_target_is_found_by_its_id() {
        let streaming = json!({ "targets": [{ "id": "a", "x": 1 }, { "id": "b" }] });
        assert_eq!(target_value(&streaming, "a").unwrap()["x"], json!(1));
        assert!(target_value(&streaming, "c").is_none());
        assert!(now_iso().ends_with('Z'));
    }
}
