//! Live captions against a stand-in for the caption service, over real HTTP
//! and a real socket.

use super::*;
use axum::extract::State;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::response::IntoResponse;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

struct Service {
    base: String,
    /// Said once in the audio's next answer.
    says: StdMutex<Option<&'static str>>,
    open: AtomicU64,
}

impl Service {
    async fn start() -> Arc<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service = Arc::new(Self {
            base: format!("127.0.0.1:{}", listener.local_addr().unwrap().port()),
            says: StdMutex::new(None),
            open: AtomicU64::new(0),
        });
        let app = axum::Router::new()
            .route(
                "/api/ai/captions/realtime-token",
                axum::routing::post(token),
            )
            .route("/api/ai/captions/usage", axum::routing::post(usage))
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

    fn open(&self) -> u64 {
        self.open.load(Ordering::SeqCst)
    }
}

async fn token(State(service): State<Arc<Service>>) -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({
        "token": "test-token",
        "url": format!("ws://{}/stream", service.base),
        "model": "test-model",
        "transport": "transcription",
        "subprotocols": ["ai-gateway-transcription.v1"],
        "inputAudioFormat": { "type": "audio/pcm", "rate": 16_000 },
        "leaseId": "test-lease",
        "leaseSeconds": 600,
        "remainingSeconds": 9_000,
    }))
}

async fn usage() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({ "ok": true }))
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

/// Every stream names its first line `turn-1`, as a provider that counts per
/// connection does.
async fn run_stream(service: Arc<Service>, mut socket: WebSocket) {
    service.open.fetch_add(1, Ordering::SeqCst);
    let text = |value: serde_json::Value| WsMessage::Text(value.to_string().into());
    let mut heard = 0usize;
    let mut turn = 0;
    while let Some(Ok(message)) = socket.recv().await {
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

async fn until(what: &str, seconds: u64, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while !done().await {
        assert!(Instant::now() < deadline, "waited {seconds} s for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Captions on from `from_seconds` into the recording until `line` landed,
/// then off, as `spawn_transcription_task` starts a task and turning captions
/// off ends it.
async fn captions_hear(
    state: &AppState,
    service: &Service,
    sequence: &CaptionSequence,
    from_seconds: f64,
    line: &'static str,
) {
    let stop = Arc::new(AtomicBool::new(false));
    let (sender, receiver) = mpsc::channel(TAP_CHANNEL_CAPACITY);
    let task = tokio::spawn(run_caption_session(CaptionSession {
        room_owner: None,
        bearer: "test-bearer".to_string(),
        client: VideorcApiClient::at_for_test(format!("http://{}", service.base)).unwrap(),
        language: None,
        receiver,
        capture_elapsed_seconds: from_seconds,
        session_client_id: "captions-restart-test".to_string(),
        sequence: sequence.clone(),
        state: state.clone(),
        stop: stop.clone(),
        present: Arc::new(AtomicBool::new(true)),
        mark_target: None,
        marker_utterance: std::sync::Mutex::new(Default::default()),
        room_clip_words: std::sync::Mutex::new(Default::default()),
        marker_buffer_epoch: std::sync::Mutex::new(None),
        audio_clock: std::sync::Mutex::new(None),
        point_tail: std::sync::Mutex::new(Default::default()),
        fast_stream_refused: None,
    }));
    let feeder = tokio::spawn(async move {
        let mut index = 0u64;
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        loop {
            tick.tick().await;
            let frame = AudioFrame {
                timestamp_micros: index * 20_000,
                captured_within: None,
                captured_at: Instant::now(),
                sample_rate: 48_000,
                channels: 1,
                samples: vec![0.1; 960],
            };
            index += 1;
            if sender.send(frame).await.is_err() {
                return;
            }
        }
    });
    until("the stream", 5, async || service.open() == 1).await;
    service.say(line);
    until("the line", 5, async || {
        let coordinator = state.captions.lock().await;
        coordinator.chunks.iter().any(|chunk| chunk.text == line)
    })
    .await;
    stop.store(true, Ordering::Release);
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("the task ends when captions go off")
        .unwrap();
    feeder.abort();
    until("the stream's end", 5, async || service.open() == 0).await;
}

/// Captions go off and on again in one recording: both streams call their
/// first line the same. Up to 0.39.12 the second stream's lines took the
/// first one's place in the subtitles.
#[tokio::test]
async fn captions_turned_off_and_on_keep_the_lines_before() {
    let _guard = caption_lifecycle_test_lock().lock().await;
    let service = Service::start().await;
    let (events, _) = tokio::sync::broadcast::channel(256);
    let state = AppState::new(
        "test-token".to_string(),
        0,
        events,
        crate::storage::Database::open_in_memory_for_tests(),
    );
    let sequence = CaptionSequence::default();
    captions_hear(&state, &service, &sequence, 0.0, "the first line").await;
    captions_hear(&state, &service, &sequence, 60.0, "the second line").await;
    let srt = render_srt(&state.captions.lock().await.chunks);
    let first = srt.find("the first line");
    let second = srt.find("the second line");
    assert!(first.is_some() && first < second, "{srt}");
}
