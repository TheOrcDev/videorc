//! A backend for tests: the real client connects to it over a loopback
//! WebSocket, and the test decides what each request gets (a refusal too).

use std::sync::{Arc, Mutex};

use futures_util::{FutureExt, SinkExt, StreamExt};
use gpui::{TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch};
use tokio_tungstenite::tungstenite::Message;
use videorc_app_core::process::BackendBootstrap;
use videorc_app_core::smoke::gpui_tree::parse_gpui_tree;
use videorc_app_core::smoke::ui_tree::{UiNode, UiSelector};
use videorc_app_core::studio::StudioConfig;
use videorc_app_core::{
    BackendClient, BackendEvent, BackendState, ClientConfig, ConnectionState, Studio,
};
use videorc_protocol::BackendConnection;
use videorc_protocol::backend_proof::{ProofKey, prove_answer};

use crate::app::accounts::{self, AppAccounts};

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

/// The account every page reaches, over a studio from [`studio_alone`].
pub fn install_accounts(
    runtime: &tokio::runtime::Runtime,
    backend: &watch::Sender<BackendState>,
    studio: &Arc<Studio<BackendClient>>,
    cx: &mut TestAppContext,
) -> AppAccounts {
    let handle = runtime.handle().clone();
    let client = studio.backend().clone();
    let accounts = accounts::start(&handle, client, backend.subscribe(), studio.clone());
    let shared = accounts::Shared {
        accounts: accounts.clone(),
        studio: studio.clone(),
        runtime: handle,
        web: accounts::web_links(false),
        development: false,
    };
    cx.update(|cx| accounts::install(cx, shared));
    accounts
}

/// The backend says which of Videorc's two sites it reaches, in its own event.
pub fn reaches(accounts: &AppAccounts, origin: &str) {
    accounts.on_event(&BackendEvent::Untyped {
        event: videorc_app_core::accounts::methods::WEB_HOST_EVENT.into(),
        payload: json!({ "origin": origin }),
    });
}

/// What the window tells a screen reader, drawn afresh.
pub fn a11y_tree(window: &mut VisualTestContext) -> UiNode {
    window.update(|window, _| {
        window.activate_a11y_in_process();
        window.refresh();
    });
    window.run_until_parked();
    let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
    parse_gpui_tree(&dump).unwrap()
}

/// Every name and text in the window with one of Videorc's two sites in it.
pub fn sites_named(window: &mut VisualTestContext) -> Vec<String> {
    a11y_tree(window)
        .walk()
        .into_iter()
        .flat_map(|node| {
            [
                Some(&node.label),
                node.value.as_ref(),
                node.description.as_ref(),
            ]
        })
        .flatten()
        .filter(|text| text.contains("videorc.com") || text.contains("videorc.app"))
        .cloned()
        .collect()
}

/// A click in the middle of the one `role` with this name.
pub fn press(window: &mut VisualTestContext, role: &str, label: &str) {
    let tree = a11y_tree(window);
    let wanted = UiSelector {
        role: Some(role.into()),
        ..UiSelector::label(label)
    };
    let node = wanted.find(&tree);
    let node = node.unwrap_or_else(|| panic!("no {role} {label:?} in {:#?}", tree.walk()));
    let (x, y) = node.bounds.as_ref().expect("placed").center();
    let at = gpui::point(gpui::px(x as f32), gpui::px(y as f32));
    window.simulate_click(at, gpui::Modifiers::default());
    window.run_until_parked();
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

/// A studio over a backend that writes down the requests called `method`, by
/// their `key`, and answers everything else with [`not_here`].
pub struct Counting {
    pub studio: Arc<Studio<BackendClient>>,
    pub state: watch::Sender<BackendState>,
    pub runtime: tokio::runtime::Runtime,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Counting {
    pub fn start(method: &'static str, key: &'static str) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let wrote = asked.clone();
        let bootstrap = runtime.block_on(start(Arc::new(Mutex::new(
            move |called: &str, params: &Value| {
                if called == method {
                    let of = params[key].as_str().unwrap_or_default().to_string();
                    wrote.lock().unwrap().push(of);
                }
                Err(not_here())
            },
        ))));
        let (state, backend) = watch::channel(BackendState::Ready {
            generation: 1,
            bootstrap,
        });
        let (client, _) = {
            let _entered = runtime.enter();
            BackendClient::start(backend, ClientConfig::default())
        };
        let studio = Arc::new(Studio::new(Arc::new(client), StudioConfig::default()));
        let backend = studio.backend().clone();
        until("the backend is connected", || {
            matches!(backend.current_state(), ConnectionState::Connected { .. })
        });
        Self {
            studio,
            state,
            runtime,
            asked,
        }
    }

    /// What was asked for, once `count` of them came and nothing more is on
    /// its way.
    pub fn asked(&self, count: usize, cx: &mut gpui::TestAppContext) -> Vec<String> {
        let _entered = self.runtime.enter();
        until("the requests came", || {
            cx.run_until_parked();
            self.asked.lock().unwrap().len() >= count
        });
        // One too many would be right behind them; then a request of our own,
        // answered after everything sent before it.
        std::thread::sleep(std::time::Duration::from_millis(50));
        cx.run_until_parked();
        let _ = self
            .runtime
            .block_on(self.studio.backend().request("test.after", json!({})));
        self.asked.lock().unwrap().clone()
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "not in time: {what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Serves on a free loopback port of its own, on the current runtime.
pub async fn start(answers: Answers) -> BackendBootstrap {
    start_telling(answers, broadcast::channel(1).0).await
}

/// [`start`], and what is sent to `events` (`{ "event", "payload" }`) goes
/// out to the client as the backend's own.
pub async fn start_telling(answers: Answers, events: broadcast::Sender<Value>) -> BackendBootstrap {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(stream, port, answers.clone(), events.subscribe()));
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

async fn serve(
    stream: TcpStream,
    port: u16,
    answers: Answers,
    mut events: broadcast::Receiver<Value>,
) {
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
    loop {
        // The accept loop above holds the sender for as long as this runs.
        let message = tokio::select! {
            message = source.next() => message,
            Ok(event) = events.recv() => {
                if sink.send(Message::text(event.to_string())).await.is_err() {
                    return;
                }
                continue;
            }
        };
        let Some(Ok(message)) = message else {
            return;
        };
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
