//! A backend for tests: the real client connects to it over a loopback
//! WebSocket, and the test decides what each request gets (a refusal too).

use std::sync::{Arc, Mutex};

use futures_util::{FutureExt, SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;
use videorc_app_core::process::BackendBootstrap;
use videorc_app_core::studio::StudioConfig;
use videorc_app_core::{BackendClient, BackendEvent, BackendState, ClientConfig, Studio};
use videorc_protocol::BackendConnection;
use videorc_protocol::backend_proof::{ProofKey, prove_answer};

const TOKEN: &str = "11111111-2222-3333-4444-555555555555";
const ADMIN: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const PID: u32 = 4242;
const START: u64 = 7;

/// What the test answers to a request: the payload, or the refusal.
pub type Answers = Arc<Mutex<dyn FnMut(&str, &Value) -> Result<Value, Value> + Send>>;

/// The refusal for everything a test doesn't care about.
pub fn not_here() -> Value {
    json!({ "code": "not-here", "message": "Not in this test." })
}

/// A runtime that runs nothing by itself: a request a page sends stays out.
pub fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// A studio with no backend behind it: only [`land`] changes it. Keep the
/// sender for as long as the studio is used.
pub fn studio_alone() -> (watch::Sender<BackendState>, Arc<Studio<BackendClient>>) {
    let (state, backend) = watch::channel(BackendState::Starting {
        generation: 0,
        attempt: None,
    });
    let (client, _) = BackendClient::start(backend, ClientConfig::default());
    let studio = Studio::new(Arc::new(client), StudioConfig::default());
    (state, Arc::new(studio))
}

/// What the studio does with `event` at once, before it waits for anything.
/// It never yields, so a page built right before has had no turn yet.
pub fn land(studio: &Studio<BackendClient>, event: BackendEvent) {
    let _ = studio.handle_event(event).now_or_never();
}

/// The backend's first word on a connection: the studio reads as connected.
pub fn ready() -> BackendEvent {
    BackendEvent::Ready(BackendConnection {
        host: "127.0.0.1".into(),
        port: 1,
        token: TOKEN.into(),
        pid: PID,
        parent_pid: None,
    })
}

/// Serves on a free loopback port of its own, on the current runtime.
pub async fn start(answers: Answers) -> BackendBootstrap {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(stream, port, answers.clone()));
        }
    });
    BackendBootstrap {
        host: "127.0.0.1".into(),
        port,
        token: TOKEN.into(),
        admin_token: ADMIN.into(),
        pid: PID,
        start: Some(START),
        parent_pid: None,
        managed_asset_roots: None,
    }
}

async fn serve(stream: TcpStream, port: u16, answers: Answers) {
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
    while let Some(Ok(message)) = source.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        let command: Value = serde_json::from_str(text.as_str()).unwrap();
        let params = &command["params"];
        let answer = match command["method"].as_str().unwrap_or_default() {
            "events.setIncluded" => Ok(json!({ "included": params["events"] })),
            "events.setExcluded" => Ok(json!({ "excluded": params["events"] })),
            method => (answers.lock().unwrap())(method, params),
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
