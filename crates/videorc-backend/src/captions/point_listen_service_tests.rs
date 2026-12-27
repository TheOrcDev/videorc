//! Plan 274, W97: Point's listening against a stand-in for the caption
//! service, over real HTTP and a real socket. 0.39.12 listened in 3 s pieces
//! whenever captions were off and never looked for a phrase in them, so with
//! only Point on nothing said ever marked.

use super::*;
use crate::cohost::CohostListening;
use crate::focus_zoom::SourcePoint;
use crate::videorc_api::CaptionChunkPurpose;
use axum::extract::State;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

/// How the stand-in answers a request for the fast stream.
#[derive(Clone, Copy, PartialEq)]
enum Stream {
    Granted,
    /// The web's switch is off.
    Off,
    /// The month's captions minutes are used up.
    MinutesUsed,
}

struct Service {
    base: String,
    stream: StdMutex<Stream>,
    /// Said once in the audio's next answer, on either way.
    says: StdMutex<Option<&'static str>>,
    asked: AtomicU64,
    sockets: AtomicU64,
    open: AtomicU64,
    most_open: AtomicU64,
    settled: StdMutex<Vec<f64>>,
    pieces: StdMutex<Vec<String>>,
    /// Every open stream ends when this changes, as a dropped connection does.
    cut: tokio::sync::watch::Sender<()>,
    /// Pieces wait this long for their answer.
    piece_delay: StdMutex<Duration>,
}

impl Service {
    async fn start(stream: Stream) -> Arc<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service = Arc::new(Self {
            base: format!("127.0.0.1:{}", listener.local_addr().unwrap().port()),
            stream: StdMutex::new(stream),
            says: StdMutex::new(None),
            asked: AtomicU64::new(0),
            sockets: AtomicU64::new(0),
            open: AtomicU64::new(0),
            most_open: AtomicU64::new(0),
            settled: StdMutex::new(Vec::new()),
            pieces: StdMutex::new(Vec::new()),
            cut: tokio::sync::watch::Sender::new(()),
            piece_delay: StdMutex::new(Duration::ZERO),
        });
        let app = axum::Router::new()
            .route(
                "/api/ai/captions/realtime-token",
                axum::routing::post(token),
            )
            .route("/api/ai/captions/usage", axum::routing::post(usage))
            .route("/api/ai/captions/chunks", axum::routing::post(piece))
            .route("/stream", axum::routing::get(stream_socket))
            .with_state(service.clone());
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        service
    }

    fn say(&self, words: &'static str) {
        *self.says.lock().unwrap() = Some(words);
    }

    fn sockets(&self) -> u64 {
        self.sockets.load(Ordering::SeqCst)
    }

    fn open(&self) -> u64 {
        self.open.load(Ordering::SeqCst)
    }

    fn pieces(&self) -> Vec<String> {
        self.pieces.lock().unwrap().clone()
    }
}

fn refusal(status: StatusCode, code: &str) -> axum::response::Response {
    (
        status,
        axum::Json(serde_json::json!({ "error": { "code": code, "message": "No stream." } })),
    )
        .into_response()
}

async fn token(State(service): State<Arc<Service>>) -> axum::response::Response {
    let asked = service.asked.fetch_add(1, Ordering::SeqCst) + 1;
    let stream = *service.stream.lock().unwrap();
    match stream {
        Stream::Off => refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "captions-realtime-disabled",
        ),
        Stream::MinutesUsed => refusal(
            StatusCode::TOO_MANY_REQUESTS,
            "captions-monthly-quota-exhausted",
        ),
        Stream::Granted => axum::Json(serde_json::json!({
            "token": "test-token",
            "url": format!("ws://{}/stream", service.base),
            "model": "test-model",
            "transport": "transcription",
            "subprotocols": ["ai-gateway-transcription.v1"],
            "inputAudioFormat": { "type": "audio/pcm", "rate": 16_000 },
            "leaseId": format!("lease-{asked}"),
            "leaseSeconds": 600,
            "remainingSeconds": 9_000,
        }))
        .into_response(),
    }
}

async fn usage(
    State(service): State<Arc<Service>>,
    axum::Json(body): axum::Json<serde_json::Value>,
) -> axum::Json<serde_json::Value> {
    let seconds = body
        .as_object()
        .and_then(|body| body.values().find_map(serde_json::Value::as_f64))
        .unwrap_or(-1.0);
    service.settled.lock().unwrap().push(seconds);
    axum::Json(serde_json::json!({ "ok": true }))
}

async fn piece(
    State(service): State<Arc<Service>>,
    form: axum::body::Bytes,
) -> axum::Json<serde_json::Value> {
    // The form's `purpose` part: which allowance the piece uses.
    let form = String::from_utf8_lossy(&form);
    let purpose = form
        .split_once("name=\"purpose\"\r\n\r\n")
        .and_then(|(_, rest)| rest.split_once("\r\n"))
        .map(|(purpose, _)| purpose.to_string())
        .expect("every piece names its purpose");
    service.pieces.lock().unwrap().push(purpose);
    let delay = *service.piece_delay.lock().unwrap();
    tokio::time::sleep(delay).await;
    let said = service.says.lock().unwrap().take().unwrap_or("and so on");
    axum::Json(serde_json::json!({
        "text": said,
        "chunkSeconds": 3,
        "remainingSeconds": 300_000,
        "monthlySecondsLimit": 360_000,
        "model": "test-model",
    }))
}

async fn stream_socket(
    State(service): State<Arc<Service>>,
    upgrade: WebSocketUpgrade,
) -> axum::response::Response {
    upgrade
        .protocols(["ai-gateway-transcription.v1"])
        .on_upgrade(move |socket| run_stream(service, socket))
        .into_response()
}

async fn run_stream(service: Arc<Service>, mut socket: WebSocket) {
    service.sockets.fetch_add(1, Ordering::SeqCst);
    let mut cut = service.cut.subscribe();
    let open = service.open.fetch_add(1, Ordering::SeqCst) + 1;
    service.most_open.fetch_max(open, Ordering::SeqCst);
    let text = |value: serde_json::Value| WsMessage::Text(value.to_string().into());
    let mut heard = 0usize;
    let mut turn = 0;
    loop {
        let message = tokio::select! {
            message = socket.recv() => message,
            _ = cut.changed() => break,
        };
        let Some(Ok(message)) = message else { break };
        match message {
            WsMessage::Text(frame) if frame.contains("audio-done") => {
                let _ = socket
                    .send(text(serde_json::json!({
                        "type": "finish",
                        "durationInSeconds": heard as f64 / 32_000.0,
                    })))
                    .await;
            }
            WsMessage::Text(_) => {
                let _ = socket
                    .send(text(serde_json::json!({ "type": "stream-start" })))
                    .await;
            }
            WsMessage::Binary(audio) => {
                heard += audio.len();
                let said = service.says.lock().unwrap().take();
                if let Some(said) = said {
                    turn += 1;
                    for kind in ["transcript-partial", "transcript-final"] {
                        let _ = socket
                            .send(text(serde_json::json!({
                                "type": kind,
                                "id": format!("turn-{turn}"),
                                "text": said,
                                "startSecond": (heard as f64 / 32_000.0 - 0.5).max(0.0),
                            })))
                            .await;
                    }
                }
            }
            WsMessage::Close(_) => break,
            _ => {}
        }
    }
    service.open.fetch_sub(1, Ordering::SeqCst);
}

/// One recording with a microphone that never stops, and the pointer still.
struct Capture {
    state: AppState,
    control: Arc<crate::say_point::PointControl>,
    present: Arc<AtomicBool>,
    /// Whether the microphone hears a voice or a silence.
    voice: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
    feeder: tokio::task::JoinHandle<()>,
}

const POINTER: SourcePoint = SourcePoint { x: 0.25, y: 0.75 };

impl Capture {
    async fn start(service: &Service, point: bool, sidekick: bool, captions: bool) -> Self {
        crate::secrets::scope_memory_secret_store_for_tests();
        crate::secrets::put_secret(crate::account::SESSION_TOKEN_SECRET, "test-session").unwrap();
        let (events, _) = tokio::sync::broadcast::channel(256);
        let state = AppState::new(
            "test-token".to_string(),
            0,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        );
        let control = state.compositor.lock().await.point.clone();
        control.set(&crate::protocol::PointSetParams {
            enabled: Some(true),
            consent: Some(true),
            ..Default::default()
        });
        {
            let mut coordinator = state.captions.lock().await;
            coordinator.point_voice_wanted = point;
            coordinator.listen_wanted = point || sidekick;
            coordinator.listen_started_at = Some(Instant::now());
            coordinator.desired_enabled = captions;
        }
        let present = Arc::new(AtomicBool::new(captions));
        let (sender, receiver) = mpsc::channel(TAP_CHANNEL_CAPACITY);
        let task = tokio::spawn(run_caption_session(CaptionSession {
            room_owner: None,
            bearer: "test-bearer".to_string(),
            client: VideorcApiClient::at_for_test(format!("http://{}", service.base)).unwrap(),
            language: None,
            receiver,
            capture_elapsed_seconds: 0.0,
            session_client_id: "captions-point-test".to_string(),
            sequence: CaptionSequence::default(),
            state: state.clone(),
            stop: Arc::new(AtomicBool::new(false)),
            present: present.clone(),
            mark_target: Some(crate::clip_marks::MarkTarget {
                session_id: "point-test".to_string(),
                records_to_file: true,
            }),
            marker_utterance: std::sync::Mutex::new(Default::default()),
            room_clip_words: std::sync::Mutex::new(Default::default()),
            marker_buffer_epoch: std::sync::Mutex::new(None),
            audio_clock: std::sync::Mutex::new(None),
            point_tail: std::sync::Mutex::new(Default::default()),
            fast_stream_refused: None,
        }));
        let pointer = control.clone();
        let voice = Arc::new(AtomicBool::new(true));
        let speaking = voice.clone();
        let feeder = tokio::spawn(async move {
            let mut index = 0u64;
            let mut tick = tokio::time::interval(Duration::from_millis(20));
            loop {
                tick.tick().await;
                let now = Instant::now();
                pointer.push_pointer_for_test(now, POINTER);
                // A 20 ms frame.
                let level = if speaking.load(Ordering::Acquire) {
                    0.2
                } else {
                    0.0
                };
                let samples = (0..960)
                    .map(|sample| if sample % 96 < 48 { level } else { -level })
                    .collect();
                let frame = AudioFrame {
                    timestamp_micros: index * 20_000,
                    captured_within: None,
                    captured_at: now,
                    sample_rate: 48_000,
                    channels: 1,
                    samples,
                };
                index += 1;
                if sender.send(frame).await.is_err() {
                    return;
                }
            }
        });
        Self {
            state,
            control,
            present,
            voice,
            task,
            feeder,
        }
    }

    /// Point, Sidekick and captions as their switches leave them.
    async fn switch(&self, point: bool, sidekick: bool, captions: bool) {
        let mut coordinator = self.state.captions.lock().await;
        coordinator.point_voice_wanted = point;
        coordinator.listen_wanted = point || sidekick;
        coordinator.desired_enabled = captions;
        self.present.store(captions, Ordering::Release);
    }

    fn marked(&self) -> bool {
        self.control.marking(Instant::now())
    }

    async fn hearing(&self) -> crate::protocol::PointHearing {
        crate::compositor::point_status(&self.state).await.hearing
    }

    async fn end(self) {
        // The microphone closes the way a capture's end closes it.
        self.state.captions.lock().await.listen_wanted = false;
        self.state.captions.lock().await.desired_enabled = false;
        self.feeder.abort();
        tokio::time::timeout(Duration::from_secs(10), self.task)
            .await
            .expect("the task ends with the capture")
            .unwrap();
    }
}

async fn until(what: &str, seconds: u64, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while !done().await {
        assert!(Instant::now() < deadline, "waited {seconds} s for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn point_alone_listens_on_the_fast_stream_and_marks() {
    let _guard = caption_lifecycle_test_lock().lock().await;
    let service = Service::start(Stream::Granted).await;
    let capture = Capture::start(&service, true, false, false).await;
    until("the fast stream", 5, async || service.sockets() == 1).await;
    until("Point to say it listens", 5, async || {
        let hearing = capture.hearing().await;
        hearing.on && hearing.reason_code.is_none()
    })
    .await;
    service.say("okay look at this");
    until("the mark", 2, async || capture.marked()).await;
    assert!(service.pieces().is_empty(), "nothing went up in pieces");
    // The lease is settled as soon as the recording ends.
    capture.end().await;
    until("the settled lease", 5, async || {
        service.settled.lock().unwrap().len() == 1
    })
    .await;
    assert_eq!(service.open(), 0);
}

/// The web switch off (its answer alone decides): the pieces mark, later,
/// and Point says so.
#[tokio::test]
async fn without_the_fast_stream_the_pieces_mark_and_point_says_later() {
    let _guard = caption_lifecycle_test_lock().lock().await;
    for (stream, reason) in [
        (Stream::Off, "marks-later"),
        (Stream::MinutesUsed, "captions-minutes-used"),
    ] {
        let service = Service::start(stream).await;
        let capture = Capture::start(&service, true, false, false).await;
        service.say("okay look at this");
        until("the mark", 20, async || capture.marked()).await;
        let hearing = capture.hearing().await;
        assert!(hearing.on);
        assert_eq!(hearing.reason_code.as_deref(), Some(reason));
        assert_eq!(service.sockets(), 0);
        assert_eq!(
            service.asked.load(Ordering::SeqCst),
            1,
            "one question, not one per piece"
        );
        assert!(
            service.pieces().iter().all(|purpose| purpose == "listen"),
            "the pieces use the listening allowance"
        );
        capture.end().await;
    }
}

/// Sidekick first, then Point, then captions on and off, then Point off: one
/// task and never two streams; the stream runs exactly while captions or
/// Point want it.
#[tokio::test]
async fn one_stream_serves_point_captions_and_sidekick_in_any_order() {
    let _guard = caption_lifecycle_test_lock().lock().await;
    let service = Service::start(Stream::Granted).await;
    let capture = Capture::start(&service, false, true, false).await;
    until("Sidekick's first piece", 20, async || {
        !service.pieces().is_empty()
    })
    .await;
    assert_eq!(
        service.asked.load(Ordering::SeqCst),
        0,
        "Sidekick alone never asks for the stream"
    );

    capture.switch(true, true, false).await;
    until("Point's stream", 20, async || service.open() == 1).await;
    service.say("look at this");
    until("the mark", 2, async || capture.marked()).await;
    capture.control.clear();

    // Captions on and off again leave Point's stream alone.
    capture.switch(true, true, true).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    capture.switch(true, true, false).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!((service.sockets(), service.open()), (1, 1));
    service.say("circle this");
    until("a mark after captions went off", 2, async || {
        capture.marked()
    })
    .await;

    // Point off, Sidekick stays: back to pieces, the lease settled.
    let pieces = service.pieces().len();
    capture.switch(false, true, false).await;
    until("the stream to end", 5, async || service.open() == 0).await;
    until("Sidekick's next piece", 20, async || {
        service.pieces().len() > pieces
    })
    .await;
    assert_eq!(service.settled.lock().unwrap().len(), 1);

    // Captions first this time, Point joins them.
    capture.switch(false, true, true).await;
    until("the captions' stream", 20, async || service.open() == 1).await;
    capture.switch(true, true, true).await;
    capture.control.clear();
    service.say("look at that");
    until("a mark beside captions", 2, async || capture.marked()).await;
    assert_eq!(service.sockets(), 2);
    assert_eq!(service.most_open.load(Ordering::SeqCst), 1);
    capture.end().await;
}

/// The month's minutes run out while Point listens: the next request falls
/// back to the pieces, and turning Point off and on asks again.
#[tokio::test]
async fn point_off_and_on_asks_the_service_again() {
    let _guard = caption_lifecycle_test_lock().lock().await;
    let service = Service::start(Stream::Off).await;
    let capture = Capture::start(&service, true, true, false).await;
    until("the refusal", 5, async || {
        service.asked.load(Ordering::SeqCst) == 1
    })
    .await;
    // The web switch turns on: no new app version and no new recording.
    *service.stream.lock().unwrap() = Stream::Granted;
    capture.switch(false, true, false).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    capture.switch(true, true, false).await;
    until("the stream", 20, async || service.open() == 1).await;
    capture.end().await;
}

/// The stream ends during a silence and the service gives no other one: no
/// piece goes up that could tell Point, and still it says at once that marks
/// come later.
#[tokio::test]
async fn a_stream_lost_in_a_silence_never_leaves_point_saying_it_listens() {
    let _guard = caption_lifecycle_test_lock().lock().await;
    for (answer, reason) in [
        (Stream::Off, "marks-later"),
        (Stream::MinutesUsed, "captions-minutes-used"),
    ] {
        let service = Service::start(Stream::Granted).await;
        let capture = Capture::start(&service, true, false, false).await;
        until("Point to say it listens", 5, async || {
            let hearing = capture.hearing().await;
            hearing.on && hearing.reason_code.is_none()
        })
        .await;
        capture.voice.store(false, Ordering::Release);
        *service.stream.lock().unwrap() = answer;
        service.cut.send_replace(());
        until("the stream to end", 5, async || service.open() == 0).await;
        until("Point to say what is left", 20, async || {
            capture.hearing().await.reason_code.as_deref() == Some(reason)
        })
        .await;
        assert!(service.pieces().is_empty(), "a silence never goes up");
        capture.end().await;
    }
}

/// Sidekick already listens in pieces when Point turns on: Point's stream
/// isn't open yet, so Point gets ready, and says it listens once it is open.
#[tokio::test]
async fn point_joining_sidekick_says_it_listens_only_once_the_stream_is_open() {
    let _guard = caption_lifecycle_test_lock().lock().await;
    let service = Service::start(Stream::Granted).await;
    let capture = Capture::start(&service, false, true, false).await;
    until("Sidekick to listen", 20, async || {
        capture.state.captions.lock().await.listen_ready
    })
    .await;
    // Stands for the running task, which this test holds itself.
    capture.state.captions.lock().await.task = Some(tokio::spawn(std::future::pending()));
    let hearing = sync_listen_for_point(&capture.state).await;
    assert_eq!(
        (hearing.on, hearing.reason_code.as_deref()),
        (true, Some("starting"))
    );
    until("Point to say it listens", 20, async || {
        let hearing = capture.hearing().await;
        hearing.on && hearing.reason_code.is_none()
    })
    .await;
    assert_eq!(service.open(), 1);
    if let Some(task) = capture.state.captions.lock().await.task.take() {
        task.abort();
    }
    capture.end().await;
}

/// The move to the fast stream waits a moment for the piece on its way. When
/// the service is slower than that, the lost seconds are counted.
#[tokio::test]
async fn a_piece_given_up_for_the_stream_counts_as_lost_audio() {
    let _guard = caption_lifecycle_test_lock().lock().await;
    let service = Service::start(Stream::Granted).await;
    *service.piece_delay.lock().unwrap() = Duration::from_secs(30);
    let capture = Capture::start(&service, false, true, false).await;
    until("a piece on its way", 20, async || {
        !service.pieces().is_empty()
    })
    .await;
    // Nothing else waits: only the piece on its way can be lost.
    capture.voice.store(false, Ordering::Release);
    let lost = CAPTION_AUDIO_MILLIS_DROPPED.load(Ordering::Relaxed);
    capture.switch(true, true, false).await;
    until("the stream", 20, async || service.open() == 1).await;
    let lost = CAPTION_AUDIO_MILLIS_DROPPED.load(Ordering::Relaxed) - lost;
    assert!(lost >= 2_900, "only {lost} ms counted");
    capture.end().await;
}

/// A talk-show room closed: Point no longer says it can't hear there.
#[tokio::test]
async fn point_stops_naming_the_talk_show_once_the_room_closes() {
    let _guard = caption_lifecycle_test_lock().lock().await;
    let service = Service::start(Stream::Granted).await;
    let capture = Capture::start(&service, false, false, false).await;
    capture.control.set_hearing(crate::protocol::PointHearing {
        on: false,
        reason_code: Some("talk-show".to_string()),
        message: None,
    });
    cloud_host::ownership_lost(&capture.state, "show-a").await;
    assert_eq!(
        capture.hearing().await.reason_code.as_deref(),
        Some("no-capture")
    );
    capture.end().await;
}

/// Two streams in one recording (captions off and on, or Point) name their
/// first line alike. 0.39.12 numbered every task's sockets from 1, so the
/// second stream's lines took the first one's place in the subtitles.
#[tokio::test]
async fn a_second_stream_in_a_recording_keeps_the_first_ones_lines() {
    let _guard = caption_lifecycle_test_lock().lock().await;
    let service = Service::start(Stream::Granted).await;
    let capture = Capture::start(&service, true, false, false).await;
    let lines = async || {
        let coordinator = capture.state.captions.lock().await;
        let mut lines: Vec<(u64, String, f64)> = coordinator
            .chunks
            .iter()
            .map(|chunk| (chunk.seq, chunk.text.clone(), chunk.offset_seconds))
            .collect();
        lines.sort_by_key(|line| line.0);
        lines
    };
    until("the first stream", 5, async || service.open() == 1).await;
    service.say("the first line");
    until("the first line", 3, async || lines().await.len() == 1).await;
    // Point off and Sidekick on, then Point on again: pieces in between.
    capture.switch(false, true, false).await;
    until("the first stream's end", 5, async || service.open() == 0).await;
    capture.switch(true, true, false).await;
    until("the second stream", 20, async || service.open() == 1).await;
    service.say("the second line");
    until("the second line", 3, async || {
        lines().await.iter().any(|line| line.1 == "the second line")
    })
    .await;
    let lines = lines().await;
    assert_eq!(lines[0].1, "the first line");
    // One timeline over both ways of listening.
    assert!(
        lines.windows(2).all(|pair| pair[0].2 < pair[1].2),
        "{lines:?}"
    );
    capture.end().await;
}

/// Point says "Listening" only over an open stream, and a refused one never
/// says a wrong thing about listening itself.
#[test]
fn hearing_says_what_reaches_point() {
    use FastStreamRefusal::{MinutesUsed, Unavailable};
    let code = |listening: CohostListening, stream| {
        let hearing = point_hearing_of(&listening, stream);
        (hearing.on, hearing.reason_code)
    };
    let on = || CohostListening::on(None);
    assert_eq!(code(on(), FastStream::Open), (true, None));
    for (listening, stream, reason) in [
        (on(), FastStream::Closed, "starting"),
        (CohostListening::starting(), FastStream::Closed, "starting"),
        (on(), FastStream::Refused(Unavailable), "marks-later"),
        (
            on(),
            FastStream::Refused(MinutesUsed),
            "captions-minutes-used",
        ),
    ] {
        assert_eq!(code(listening, stream), (true, Some(reason.into())));
    }
    assert_eq!(
        code(
            CohostListening::blocked("listen-monthly-quota-exhausted", "Used up."),
            FastStream::Refused(MinutesUsed)
        ),
        (false, Some("listen-monthly-quota-exhausted".into()))
    );
    assert_eq!(CaptionChunkPurpose::Listen.as_str(), "listen");
}
