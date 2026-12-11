//! Plan 255: the SRT input setting and its camera, as the Studio holds them
//! (`hooks/srt-input-host.tsx`, `lib/srt-input-view.ts`).
//!
//! Once connected, the core reads `srtInput.get` until an answer lands
//! (until then Go Live asks as if there were no signal), then follows
//! `srtInput.changed`. Lagged events read it again. Every read and change
//! carries a revision, so an answer older than the last event or change is
//! dropped.

use std::time::Duration;

use serde_json::{Value, json};
use videorc_protocol::{
    SRT_CAMERA_ID, SrtCameraSignal, SrtInputConnection, SrtInputSetParams, SrtInputState,
    StartSessionParams,
};

use super::session::SessionStartIntent;
use super::{StartOutcome, Studio, StudioBackend};
use crate::notices::{NoticeCommand, ToastRequest};
use crate::user_error::{self, Failure, UserErrorContext};

pub const GET_METHOD: &str = "srtInput.get";
pub const SET_METHOD: &str = "srtInput.set";
pub const RENEW_METHOD: &str = "srtInput.renewPassphrase";
pub const CHANGED_EVENT: &str = "srtInput.changed";

/// `FIRST_READ_RETRY_MS` and `MAX_READ_RETRY_MS`.
const FIRST_READ_RETRY: Duration = Duration::from_secs(1);
const MAX_READ_RETRY: Duration = Duration::from_secs(10);

pub mod copy {
    pub const TITLE: &str = "SRT input";
    pub const DESCRIPTION: &str = "Adds the SRT Camera to the camera list in Sources.";
    pub const BETA: &str = "Beta";
    pub const LIP_SYNC_NOTE: &str =
        "This camera arrives late. Set the microphone sync offset in the audio mixer to match.";
    pub const PORT_REFUSED: &str = "Choose a port from 1024 to 65535.";

    pub const PORT: &str = "Port";
    pub const PORT_DESCRIPTION: &str = "Senders connect to this computer on this port.";
    pub const PASSPHRASE: &str = "Passphrase";
    pub const PASSPHRASE_DESCRIPTION: &str =
        "Every sender needs it. Senders without it are refused.";
    pub const PASSPHRASE_NOT_LOADED: &str = "Not loaded";
    pub const COPY: &str = "Copy";
    pub const COPIED: &str = "Copied";
    pub const NEW_PASSPHRASE: &str = "New passphrase";
    pub const RENEW_TITLE: &str = "Make a new passphrase?";
    pub const RENEW_DESCRIPTION: &str =
        "Every sender needs the new one. A sender with the old one is refused.";
    pub const KEEP_PASSPHRASE: &str = "Keep passphrase";
    pub const SAVING: &str = "Saving…";
    pub const CONNECTION: &str = "Connection";
    pub const CONNECTION_DESCRIPTION: &str =
        "How the sender reaches this computer. A slower link needs more time.";

    /// D15: the Go Live ask's words (`SRT_NO_SIGNAL_CONFIRM`).
    pub const NO_SIGNAL_TITLE: &str = "Go live anyway?";
    pub const NO_SIGNAL: &str = "The SRT Camera has no signal.";
    pub const GO_LIVE_ANYWAY: &str = "Go live anyway";
    pub const GO_BACK: &str = "Go back";
    /// D15 for an agent's `go_live`, which has no dialog to ask in.
    pub const ALLOW_NO_SIGNAL_HINT: &str = "Pass allowNoSignal: true to go live anyway.";
    /// `headlessSrtNoSignalRefusal`: [`NO_SIGNAL`], then [`ALLOW_NO_SIGNAL_HINT`].
    pub const HEADLESS_NO_SIGNAL: &str =
        "The SRT Camera has no signal. Pass allowNoSignal: true to go live anyway.";
    /// The toast after a start the check refused.
    pub const NO_SIGNAL_START_TITLE: &str = "The SRT Camera has no signal";
    pub const NO_SIGNAL_START_DESCRIPTION: &str = "Go Live opens again to ask before it starts.";
}

/// D11: a Connection, never a number; each label shows its latency.
pub const CONNECTION_OPTIONS: [(SrtInputConnection, &str, &str); 3] = [
    (
        SrtInputConnection::CableOrThisComputer,
        "cableOrThisComputer",
        "Cable or this computer · 0 ms",
    ),
    (SrtInputConnection::Wifi, "wifi", "Wi-Fi · 120 ms"),
    (
        SrtInputConnection::Internet,
        "internet",
        "Internet · 500 ms",
    ),
];

/// The wire name of a Connection, as [`CONNECTION_OPTIONS`] lists it.
pub fn connection_id(connection: SrtInputConnection) -> &'static str {
    match connection {
        SrtInputConnection::CableOrThisComputer => "cableOrThisComputer",
        SrtInputConnection::Wifi => "wifi",
        SrtInputConnection::Internet => "internet",
    }
}

/// The Connection a Select value names.
pub fn parse_connection(id: &str) -> Option<SrtInputConnection> {
    CONNECTION_OPTIONS
        .iter()
        .find(|(_, option, _)| *option == id)
        .map(|(value, ..)| *value)
}

/// `parseSrtPort`: digits only, from 1024 to 65535.
pub fn parse_port(text: &str) -> Result<u16, &'static str> {
    let trimmed = text.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(copy::PORT_REFUSED);
    }
    trimmed
        .parse::<u16>()
        .ok()
        .filter(|port| *port >= 1024)
        .ok_or(copy::PORT_REFUSED)
}

/// What the surfaces read: the state (`None` until the backend answers)
/// and whether a change runs, which locks their controls.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SrtInputView {
    pub state: Option<SrtInputState>,
    pub pending: bool,
}

impl SrtInputView {
    /// D9: the setting exists only where the backend supports it.
    pub fn supported(&self) -> Option<&SrtInputState> {
        self.state.as_ref().filter(|state| state.supported)
    }

    /// The camera's settings show only while the input is on.
    pub fn enabled(&self) -> Option<&SrtInputState> {
        self.supported().filter(|state| state.enabled)
    }
}

/// [`SrtInputView`] and the revision that drops stale answers.
#[derive(Debug, Default)]
pub(super) struct SrtInputCore {
    pub view: SrtInputView,
    revision: u64,
    /// Events were lost: the state may be old until the next answer.
    stale: bool,
    /// The changes sent and not yet answered.
    changes: usize,
}

impl SrtInputCore {
    /// A read or change starts: its answer counts only if nothing newer
    /// came first.
    pub fn begin(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }

    /// `srtInput.changed`: the newest state, whatever is in flight.
    pub fn changed(&mut self, state: SrtInputState) {
        self.revision += 1;
        self.stale = false;
        self.view.state = Some(state);
    }

    /// Events were lost: the next read runs even with a state, and a read
    /// already in flight no longer counts.
    pub fn mark_stale(&mut self) {
        self.revision += 1;
        self.stale = true;
    }

    pub fn wants_read(&self) -> bool {
        self.stale || self.view.state.is_none()
    }

    /// An answer for `revision`; dropped when an event or change came
    /// after it.
    pub fn answered(&mut self, revision: u64, state: SrtInputState) -> bool {
        if revision != self.revision {
            return false;
        }
        self.stale = false;
        self.view.state = Some(state);
        true
    }

    /// The connection closed: nothing is known until the next one reads.
    pub fn forget(&mut self) {
        self.revision += 1;
        self.stale = false;
        self.view = SrtInputView::default();
    }

    /// A change starts: its answer counts only if nothing newer came first.
    pub fn change_started(&mut self) -> u64 {
        self.changes += 1;
        self.view.pending = true;
        self.begin()
    }

    pub fn change_ended(&mut self) {
        self.changes = self.changes.saturating_sub(1);
        self.view.pending = self.changes > 0;
    }

    /// [`ask_facts`] on the state. While stale, the signal is unknown: the
    /// lost events may have said the picture stopped.
    pub fn ask_facts(&self, going: &Value) -> Option<AskFacts> {
        let mut state = self.view.state.clone();
        if self.stale
            && let Some(state) = &mut state
        {
            state.status.signal = SrtCameraSignal::Waiting;
        }
        ask_facts(state.as_ref(), going)
    }
}

/// A composition that streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leg {
    Main,
    Vertical,
}

/// `srtAskFacts`: what the SRT Camera's ask covers. An answer holds only
/// while these stay the same; counters, the rate, the detail line and a
/// refusal are not facts the streamer answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskFacts {
    pub signal: SrtCameraSignal,
    pub legs: Vec<Leg>,
    pub port: Option<u16>,
}

/// `srtAskFacts`: the facts to ask about, or `None` when there is nothing
/// to ask. `going` is shaped as `session.start` sends it: `sources`,
/// `layout`, `scene`, `simulcast` and `streaming`.
pub fn ask_facts(state: Option<&SrtInputState>, going: &Value) -> Option<AskFacts> {
    if state.is_some_and(|state| !state.enabled)
        || going["sources"]["cameraId"].as_str() != Some(SRT_CAMERA_ID)
    {
        return None;
    }
    // Before the first read the signal is unknown: ask, as for none.
    let signal = state.map_or(SrtCameraSignal::Waiting, |state| state.status.signal);
    if !matches!(
        signal,
        SrtCameraSignal::Waiting | SrtCameraSignal::UnsupportedCodec
    ) {
        return None;
    }
    let legs: Vec<Leg> = streamed_legs(going)
        .into_iter()
        .filter(|(_, layout, scene)| leg_shows_camera(layout, *scene))
        .map(|(leg, ..)| leg)
        .collect();
    (!legs.is_empty()).then(|| AskFacts {
        signal,
        legs,
        port: state.map(|state| state.port),
    })
}

fn object<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|value| value.is_object())
}

/// `streamedLegs`: with a vertical leg, vertical destinations take it and
/// every other one takes the main composition; without one, every
/// destination takes the main composition. A recording streams none.
fn streamed_legs(going: &Value) -> Vec<(Leg, &Value, Option<&Value>)> {
    let streaming = &going["streaming"];
    if streaming["enabled"] != true {
        return Vec::new();
    }
    let simulcast = object(going, "simulcast");
    let on: Vec<&Value> = streaming["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|target| target["enabled"] == true)
        .collect();
    let vertical =
        |target: &&Value| simulcast.is_some() && target["outputOrientation"] == "vertical";
    let mut legs = Vec::new();
    if on.iter().any(|target| !vertical(target)) {
        legs.push((Leg::Main, &going["layout"], object(going, "scene")));
    }
    if let Some(leg) = simulcast
        && on.iter().any(vertical)
    {
        legs.push((Leg::Vertical, &leg["layout"], object(leg, "scene")));
    }
    legs
}

/// `legShowsCamera`: the backend composites the picked camera unless the
/// leg's scene has no visible camera, its camera is hidden, or its preset
/// is screen-only. Freeform keeps the camera whatever the preset.
fn leg_shows_camera(layout: &Value, scene: Option<&Value>) -> bool {
    if let Some(scene) = scene {
        return scene["sources"].as_array().is_some_and(|sources| {
            sources
                .iter()
                .any(|source| source["kind"] == "camera" && source["visible"] == true)
        });
    }
    if layout["sourceVisibility"]["camera"] == false {
        return false;
    }
    if layout["arrangementMode"] == "freeform" {
        return true;
    }
    !matches!(
        layout["layoutPreset"].as_str(),
        Some("screen-only" | "vertical-screen-only")
    )
}

/// Where the Go Live dialog goes on (`GoOnPath`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoOnPath {
    /// The primary: Go live.
    Confirm,
    /// "Go live on {ready}" after a partial setup.
    Partial,
}

/// The Go Live dialog's "Go live anyway?" (`srtAskPath`, `srtAccepted`):
/// the path it is up for, and the facts the streamer said "Go live anyway"
/// to while the dialog is open. A closed dialog starts a new one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NoSignalAsk {
    pub path: Option<GoOnPath>,
    accepted: Vec<AskFacts>,
}

impl NoSignalAsk {
    /// `goOn`: `Some(go_live_anyway)` to go on now, `None` when the ask
    /// opens for `path`.
    pub fn go_on(&mut self, path: GoOnPath, facts: Option<AskFacts>) -> Option<bool> {
        if let Some(facts) = &facts
            && !self.accepted.contains(facts)
        {
            self.path = Some(path);
            return None;
        }
        self.path = None;
        Some(facts.is_some())
    }

    /// "Go live anyway": `facts` (as they are now) are accepted, then the
    /// path the ask was up for goes on.
    pub fn go_live_anyway(&mut self, facts: Option<AskFacts>) -> Option<(GoOnPath, bool)> {
        let path = self.path?;
        if let Some(facts) = &facts {
            self.accepted.push(facts.clone());
        }
        self.go_on(path, facts).map(|anyway| (path, anyway))
    }

    /// The facts for the path the ask is up for, as they are now. Nothing
    /// left to ask (the signal came back, or the camera no longer streams):
    /// the ask closes without going live.
    pub fn follow(&mut self, facts: Option<&AskFacts>) {
        if facts.is_none() {
            self.path = None;
        }
    }
}

/// The start gave the SRT check's `refusal` (`gate.refusal !== null`).
pub(super) fn refused_by(outcome: &StartOutcome, refusal: Option<&str>) -> bool {
    matches!(outcome, StartOutcome::Refused { message } if Some(message.as_str()) == refusal)
}

/// A sender refused just now says why (D17's line), under the ask.
pub fn ask_detail(state: Option<&SrtInputState>) -> Option<&str> {
    state
        .filter(|state| state.status.refusal.is_some())
        .map(|state| state.status.detail.as_str())
}

/// `targetsLeftOut` (`lib/go-live-left-out.ts`): the destinations on in
/// `saved` that `sent` leaves out. A failed setup turns the flag off and
/// keeps the id, so either form counts as off.
pub fn targets_left_out(saved: &Value, sent: &Value) -> Vec<String> {
    let ids = |streaming: &Value| -> Vec<String> {
        streaming["enabledTargetIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    };
    let sent_ids = ids(sent);
    let on = |id: &String| {
        sent_ids.contains(id)
            && sent["targets"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|target| target["id"] == id.as_str())
                .is_none_or(|target| target["enabled"] != false)
    };
    ids(saved).into_iter().filter(|id| !on(id)).collect()
}

impl<B: StudioBackend> Studio<B> {
    /// Reads the state once kicked (a new connection, lost events), until
    /// it lands. [`Self::drive`] runs it.
    pub(super) async fn read_srt_input_when_kicked(&self) {
        loop {
            self.srt_input_kick.notified().await;
            let mut delay = FIRST_READ_RETRY;
            while self.is_connected() && self.lock().srt_input.wants_read() {
                let revision = self.lock().srt_input.begin();
                let answer = self
                    .backend
                    .sources_request(GET_METHOD, json!({}))
                    .await
                    .and_then(|value| {
                        super::backend::read_json::<SrtInputState>(GET_METHOD, value)
                    });
                match answer {
                    Ok(state) => {
                        if self.lock().srt_input.answered(revision, state) {
                            self.publish();
                        }
                    }
                    Err(error) => {
                        self.config.logger.warn(format!(
                            "[srt-input] status failed ({}): {}",
                            error.code, error.message
                        ));
                        tokio::select! {
                            () = tokio::time::sleep(delay) => {
                                delay = (delay * 2).min(MAX_READ_RETRY);
                            }
                            () = self.srt_input_kick.notified() => delay = FIRST_READ_RETRY,
                        }
                    }
                }
            }
        }
    }

    /// `goLiveSrtAskFacts`: the facts for a Go Live to `streaming` (this
    /// attempt's destinations), as the dialog and an agent's `go_live` ask.
    /// A Go Live always streams. In an open talk show the cloud streams the
    /// Show stage, not this camera.
    pub(super) fn srt_ask_facts(&self, streaming: &Value) -> Option<AskFacts> {
        if self.talk_show_room_open() {
            return None;
        }
        let mut inner = self.lock();
        let view = inner.settings_view();
        let intent = SessionStartIntent::livestream(view.capture.record_enabled);
        let going = json!({
            "sources": view.capture_doc["sources"],
            "layout": view.capture_doc["layout"],
            "scene": inner.start_scene().ok().flatten(),
            "simulcast": inner.start_simulcast(&view, intent, Some(streaming.clone())),
            "streaming": streaming,
        });
        inner.srt_input.ask_facts(&going)
    }

    /// The Go Live dialog's facts for `path`: "Go live on {ready}" sends the
    /// partial setup's destinations, the confirm this attempt's.
    pub fn go_live_srt_ask(&self, path: GoOnPath) -> Option<AskFacts> {
        let state = self.go_live_now();
        let streaming = match (path, state.partial) {
            (GoOnPath::Partial, Some(partial)) => partial.streaming,
            _ => self.sent_streaming(&state.excluded),
        };
        self.srt_ask_facts(&streaming)
    }

    /// `srtCameraHasNoSignal` on the exact `session.start` parameters.
    /// Never in an open talk show.
    pub(super) fn srt_camera_has_no_signal(&self, params: &StartSessionParams) -> bool {
        if self.talk_show_room_open() {
            return false;
        }
        let going = serde_json::to_value(params).unwrap_or_default();
        self.lock().srt_input.ask_facts(&going).is_some()
    }

    /// `askAgainAfterSrtRefusal`: after a start the check refused, the
    /// toast, then Go Live opens again as the same attempt: without what
    /// the start left out, "Go live without captions" as chosen.
    pub(super) async fn ask_again_after_srt_refusal(&self, left_out: Vec<String>) {
        let without_captions = self.snapshot().captions_suppressed_for_session;
        self.post(vec![NoticeCommand::Show(
            ToastRequest::warning(copy::NO_SIGNAL_START_TITLE)
                .id("srt-no-signal-start")
                .description(copy::NO_SIGNAL_START_DESCRIPTION)
                .finish(),
        )]);
        self.open_go_live_with(left_out, without_captions).await;
    }

    pub(super) fn srt_input_changed(&self, payload: serde_json::Value) {
        match serde_json::from_value::<SrtInputState>(payload) {
            Ok(state) => {
                self.lock().srt_input.changed(state);
                self.publish();
            }
            Err(error) => self
                .config
                .logger
                .warn(format!("[srt-input] {CHANGED_EVENT} did not read: {error}")),
        }
    }

    /// `set(params)`: asks for the change. `Err` carries the sentence the
    /// surface shows.
    pub async fn set_srt_input(&self, params: SrtInputSetParams) -> Result<(), String> {
        let params = serde_json::to_value(params).unwrap_or_else(|_| json!({}));
        self.change_srt_input(SET_METHOD, params, "change").await
    }

    /// `renewPassphrase()`: a new passphrase; every sender needs it.
    pub async fn renew_srt_passphrase(&self) -> Result<(), String> {
        self.change_srt_input(RENEW_METHOD, json!({}), "renew")
            .await
    }

    async fn change_srt_input(
        &self,
        method: &'static str,
        params: serde_json::Value,
        action: &'static str,
    ) -> Result<(), String> {
        if !self.is_connected() {
            return Err(crate::editor::inspector::copy::OFFLINE_LOCK_REASON.to_string());
        }
        let revision = self.lock().srt_input.change_started();
        self.publish();
        let answer = self
            .backend
            .sources_request(method, params)
            .await
            .and_then(|value| super::backend::read_json::<SrtInputState>(method, value));
        let result = {
            let mut inner = self.lock();
            inner.srt_input.change_ended();
            match answer {
                Ok(state) => {
                    inner.srt_input.answered(revision, state);
                    Ok(())
                }
                Err(error) => {
                    let copy = user_error::user_error_message(
                        Failure::Rpc(&error),
                        Some(UserErrorContext {
                            action,
                            object: "the SRT input",
                        }),
                    );
                    self.config
                        .logger
                        .warn(format!("[srt-input] {}: {}", copy.title, error.message));
                    Err(format!("{}. {}", copy.title, copy.description))
                }
            }
        };
        self.publish();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(supported: bool, enabled: bool) -> SrtInputState {
        serde_json::from_value(json!({
            "supported": supported, "enabled": enabled, "port": 9000,
            "connection": "wifi", "latencyMs": 120, "passphrase": "secret",
            "cameraId": videorc_protocol::SRT_CAMERA_ID,
            "cameraName": "SRT Camera (port 9000)",
            "status": {"listening": false, "signal": "waiting", "senderConnected": false,
                       "senderSession": 0, "framesDecoded": 0,
                       "detail": "Waiting for SRT stream on port 9000"}
        }))
        .unwrap()
    }

    #[test]
    fn a_port_is_digits_from_1024_to_65535() {
        assert_eq!(parse_port(" 9000 "), Ok(9000));
        assert_eq!(parse_port("1024"), Ok(1024));
        assert_eq!(parse_port("65535"), Ok(65535));
        for refused in ["", "1023", "65536", "90a0", "-9000", "+9000", "9000.0"] {
            assert_eq!(parse_port(refused), Err(copy::PORT_REFUSED), "{refused:?}");
        }
    }

    #[test]
    fn connections_round_trip_through_their_select_values() {
        for (connection, id, _) in CONNECTION_OPTIONS {
            assert_eq!(connection_id(connection), id);
            assert_eq!(parse_connection(id), Some(connection));
        }
        assert_eq!(parse_connection("lan"), None);
    }

    #[test]
    fn an_answer_older_than_an_event_is_dropped() {
        let mut core = SrtInputCore::default();
        let read = core.begin();
        core.changed(state(true, true));
        assert!(!core.answered(read, state(true, false)));
        assert!(core.view.enabled().is_some(), "the event's state stands");

        let change = core.begin();
        assert!(core.answered(change, state(true, false)));
        assert!(core.view.enabled().is_none());

        core.forget();
        assert_eq!(core.view, SrtInputView::default());
    }

    #[test]
    fn lost_events_read_the_state_again_until_an_answer_lands() {
        let mut core = SrtInputCore::default();
        assert!(core.wants_read());
        core.changed(state(true, true));
        assert!(!core.wants_read());
        let in_flight = core.begin();
        core.mark_stale();
        assert!(core.wants_read(), "the state may be old");
        assert!(!core.answered(in_flight, state(true, true)));
        assert!(core.wants_read(), "a read sent before the loss is dropped");
        let read = core.begin();
        assert!(core.answered(read, state(true, true)));
        assert!(!core.wants_read());
        core.mark_stale();
        core.changed(state(true, true));
        assert!(!core.wants_read(), "a fresh event counts as an answer");
    }

    #[test]
    fn a_stale_signal_asks_as_before_the_first_read() {
        let mut core = SrtInputCore::default();
        let going = going(json!({}));
        core.changed(with_signal(SrtCameraSignal::Receiving));
        assert_eq!(core.ask_facts(&going), None);
        core.mark_stale();
        assert_eq!(
            core.ask_facts(&going).map(|facts| facts.signal),
            Some(SrtCameraSignal::Waiting),
            "the lost events may have said the picture stopped"
        );
        let read = core.begin();
        assert!(core.answered(read, with_signal(SrtCameraSignal::Receiving)));
        assert_eq!(core.ask_facts(&going), None);
    }

    #[test]
    fn changes_keep_the_controls_pending_until_the_last_one_ends() {
        let mut core = SrtInputCore::default();
        core.change_started();
        core.change_started();
        core.change_ended();
        assert!(core.view.pending, "the second change still runs");
        core.change_ended();
        assert!(!core.view.pending);
    }

    #[test]
    fn the_view_hides_the_camera_where_unsupported_or_off() {
        let view = |state| SrtInputView {
            state,
            pending: false,
        };
        assert!(view(None).supported().is_none());
        assert!(view(Some(state(false, true))).supported().is_none());
        assert!(view(Some(state(true, false))).enabled().is_none());
        assert!(view(Some(state(true, true))).enabled().is_some());
    }

    fn with_signal(signal: SrtCameraSignal) -> SrtInputState {
        let mut srt = state(true, true);
        srt.status.signal = signal;
        srt
    }

    /// Destinations that are on; `vertical` ones stream the vertical leg.
    fn streaming_to(targets: &[(&str, bool)]) -> serde_json::Value {
        let targets: Vec<_> = targets
            .iter()
            .map(|(id, vertical)| {
                let mut target = json!({"id": id, "enabled": true});
                if *vertical {
                    target["outputOrientation"] = json!("vertical");
                }
                target
            })
            .collect();
        json!({"enabled": !targets.is_empty(), "targets": targets})
    }

    /// What goes out: the SRT Camera picked, in a layout that shows it,
    /// streamed to Twitch (and TikTok's vertical leg when one is armed).
    fn going(layout: serde_json::Value) -> serde_json::Value {
        let mut main = json!({"layoutPreset": "screen-camera"});
        main.as_object_mut()
            .unwrap()
            .extend(layout.as_object().cloned().unwrap_or_default());
        json!({
            "sources": {"cameraId": videorc_protocol::SRT_CAMERA_ID},
            "layout": main,
            "streaming": streaming_to(&[("twitch", false)]),
        })
    }

    fn with_vertical(mut going: serde_json::Value, preset: &str) -> serde_json::Value {
        going["simulcast"] = json!({"layout": {"layoutPreset": preset}});
        going["streaming"] = streaming_to(&[("twitch", false), ("tiktok", true)]);
        going
    }

    fn asks(srt: Option<&SrtInputState>, going: &serde_json::Value) -> bool {
        ask_facts(srt, going).is_some()
    }

    #[test]
    fn it_asks_only_while_waiting_or_on_a_codec_it_cannot_show() {
        let going = going(json!({}));
        assert!(asks(Some(&with_signal(SrtCameraSignal::Waiting)), &going));
        assert!(asks(
            Some(&with_signal(SrtCameraSignal::UnsupportedCodec)),
            &going
        ));
        assert!(!asks(
            Some(&with_signal(SrtCameraSignal::Receiving)),
            &going
        ));
        assert!(!asks(Some(&with_signal(SrtCameraSignal::Holding)), &going));
        assert!(asks(None, &going), "an unknown state counts as waiting");
        assert!(!asks(Some(&state(true, false)), &going), "the input is off");
        let mut other = going.clone();
        other["sources"]["cameraId"] = json!("camera:avfoundation-native:00");
        assert!(!asks(None, &other), "only the SRT Camera");
        other["sources"] = json!({});
        assert!(!asks(None, &other));
    }

    #[test]
    fn it_asks_only_when_a_streamed_leg_shows_the_camera() {
        let waiting = state(true, true);
        let srt = Some(&waiting);
        assert!(!asks(srt, &going(json!({"layoutPreset": "screen-only"}))));
        assert!(!asks(
            srt,
            &going(json!({"layoutPreset": "vertical-screen-only"}))
        ));
        assert!(!asks(
            srt,
            &going(json!({"sourceVisibility": {"camera": false, "capture": true}}))
        ));
        assert!(
            asks(
                srt,
                &going(json!({"layoutPreset": "screen-only", "arrangementMode": "freeform"}))
            ),
            "freeform always shows the camera"
        );
        let with_scene = |sources: serde_json::Value| {
            let mut going = going(json!({}));
            going["scene"] = json!({"sources": sources});
            going
        };
        assert!(asks(
            srt,
            &with_scene(json!([{"kind": "camera", "visible": true}]))
        ));
        assert!(!asks(
            srt,
            &with_scene(json!([{"kind": "camera", "visible": false}]))
        ));
        assert!(!asks(srt, &with_scene(json!([]))));
        assert!(
            asks(
                srt,
                &with_vertical(
                    going(json!({"layoutPreset": "screen-only"})),
                    "vertical-camera-bottom"
                )
            ),
            "a vertical leg with the camera counts over a screen-only main leg"
        );
    }

    #[test]
    fn only_the_legs_that_stream_count() {
        let waiting = state(true, true);
        let srt = Some(&waiting);
        let mut recording = going(json!({}));
        recording["streaming"] = serde_json::Value::Null;
        assert!(!asks(srt, &recording), "a recording never asks");
        let mut vertical_only = with_vertical(going(json!({})), "vertical-screen-only");
        vertical_only["streaming"] = streaming_to(&[("tiktok", true)]);
        assert!(
            !asks(srt, &vertical_only),
            "the main layout streams nowhere"
        );
        assert!(asks(
            srt,
            &with_vertical(going(json!({})), "vertical-screen-only")
        ));
        let mut vertical_without_leg = going(json!({}));
        vertical_without_leg["streaming"] = streaming_to(&[("tiktok", true)]);
        assert!(
            asks(srt, &vertical_without_leg),
            "with no vertical leg, every destination takes the main one"
        );
    }

    #[test]
    fn the_facts_are_the_signal_the_streamed_legs_and_the_port() {
        let waiting = state(true, true);
        let base = ask_facts(Some(&waiting), &going(json!({}))).unwrap();
        assert_eq!(base.legs, vec![Leg::Main]);
        let vertical = with_vertical(going(json!({})), "vertical-camera-bottom");
        let mut codec = waiting.clone();
        codec.status.signal = SrtCameraSignal::UnsupportedCodec;
        let mut port = waiting.clone();
        port.port = 9001;
        for differs in [
            ask_facts(Some(&waiting), &vertical),
            ask_facts(Some(&codec), &going(json!({}))),
            ask_facts(Some(&port), &going(json!({}))),
        ] {
            assert_ne!(differs.as_ref(), Some(&base));
        }
        let mut incidental = waiting.clone();
        incidental.status.frames_decoded = 99;
        incidental.status.fps = Some(30.0);
        incidental.status.detail = "Waiting for SRT".into();
        incidental.status.refusal = Some(videorc_protocol::SrtSenderRefusal::WrongPassphrase);
        assert_eq!(
            ask_facts(Some(&incidental), &going(json!({}))),
            Some(base),
            "counters, the rate, the detail line and a refusal change nothing"
        );
    }

    #[test]
    fn the_dialog_asks_once_per_facts_while_it_is_open() {
        let waiting = state(true, true);
        let facts = ask_facts(Some(&waiting), &going(json!({})));
        let mut ask = NoSignalAsk::default();
        assert_eq!(
            ask.go_on(GoOnPath::Confirm, None),
            Some(false),
            "nothing to ask"
        );
        assert_eq!(ask.go_on(GoOnPath::Confirm, facts.clone()), None);
        assert_eq!(ask.path, Some(GoOnPath::Confirm), "the ask is up");
        assert_eq!(
            ask.go_live_anyway(facts.clone()),
            Some((GoOnPath::Confirm, true))
        );
        assert_eq!(ask.path, None);
        assert_eq!(
            ask.go_on(GoOnPath::Partial, facts.clone()),
            Some(true),
            "the answer holds for the same facts"
        );
        let mut port = waiting.clone();
        port.port = 9001;
        let moved = ask_facts(Some(&port), &going(json!({})));
        assert_eq!(
            ask.go_on(GoOnPath::Partial, moved.clone()),
            None,
            "new facts ask again"
        );
        ask.follow(moved.as_ref());
        assert_eq!(ask.path, Some(GoOnPath::Partial));
        ask.follow(None);
        assert_eq!(ask.path, None, "the signal came back: the ask closes");
        ask = NoSignalAsk::default();
        assert_eq!(
            ask.go_on(GoOnPath::Confirm, facts),
            None,
            "a closed dialog forgets"
        );
        assert_eq!(ask.go_live_anyway(None), Some((GoOnPath::Confirm, false)));
        assert_eq!(NoSignalAsk::default().go_live_anyway(None), None);
    }

    #[test]
    fn the_ask_shows_a_refused_senders_detail_line() {
        let mut srt = state(true, true);
        assert_eq!(ask_detail(Some(&srt)), None);
        srt.status.refusal = Some(videorc_protocol::SrtSenderRefusal::SecondSender);
        assert_eq!(
            ask_detail(Some(&srt)),
            Some("Waiting for SRT stream on port 9000")
        );
        assert_eq!(ask_detail(None), None);
    }

    #[test]
    fn an_agent_reads_the_dialogs_sentence_and_how_to_go_on() {
        assert_eq!(
            copy::HEADLESS_NO_SIGNAL,
            format!("{} {}", copy::NO_SIGNAL, copy::ALLOW_NO_SIGNAL_HINT)
        );
        assert_eq!(
            copy::HEADLESS_NO_SIGNAL,
            "The SRT Camera has no signal. Pass allowNoSignal: true to go live anyway."
        );
    }

    #[test]
    fn a_start_left_out_the_destinations_its_streaming_turned_off() {
        let saved = json!({
            "enabledTargetIds": ["a", "b", "c"],
            "targets": [{"id": "a", "enabled": true}, {"id": "b", "enabled": true},
                        {"id": "c", "enabled": true}],
        });
        let sent = json!({
            "enabledTargetIds": ["a", "c"],
            "targets": [{"id": "a", "enabled": true}, {"id": "b", "enabled": false},
                        {"id": "c", "enabled": false}],
        });
        assert_eq!(targets_left_out(&saved, &sent), vec!["b", "c"]);
        assert!(targets_left_out(&saved, &saved).is_empty());
    }
}
