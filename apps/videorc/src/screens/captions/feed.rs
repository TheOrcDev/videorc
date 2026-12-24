//! The captions the page and the reader share (Electron's `useStudioCaptions`
//! and the captions part of `use-studio.tsx`): the lines from
//! `captions.update`, the plan's entitlements for the lock, and the rule
//! that starts captions with a session and stops them when the switch goes
//! off (`decideCaptionsRuntimeIntent`). The caption service's status is the
//! Studio's (`captions.status`).
//!
//! The bar on the stream and the recording is [`super::burn`]'s, driven
//! from here on every change.

use std::sync::Arc;

use gpui::{App, AppContext, Context, Entity, Global, Task};
use serde_json::Value;
use videorc_app_core::account::entitlements::{EntitlementGate, cloud_ai_upload_gate};
use videorc_app_core::captions::{self as c, Lines, RuntimeIntent, Status, StopRequests, methods};
use videorc_app_core::client::RpcError;
use videorc_app_core::livestream::captions_preflight;
use videorc_app_core::protocol::{EntitlementsSnapshot, RecordingState};
use videorc_app_core::user_error::{Failure, UserErrorContext, user_error_message};
use videorc_app_core::{BackendClient, BackendEvent, Studio, StudioSnapshot};

use super::burn::Burn;

pub type AppStudio = Studio<BackendClient>;

/// Electron's `toastUserError(error, { action: 'start', object: 'live
/// captions' })` as the page's alert line: plain words, never the request's
/// raw `captions.start failed: … (code)` text.
pub fn start_error_text(error: &RpcError) -> String {
    let copy = user_error_message(
        Failure::Rpc(error),
        Some(UserErrorContext {
            action: "start",
            object: "live captions",
        }),
    );
    format!("{}. {}", copy.title, copy.description)
}

/// The one feed, for the page and the reader window.
pub struct FeedGlobal(pub Entity<CaptionsFeed>);

impl Global for FeedGlobal {}

/// The feed, once [`install`] ran.
pub fn feed(cx: &App) -> Option<Entity<CaptionsFeed>> {
    cx.try_global::<FeedGlobal>().map(|global| global.0.clone())
}

/// Starts the feed. Call once, before the main window draws Captions.
pub fn install(
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    cx: &mut App,
) -> Entity<CaptionsFeed> {
    let feed = cx.new(|cx| CaptionsFeed::new(studio, runtime, cx));
    cx.set_global(FeedGlobal(feed.clone()));
    feed
}

/// The attempt's scope: a new scope may try once more
/// (`captionsAttemptScope`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Scope {
    enabled: bool,
    suppressed: bool,
    capture: Option<String>,
    language: String,
    generation: u64,
}

pub struct CaptionsFeed {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    lines: Lines,
    entitlements: Option<EntitlementsSnapshot>,
    entitlements_generation: Option<u64>,
    scope: Option<Scope>,
    start_attempted: bool,
    /// `captions.stop`, repeated until the backend says captions are off.
    stop: StopRequests,
    stop_overdue: bool,
    /// Steps [`StopRequests`] again; dropped with the need for it.
    stop_timer: Option<Task<()>>,
    pending: u32,
    was_capturing: bool,
    style_sent: Option<Value>,
    shown: Option<Value>,
    burn: Burn,
    /// The last start's failure, shown on the page until the next attempt.
    pub start_error: Option<String>,
}

impl CaptionsFeed {
    fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut snapshots = studio.watch();
        let mut events = studio.backend().subscribe();
        cx.spawn(async move |entity, cx| {
            loop {
                let event = tokio::select! {
                    changed = snapshots.changed() => {
                        if changed.is_err() { break; }
                        None
                    }
                    event = events.recv() => match event {
                        // Frames and the rest wake nothing here.
                        Ok(BackendEvent::Untyped { event, payload }) if wakes(&event) => {
                            Some(BackendEvent::Untyped { event, payload })
                        }
                        Ok(_) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                    },
                };
                snapshots.borrow_and_update();
                if entity
                    .update(cx, |this, cx| {
                        if let Some(event) = event {
                            this.on_event(event, cx);
                        }
                        this.drive(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            studio,
            runtime,
            lines: Lines::default(),
            entitlements: None,
            entitlements_generation: None,
            scope: None,
            start_attempted: false,
            stop: StopRequests::default(),
            stop_overdue: false,
            stop_timer: None,
            pending: 0,
            was_capturing: false,
            style_sent: None,
            shown: None,
            burn: Burn::default(),
            start_error: None,
        }
    }

    pub fn studio(&self) -> &Arc<AppStudio> {
        &self.studio
    }

    pub fn lines(&self) -> &Lines {
        &self.lines
    }

    pub fn status(&self) -> Status {
        Status::of(self.studio.snapshot().captions_status.as_ref())
    }

    /// `captionsCommandPending`: the switch and Retry wait for it.
    pub fn pending(&self) -> bool {
        self.pending > 0
    }

    /// Captions should be off, and the stop is taking too long.
    pub fn stop_overdue(&self) -> bool {
        self.stop_overdue
    }

    /// `cloudAiUploadGate`.
    /// The plan as last read (`entitlements.get`, then
    /// `entitlements.updated`); Output's quality lock reads it too.
    pub fn entitlements(&self) -> Option<&EntitlementsSnapshot> {
        self.entitlements.as_ref()
    }

    pub fn gate(&self) -> EntitlementGate {
        cloud_ai_upload_gate(self.entitlements.as_ref())
    }

    /// A talk-show room is open (Guests). Read in place: the feed asks on
    /// every Studio snapshot.
    pub fn room_open(&self) -> bool {
        self.studio.with_cloud(|state| {
            state
                .status
                .as_ref()
                .and_then(|status| status.room.as_ref())
                .is_some_and(|room| room["phase"].as_str() == Some("open"))
        })
    }

    fn show_id(&self) -> Option<String> {
        self.studio.with_cloud(|state| {
            state
                .status
                .as_ref()
                .and_then(|status| status.show.as_ref())
                .map(|show| show.id.clone())
        })
    }

    /// `captionsCaptureActive`: a recording or livestream runs, or a room
    /// is open. Never Clips' own buffer: captions send the microphone to a
    /// service, and the page promises that only for a take.
    pub fn capture_active(&self, snapshot: &StudioSnapshot) -> bool {
        self.room_open()
            || (!snapshot.session.status.replay_only
                && matches!(
                    snapshot.session.status.state,
                    RecordingState::Recording | RecordingState::Streaming
                ))
    }

    fn on_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        let BackendEvent::Untyped { event, payload } = event else {
            return;
        };
        let changed = match event.as_str() {
            methods::UPDATE_EVENT => self.lines.apply_update(&payload),
            methods::CLEARED_EVENT => self.lines.clear(),
            methods::OVERLAY_LAYOUT_EVENT => {
                self.burn.set_layout(payload);
                false
            }
            methods::ENTITLEMENTS_EVENT => {
                self.entitlements = read_entitlements(&payload).or(self.entitlements.take());
                true
            }
            _ => false,
        };
        if changed {
            cx.notify();
        }
    }

    /// The runtime rule, the session's rising edge, the style for the final
    /// copy, and the entitlements read on every connection.
    fn drive(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.studio.snapshot();
        let connected = self.studio.is_connected();
        let generation = snapshot.connection_generation;
        if connected && self.entitlements_generation != Some(generation) {
            self.entitlements_generation = Some(generation);
            self.read_entitlements(cx);
        }
        let capture = &snapshot.settings.capture_doc;
        let captions = &capture["captions"];
        let enabled = captions["enabled"].as_bool().unwrap_or(false);
        let language = captions["language"].as_str().unwrap_or("auto").to_string();
        let room_open = self.room_open();
        let capturing = self.capture_active(&snapshot);
        // The page and the reader redraw when what they show changes, not
        // on every Studio snapshot.
        let shown = serde_json::json!([
            captions,
            capture["video"],
            capture["sources"]["microphoneId"],
            capture["sources"]["microphoneName"],
            capture["layout"]["layoutPreset"],
            snapshot.captions_status,
            snapshot.session.owns_transport(),
            snapshot.session.is_session_active(),
            connected,
            room_open,
        ]);
        if self.shown.as_ref() != Some(&shown) {
            self.shown = Some(shown);
            cx.notify();
        }
        // `suppressCaptionsForSession`: "Go live without captions" for the
        // session it started (the Go Live dialog's or an agent's), or a
        // platform that can't caption.
        let suppressed = !room_open
            && (snapshot.captions_suppressed_for_session
                || captions_preflight::platform_unavailable_reason(platform()).is_some());
        if capturing && !self.was_capturing && self.lines.session_started() {
            cx.notify();
        }
        self.was_capturing = capturing;
        // The caption bar on the outputs.
        let status = Status::of(snapshot.captions_status.as_ref());
        let client = self.studio.backend().clone();
        self.burn.drive(
            &snapshot,
            self.lines.latest(),
            &status,
            room_open,
            capturing,
            connected,
            &client,
            &self.runtime,
            cx,
        );
        let scope = Scope {
            enabled,
            suppressed,
            capture: if room_open {
                Some(format!("room:{}", self.show_id().unwrap_or_default()))
            } else if capturing {
                Some(format!(
                    "capture:{}",
                    snapshot
                        .session
                        .status
                        .session_id
                        .clone()
                        .unwrap_or_default()
                ))
            } else {
                None
            },
            language: language.clone(),
            generation,
        };
        if self.scope.as_ref() != Some(&scope) {
            self.scope = Some(scope);
            self.start_attempted = false;
        }
        let intent = c::runtime_intent(
            enabled,
            suppressed,
            capturing,
            &status,
            self.start_attempted,
        );
        let can_ask = connected && !self.pending();
        // Out of touch, what the backend does isn't known: the next
        // connection starts over and asks at once.
        let stop = self.stop.step(
            connected && intent == RuntimeIntent::Stop,
            can_ask,
            cx.background_executor().now(),
        );
        if self.stop_overdue != stop.overdue {
            self.stop_overdue = stop.overdue;
            cx.notify();
        }
        self.stop_timer = stop.again_in.map(|wait| {
            let timer = cx.background_executor().timer(wait);
            cx.spawn(async move |entity, cx| {
                timer.await;
                let _ = entity.update(cx, |this, cx| this.drive(cx));
            })
        });
        if !can_ask {
            return;
        }
        match intent {
            RuntimeIntent::Start => {
                self.start_attempted = true;
                self.start(language, cx);
            }
            RuntimeIntent::Stop => {
                self.start_attempted = false;
                if stop.ask {
                    self.command(methods::STOP, Value::Null, cx);
                }
            }
            RuntimeIntent::None => {}
        }
        // The backend draws the captioned copy's cues after capture stops,
        // so every look the session had is mirrored there.
        let session_active = snapshot.session.owns_transport();
        if session_active && enabled && !suppressed {
            let style = c::style_params(captions);
            if self.style_sent.as_ref() != Some(&style) {
                self.style_sent = Some(style.clone());
                let client = self.studio.backend().clone();
                self.runtime.spawn(async move {
                    let _ = client.request(methods::STYLE_SET, style).await;
                });
            }
        } else {
            self.style_sent = None;
        }
    }

    pub(super) fn burn_mut(&mut self) -> &mut Burn {
        &mut self.burn
    }

    /// Runs the rules again (a read landed).
    pub(super) fn redrive(&mut self, cx: &mut Context<Self>) {
        self.drive(cx);
    }

    /// The latest line's dwell ran out.
    pub(super) fn dwell_ran_out(&mut self, ticket: u64, _cx: &mut Context<Self>) {
        let snapshot = self.studio.snapshot();
        let client = self.studio.backend().clone();
        self.burn.dwell_ran_out(
            ticket,
            self.lines.latest(),
            &snapshot.settings.capture_doc["captions"],
            &client,
            &self.runtime,
        );
    }

    /// `startCaptions(language)`: Retry, or the session's start.
    pub fn start(&mut self, language: String, cx: &mut Context<Self>) {
        self.start_error = None;
        self.lines.clear();
        self.command(methods::START, c::start_params(&language), cx);
    }

    fn command(&mut self, method: &'static str, params: Value, cx: &mut Context<Self>) {
        self.pending += 1;
        cx.notify();
        let client = self.studio.backend().clone();
        let job = self
            .runtime
            .spawn(async move { client.request(method, params).await });
        cx.spawn(async move |entity, cx| {
            let result = job.await;
            let _ = entity.update(cx, |this, cx| {
                this.pending = this.pending.saturating_sub(1);
                // The answer is the status too, should its event be lost.
                if method == methods::STOP
                    && let Ok(Ok(answer)) = &result
                    && answer["state"].is_string()
                {
                    this.studio.apply_captions_status(answer.clone());
                }
                if method == methods::START {
                    this.start_error = match result {
                        Ok(Ok(answer)) => {
                            let status = Status::of(Some(&answer));
                            (!status.is_active() && status.state != "ready").then(|| {
                                status.message.unwrap_or_else(|| {
                                    format!(
                                        "Live captions didn't start (status: {}).",
                                        status.state
                                    )
                                })
                            })
                        }
                        Ok(Err(error)) => Some(start_error_text(&error)),
                        Err(_) => Some("Live captions didn't start.".into()),
                    };
                }
                this.drive(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn read_entitlements(&mut self, cx: &mut Context<Self>) {
        let client = self.studio.backend().clone();
        let job = self
            .runtime
            .spawn(async move { client.request(methods::ENTITLEMENTS_GET, Value::Null).await });
        cx.spawn(async move |entity, cx| {
            if let Ok(Ok(answer)) = job.await {
                let _ = entity.update(cx, |this, cx| {
                    if let Some(snapshot) = read_entitlements(&answer) {
                        this.entitlements = Some(snapshot);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
}

/// The events the feed reads: its lines, the plan, and the cloud room.
fn wakes(event: &str) -> bool {
    matches!(
        event,
        methods::UPDATE_EVENT
            | methods::CLEARED_EVENT
            | methods::ENTITLEMENTS_EVENT
            | methods::OVERLAY_LAYOUT_EVENT
    ) || event.starts_with("cloud.")
}

fn read_entitlements(payload: &Value) -> Option<EntitlementsSnapshot> {
    serde_json::from_value(payload.clone())
        .ok()
        .or_else(|| serde_json::from_value(payload["snapshot"].clone()).ok())
}

/// `process.platform`'s words, as the caption rules read them.
pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        "linux"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bug hunt 2026-12-19 record 8.1: a refused `captions.start` never
    /// shows the method, the backend's message or its code.
    #[test]
    fn start_error_text_is_plain_words() {
        let refused = RpcError::new(
            "captions.start",
            "captions-start-failed",
            "speech engine exited with status 3",
        );
        let text = start_error_text(&refused);
        assert!(text.starts_with("Couldn't start live captions."), "{text}");
        assert!(!text.contains("captions.start"), "{text}");
        assert!(!text.contains("captions-start-failed"), "{text}");
        assert!(!text.contains("status 3"), "{text}");

        let offline = start_error_text(&RpcError::not_connected("captions.start"));
        assert!(
            offline.starts_with("Couldn't start live captions."),
            "{offline}"
        );
        assert!(offline.contains("reconnecting"), "{offline}");
        assert!(!offline.contains("not-connected"), "{offline}");
    }

    /// A backend that captions and refuses the first `refusals` stops, then
    /// stops. Its `captions.status` event is lost: the answer must do.
    mod refusing_backend {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use futures_util::{SinkExt, StreamExt};
        use serde_json::{Value, json};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};
        use tokio_tungstenite::tungstenite::Message;
        use videorc_app_core::process::BackendBootstrap;
        use videorc_protocol::backend_proof::{ProofKey, prove_answer};

        const TOKEN: &str = "11111111-2222-3333-4444-555555555555";
        const ADMIN: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        const PID: u32 = 4242;
        const START: u64 = 7;

        pub async fn start(refusals: usize) -> (BackendBootstrap, Arc<AtomicUsize>) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let stops = Arc::new(AtomicUsize::new(0));
            let counted = stops.clone();
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(serve(stream, port, refusals, counted.clone()));
                }
            });
            let bootstrap = BackendBootstrap {
                host: "127.0.0.1".into(),
                port,
                token: TOKEN.into(),
                admin_token: ADMIN.into(),
                pid: PID,
                start: Some(START),
                parent_pid: None,
                managed_asset_roots: None,
            };
            (bootstrap, stops)
        }

        async fn serve(stream: TcpStream, port: u16, refusals: usize, stops: Arc<AtomicUsize>) {
            let mut head = [0u8; 32];
            while stream.peek(&mut head).await.is_ok_and(|read| read < 21) {
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
            if head.starts_with(b"GET /supervisor/prove") {
                return prove(stream).await;
            }
            let Ok(socket) = tokio_tungstenite::accept_async(stream).await else {
                return;
            };
            let (mut sink, mut source) = socket.split();
            let ready = json!({
                "event": "backend.ready",
                "payload": { "host": "127.0.0.1", "port": port, "token": TOKEN, "pid": PID }
            });
            let _ = sink.send(Message::text(ready.to_string())).await;
            let mut status = json!({ "state": "live", "desiredEnabled": true });
            while let Some(Ok(message)) = source.next().await {
                let Message::Text(text) = message else {
                    continue;
                };
                let command: Value = serde_json::from_str(text.as_str()).unwrap();
                let answer = match command["method"].as_str().unwrap_or_default() {
                    "captions.stop" if stops.fetch_add(1, Ordering::SeqCst) < refusals => {
                        Err(json!({ "code": "backend-busy", "message": "Not now." }))
                    }
                    "captions.stop" => {
                        status = json!({ "state": "idle", "desiredEnabled": false });
                        Ok(status.clone())
                    }
                    "captions.status.get" => Ok(status.clone()),
                    "events.setIncluded" => Ok(json!({ "included": command["params"]["events"] })),
                    "events.setExcluded" => Ok(json!({ "excluded": command["params"]["events"] })),
                    _ => Err(json!({ "code": "not-here", "message": "Not in this test." })),
                };
                let reply = match answer {
                    Ok(payload) => json!({ "id": command["id"], "ok": true, "payload": payload }),
                    Err(error) => json!({ "id": command["id"], "ok": false, "error": error }),
                };
                if sink.send(Message::text(reply.to_string())).await.is_err() {
                    return;
                }
            }
        }

        /// The token-free proof the client asks for before it sends a token.
        async fn prove(mut stream: TcpStream) {
            let mut buffer = vec![0u8; 4096];
            let read = stream.read(&mut buffer).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let field = |name: &str| -> String {
                request
                    .split(&format!("{name}="))
                    .nth(1)
                    .unwrap_or_default()
                    .chars()
                    .take_while(char::is_ascii_alphanumeric)
                    .collect()
            };
            let key = ProofKey::parse(&field("key")).unwrap_or(ProofKey::Renderer);
            let token = match key {
                ProofKey::Renderer => TOKEN,
                ProofKey::Admin => ADMIN,
            };
            let proof = prove_answer(token, key, &field("challenge"), PID, Some(START));
            let body = json!({ "pid": PID, "start": START, "proof": proof }).to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
        }
    }

    /// Captions are off and the backend refuses to stop: the app asks again
    /// until it does, and says so meanwhile. The refused stop used to be the
    /// last one: the page read Off while the microphone went on to the
    /// service.
    #[gpui::test]
    fn a_refused_stop_is_repeated_until_captions_are_off(cx: &mut gpui::TestAppContext) {
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};
        use videorc_app_core::studio::StudioConfig;
        use videorc_app_core::{BackendState, ClientConfig};

        const REFUSALS: usize = 3;
        cx.executor().allow_parking();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (bootstrap, stops) = runtime.block_on(refusing_backend::start(REFUSALS));
        let (_backend, state) = tokio::sync::watch::channel(BackendState::Ready {
            generation: 1,
            bootstrap,
        });
        let (client, events) = BackendClient::start(state, ClientConfig::default());
        let studio = Arc::new(Studio::new(Arc::new(client), StudioConfig::default()));
        runtime.spawn(studio.clone().drive(events));
        let handle = runtime.handle().clone();
        let feed = cx.new(|cx| CaptionsFeed::new(studio, handle, cx));

        // The socket answers in real time; the feed's second is the test's.
        let until = |what: &str, done: &mut dyn FnMut(&CaptionsFeed) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                cx.run_until_parked();
                if feed.read_with(cx, |feed, _| done(feed)) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "{what}: {} asked, {:?}",
                    stops.load(Ordering::SeqCst),
                    feed.read_with(cx, |feed, _| (feed.status(), feed.pending()))
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let asked = |count: usize| {
            let stops = stops.clone();
            move |feed: &CaptionsFeed| stops.load(Ordering::SeqCst) == count && !feed.pending()
        };
        until("the first stop", &mut asked(1));
        for refused in 1..=REFUSALS {
            cx.executor().advance_clock(c::STOP_RETRY);
            until("the stop is asked again", &mut asked(refused + 1));
            if refused < REFUSALS {
                until("the page says so", &mut |feed| feed.stop_overdue());
            }
        }
        until("captions are off", &mut |feed| {
            feed.status().state == "idle" && !feed.stop_overdue()
        });

        // Off: nothing more is asked.
        cx.executor().advance_clock(c::STOP_RETRY * 5);
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(50));
        cx.run_until_parked();
        assert_eq!(stops.load(Ordering::SeqCst), REFUSALS + 1);
    }
}
