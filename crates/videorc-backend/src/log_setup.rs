//! The engine's log: what goes to stderr, and from there into the app's log
//! file. Every line passes here.

use std::io::Write;

use tracing::{Level, Metadata};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Libraries log from `info` up.
fn may_be_logged(target: &str, level: Level) -> bool {
    level <= Level::INFO
        || target
            .split("::")
            .next()
            .is_some_and(|name| name.starts_with("videorc"))
}

/// A line as it is written. Long warnings are cut after their start.
fn tidy(line: &str) -> String {
    const CUT_AFTER: &str = "taking too much time:";
    let line = match line.split_once(CUT_AFTER) {
        Some((start, _)) => format!("{start}{CUT_AFTER} …\n"),
        None => line.to_string(),
    };
    crate::support_bundle::clean_log_text(&line)
}

/// Stderr writer that reports every write as successful even when the real
/// write fails (e.g. the parent process died and the pipe broke). See
/// [`init`] for why log writes must never be able to kill the backend. It is
/// handed one whole line at a time.
struct FailSilentStderr;

impl Write for FailSilentStderr {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let line = tidy(&String::from_utf8_lossy(buf));
        let _ = std::io::stderr().write_all(line.as_bytes());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let _ = std::io::stderr().flush();
        Ok(())
    }
}

pub fn init() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::from_default_env().add_directive("videorc_backend=info".parse()?),
        )
        // Both apps look for the plain level in a line.
        .with_ansi(false)
        // NOT plain std::io::stderr: the fmt layer's writer panics on write
        // failure, and a panic aborts the whole backend (panic hook → abort).
        // If the supervisor/parent dies first, stderr becomes a broken pipe
        // and the next log line would kill an otherwise healthy backend
        // mid-recording. Logging must never be load-bearing.
        .with_writer(|| FailSilentStderr)
        .finish()
        .with(filter_fn(|about: &Metadata<'_>| {
            may_be_logged(about.target(), *about.level())
        }))
        // The support bundle's capture lines (plan 213 F3).
        .with(crate::capture_log::layer())
        .init();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use serde_json::json;
    use std::time::Duration;
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

    #[test]
    fn libraries_log_from_info_up() {
        for library in ["tungstenite::protocol", "h2", "not_videorc"] {
            assert!(may_be_logged(library, Level::WARN) && may_be_logged(library, Level::INFO));
            assert!(!may_be_logged(library, Level::DEBUG), "{library}");
            assert!(!may_be_logged(library, Level::TRACE), "{library}");
        }
        assert!(may_be_logged("videorc_backend::captions", Level::TRACE));
    }

    /// Invented values, one per kind.
    const VALUE_1: &str = "canary-value-0001";
    const VALUE_2: &str = "canary-value-0002";
    const VALUE_3: &str = "canary-value-0003";
    const VALUE_4: &str = "canary-value-0004";
    const VALUE_5: &str = "canary-value-0005";
    const VALUE_6: &str = "canary-value-0006";
    const VALUE_7: &str = "canary-value-0007";
    const VALUES: [&str; 7] = [
        VALUE_1, VALUE_2, VALUE_3, VALUE_4, VALUE_5, VALUE_6, VALUE_7,
    ];
    const DONE: &str = "every step was taken";

    /// The value in the forms a line can hold.
    fn forms(value: &str) -> [String; 4] {
        let hex: String = value.bytes().map(|byte| format!("{byte:02x}")).collect();
        let numbers: Vec<String> = value.bytes().map(|byte| byte.to_string()).collect();
        [
            value.to_string(),
            hex.to_uppercase(),
            hex,
            numbers.join(", "),
        ]
    }

    #[test]
    fn a_line_keeps_what_helps() {
        for (line, kept) in [
            (
                "Output 1 failed: Broken pipe",
                "Output 1 failed: Broken pipe",
            ),
            (
                "a_step taking too much time: Example(\"canary\")",
                "a_step taking too much time: …\n",
            ),
            (
                r#"{"targetId":"twitch","streamKey":"canary"}"#,
                r#"{"targetId":"twitch","streamKey":"<redacted:secret>"}"#,
            ),
            (
                r#"Text("{\"verifier\":\"canary\",\"n\":1}")"#,
                r#"Text("{\"verifier\":\"<redacted:secret>\",\"n\":1}")"#,
            ),
            (
                r#"Session { token: Some("canary"), name: "Ana" }"#,
                r#"Session { token: Some("<redacted:secret>"), name: "Ana" }"#,
            ),
            (
                r#"{"token": String("canary"), "n": Number(1)}"#,
                r#"{"token": String("<redacted:secret>"), "n": Number(1)}"#,
            ),
            (
                r#"cut short "password":"cana"#,
                r#"cut short "password":"<redacted:secret>"#,
            ),
            (
                "to rtmp://h/live/canary: refused",
                "to rtmp://h/live/••••: refused",
            ),
            (
                "to srt://h:9000?streamid=canary: refused",
                "to srt://h:9000?••••: refused",
            ),
            (
                "signed in with eyJhbGciOi.canary.x-1",
                "signed in with <redacted:secret>",
            ),
            (
                r#"{"code":"session-start-failed"}"#,
                r#"{"code":"session-start-failed"}"#,
            ),
        ] {
            assert_eq!(tidy(line), kept);
            assert_eq!(tidy(kept), kept, "a second pass changes nothing");
        }
    }

    /// Runs itself again with the real log set up at its finest level.
    #[tokio::test]
    async fn the_log_stays_tidy_at_every_level() {
        const CHILD: &str = "VIDEORC_LOG_SETUP_TEST";
        const NAME: &str = "log_setup::tests::the_log_stays_tidy_at_every_level";
        if std::env::var_os(CHILD).is_some() {
            return every_step().await;
        }
        let run = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture"])
            .env(CHILD, "1")
            .env("RUST_LOG", "trace")
            .kill_on_drop(true)
            .output();
        let done = tokio::time::timeout(Duration::from_secs(120), run)
            .await
            .expect("the run ends")
            .unwrap();
        let log = [done.stdout, done.stderr].concat();
        let log = String::from_utf8_lossy(&log);
        let tail = &log[log.floor_char_boundary(log.len().saturating_sub(3000))..];
        assert!(done.status.success() && log.contains(DONE), "{tail}");
        assert!(log.contains("TRACE") && log.contains("a detail of our own"));
        for host in ["a.example.test", "b.example.test", "c.example.test"] {
            assert!(log.contains(host), "{host}");
        }
        let found: Vec<(&str, usize)> = VALUES
            .into_iter()
            .map(|value| {
                let count = |form: &String| log.matches(form.as_str()).count();
                (value, forms(value).iter().map(count).sum())
            })
            .filter(|(_, count)| *count > 0)
            .collect();
        assert_eq!(found, []);
    }

    async fn serve(app: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        address.to_string()
    }

    async fn every_step() {
        init().unwrap();
        tracing::trace!(target: "videorc_detail", "a detail of our own");

        // The app's own socket.
        let mut state = crate::cohost_library::tests::test_state();
        state.admin_token = VALUE_7.to_string();
        let engine = axum::Router::new()
            .route("/ws", axum::routing::get(crate::ws_handler))
            .with_state(state.clone());
        let engine = serve(engine).await;
        let (mut socket, _) =
            tokio_tungstenite::connect_async(format!("ws://{engine}/ws?token={VALUE_7}"))
                .await
                .unwrap();
        // Each is answered without a store or the network: the target, the
        // missing field and the method don't exist.
        for (method, params) in [
            (
                "streamTargets.manualKey.store",
                json!({ "target": "none", "streamKey": VALUE_1 }),
            ),
            (
                "account.complete_sign_in",
                json!({ "code": VALUE_2, "verifier": VALUE_2 }),
            ),
            (
                "ai.keys.nothing",
                json!({ "provider": "neon-gateway", "key": VALUE_3 }),
            ),
        ] {
            let asked = json!({ "id": method, "method": method, "params": params });
            let asked = Message::Text(asked.to_string().into());
            socket.send(asked).await.unwrap();
            loop {
                let message = tokio::time::timeout(Duration::from_secs(20), socket.next())
                    .await
                    .expect("an answer in time")
                    .unwrap()
                    .unwrap();
                let answer: serde_json::Value =
                    serde_json::from_str(message.to_text().unwrap_or("{}")).unwrap_or_default();
                if answer["id"] == method {
                    assert_eq!(answer["ok"], false, "{method}");
                    break;
                }
            }
        }

        // Connections to others, on a stand-in.
        let other = axum::Router::new()
            .route(
                "/ws",
                axum::routing::get(async |upgrade: axum::extract::ws::WebSocketUpgrade| {
                    upgrade.protocols(["plain"]).on_upgrade(async |mut socket| {
                        while let Some(Ok(_)) = socket.recv().await {}
                    })
                }),
            )
            .fallback(async |body: String| body);
        let other = serve(other).await;
        let mut request = format!("ws://{other}/ws?access_token={VALUE_4}")
            .into_client_request()
            .unwrap();
        let headers = request.headers_mut();
        headers.insert(
            "authorization",
            format!("Bearer {VALUE_4}").parse().unwrap(),
        );
        headers.insert(
            "sec-websocket-protocol",
            format!("plain, ai-gateway-auth.{VALUE_4}").parse().unwrap(),
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        let sent = json!({ "token": VALUE_4 }).to_string();
        socket
            .send(Message::Text(sent.clone().into()))
            .await
            .unwrap();
        socket.close(None).await.unwrap();
        let answer = reqwest::Client::new()
            .post(format!("http://{other}/?token={VALUE_4}"))
            .bearer_auth(VALUE_4)
            .body(sent.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(answer.text().await.unwrap(), sent);

        // Lines that carry an address, fields, and a long warning.
        let rtmp = format!("rtmps://a.example.test/live/{VALUE_5}");
        let srt = format!("srt://b.example.test:9000?streamid={VALUE_5}&passphrase={VALUE_5}");
        for address in [rtmp, srt] {
            state.emit_log("warn", format!("Error opening {address}: refused"));
            tracing::warn!("Error opening {address}: refused");
            tracing::warn!(%address, "refused");
        }
        let address = format!("https://c.example.test/?token={VALUE_5}");
        let named = format!("sk-{VALUE_5}");
        tracing::warn!(url = %address, passphrase = %VALUE_5, "refused");
        tracing::warn!(value = %named, "refused");
        for event in state.recent_logs(50) {
            assert!(!event.message.contains(VALUE_5), "{}", event.message);
        }
        tracing::error!(
            target: "a_library::session",
            "a_step taking too much time: Example({VALUE_6:?})"
        );
        tracing::info!("{DONE}");
    }
}
