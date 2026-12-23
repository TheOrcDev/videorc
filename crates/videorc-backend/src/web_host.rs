//! Which of Videorc's two web hosts this run talks to (W105).
//!
//! The first host is always asked first, with a public request that carries
//! no token. Only when it cannot be reached, and the second one answers as
//! Videorc does, do the account's requests move to the second. The choice
//! lives in memory: the next launch starts from the first host again.

use std::sync::LazyLock;
use std::time::Duration;

use chrono::Utc;
use tokio::sync::watch;
use videorc_protocol::web_hosts::{WEB_ORIGINS, is_unreachable};

use crate::service_flags::{SERVICE_FLAGS_PATH, parse_service_flags};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);
const PROBE_MAX_BYTES: usize = 64 * 1024;

/// The app hears a change (it opens Videorc's pages on the same host).
pub const CHANGED_EVENT: &str = "webHost.changed";

static ACTIVE: LazyLock<watch::Sender<usize>> = LazyLock::new(|| watch::Sender::new(0));
static FIRST_CHOICE: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();

/// The host a release build's requests go to now.
pub fn active_origin() -> &'static str {
    let index = *ACTIVE.borrow();
    WEB_ORIGINS[index]
}

/// What the app reads and hears: `{ origin }`, one of the two.
pub fn status() -> serde_json::Value {
    serde_json::json!({ "origin": active_origin() })
}

/// Tells the app each time the host changes.
pub async fn tell_app(state: crate::state::AppState) {
    let mut active = ACTIVE.subscribe();
    while active.changed().await.is_ok() {
        state.emit_event(CHANGED_EVENT, status());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Probe {
    /// Videorc's own answer.
    Videorc,
    /// Something answered, but not as Videorc does: a wrong certificate, an
    /// error status, a block page.
    Other,
    Unreachable,
}

async fn probe(client: &reqwest::Client, origin: &str) -> Probe {
    let mut response = match client
        .get(format!("{origin}{SERVICE_FLAGS_PATH}"))
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) if is_unreachable(error.is_connect(), error.is_timeout(), &error) => {
            return Probe::Unreachable;
        }
        Err(_) => return Probe::Other,
    };
    if response.status() != reqwest::StatusCode::OK {
        return Probe::Other;
    }
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        if body.len() + chunk.len() > PROBE_MAX_BYTES {
            return Probe::Other;
        }
        body.extend_from_slice(&chunk);
    }
    match std::str::from_utf8(&body).map(|text| parse_service_flags(text, Utc::now())) {
        Ok(Ok(_)) => Probe::Videorc,
        _ => Probe::Other,
    }
}

/// The host to use, or `None` when neither could be told (offline): the
/// caller keeps the one it has.
async fn pick(client: &reqwest::Client, origins: [&str; 2]) -> Option<usize> {
    if probe(client, origins[0]).await != Probe::Unreachable {
        return Some(0);
    }
    (probe(client, origins[1]).await == Probe::Videorc).then_some(1)
}

fn probe_client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(PROBE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(crate::performance_check::desktop_user_agent())
        .build()
        .ok()
}

/// Asks again which host can be reached. Answers whether the choice changed.
/// A development build has one host (`api_base_url`), so nothing is asked.
pub async fn choose() -> bool {
    if cfg!(debug_assertions) {
        return false;
    }
    let Some(client) = probe_client() else {
        return false;
    };
    let Some(index) = pick(&client, WEB_ORIGINS).await else {
        return false;
    };
    let changed = ACTIVE.send_if_modified(|active| std::mem::replace(active, index) != index);
    if changed {
        tracing::info!("[web-host] now using {}", WEB_ORIGINS[index]);
    }
    changed
}

/// Waits for this run's first choice, so the first signed-in request does
/// not go to a host that cannot be reached.
pub async fn ready() {
    FIRST_CHOICE
        .get_or_init(|| async {
            choose().await;
        })
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::routing::get;
    use axum::{Json, Router};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A host answering `status`, and how often it was asked. It fails the
    /// test when a probe carries a credential.
    async fn host(status: StatusCode, flags: bool) -> (String, Arc<AtomicUsize>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let app = Router::new().route(
            SERVICE_FLAGS_PATH,
            get(move |headers: axum::http::HeaderMap| {
                count.fetch_add(1, Ordering::SeqCst);
                assert!(!headers.contains_key("authorization"));
                assert!(!headers.contains_key("cookie"));
                async move {
                    let body = if flags {
                        serde_json::json!({ "version": 1 })
                    } else {
                        serde_json::json!("blocked by your provider")
                    };
                    (status, Json(body))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (origin, asked)
    }

    /// A port nothing listens on.
    async fn unreachable_host() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    }

    #[tokio::test]
    async fn the_second_host_is_used_only_when_the_first_cannot_be_reached() {
        let client = probe_client().unwrap();
        let (second, asked) = host(StatusCode::OK, true).await;
        for (status, flags) in [
            (StatusCode::OK, true),
            (StatusCode::OK, false),
            (StatusCode::UNAUTHORIZED, false),
            (StatusCode::INTERNAL_SERVER_ERROR, false),
            (StatusCode::TEMPORARY_REDIRECT, false),
        ] {
            let (first, _) = host(status, flags).await;
            assert_eq!(pick(&client, [&first, &second]).await, Some(0), "{status}");
        }
        assert_eq!(asked.load(Ordering::SeqCst), 0, "a reached host is kept");

        let gone = unreachable_host().await;
        assert_eq!(pick(&client, [&gone, &second]).await, Some(1));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_tls_fault_on_the_first_host_is_not_unreachable() {
        // Speaks plain HTTP where TLS is expected: reached, and wrong.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let first = format!("https://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut hello = [0_u8; 1024];
            let _ = socket.read(&mut hello).await;
            let _ = socket.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await;
            let _ = socket.read(&mut hello).await;
        });
        let (second, asked) = host(StatusCode::OK, true).await;
        let client = probe_client().unwrap();
        assert_eq!(pick(&client, [&first, &second]).await, Some(0));
        assert_eq!(asked.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_reset_during_the_tls_handshake_is_unreachable() {
        // What one UAE provider does to a blocked name.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let first = format!("https://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let (mut socket, _) = listener.accept().await.unwrap();
            // Closing with the rest of the hello unread sends a reset.
            let _ = socket.read(&mut [0_u8; 16]).await;
        });
        let (second, _) = host(StatusCode::OK, true).await;
        let client = probe_client().unwrap();
        assert_eq!(pick(&client, [&first, &second]).await, Some(1));
    }

    #[tokio::test]
    async fn a_second_host_that_is_not_videorc_is_never_used() {
        let client = probe_client().unwrap();
        let gone = unreachable_host().await;
        let (block_page, _) = host(StatusCode::OK, false).await;
        assert_eq!(pick(&client, [&gone, &block_page]).await, None);
        let also_gone = unreachable_host().await;
        assert_eq!(pick(&client, [&gone, &also_gone]).await, None);
    }
}
