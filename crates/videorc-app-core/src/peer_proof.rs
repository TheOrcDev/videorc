//! S4.M1 follow-up: a backend token never goes to a peer that has not proved
//! it is the backend (`videorc_protocol::backend_proof`). Before a socket's
//! `?token=`, a lease or the shutdown preparation, [`prove`] makes one plain
//! HTTP round trip with a fresh random challenge to the token-free
//! `/supervisor/prove` and checks the HMAC (keyed by the token about to be
//! sent) and the backend's identity (pid, start time). A process that took the
//! port after the backend died cannot answer, and gets no token.
//!
//! Failures carry a name for the log (`proof-unreachable`, `proof-refused`,
//! `proof-malformed`, `proof-wrong-backend`, `proof-forged`).

use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use videorc_protocol::backend_proof::{self, ProofKey};

/// One proof's budget (connect, request, answer).
pub const PROOF_TIMEOUT: Duration = Duration::from_secs(3);
/// The most an answer may hold (it is about 200 bytes).
const ANSWER_MAX_BYTES: u64 = 16 * 1024;

/// What a token-bearing connection checks first: which token keys the
/// proof, and the backend it must come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCheck {
    pub key: ProofKey,
    pub pid: u32,
    pub start: Option<u64>,
}

/// Why a peer was not trusted with a token. Named for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProofFailure {
    Unreachable(String),
    Refused(u16),
    Malformed(String),
    WrongBackend { pid: u32, start: Option<u64> },
    Forged,
}

impl ProofFailure {
    pub fn name(&self) -> &'static str {
        match self {
            ProofFailure::Unreachable(_) => "proof-unreachable",
            ProofFailure::Refused(_) => "proof-refused",
            ProofFailure::Malformed(_) => "proof-malformed",
            ProofFailure::WrongBackend { .. } => "proof-wrong-backend",
            ProofFailure::Forged => "proof-forged",
        }
    }
}

impl std::fmt::Display for ProofFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self.name();
        match self {
            ProofFailure::Unreachable(error) => write!(f, "{name}: {error}"),
            ProofFailure::Refused(status) => write!(f, "{name}: HTTP {status}"),
            ProofFailure::Malformed(error) => write!(f, "{name}: {error}"),
            ProofFailure::WrongBackend { pid, start } => write!(
                f,
                "{name}: the port answers for pid {pid} (start {start:?}), not the backend"
            ),
            ProofFailure::Forged => write!(f, "{name}: the answer does not prove the token"),
        }
    }
}

impl std::error::Error for ProofFailure {}

/// A fresh 128-bit challenge, lowercase hex.
pub fn challenge() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the OS random source");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Checks a prove answer against the expected backend. Pure.
pub fn check_answer(
    token: &str,
    check: &PeerCheck,
    challenge: &str,
    status: u16,
    body: &str,
) -> Result<(), ProofFailure> {
    if status != 200 {
        return Err(ProofFailure::Refused(status));
    }
    let answer: Value =
        serde_json::from_str(body).map_err(|error| ProofFailure::Malformed(error.to_string()))?;
    let pid = answer
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok())
        .ok_or_else(|| ProofFailure::Malformed("no pid".to_string()))?;
    let start = answer.get("start").and_then(Value::as_u64);
    let proof = answer
        .get("proof")
        .and_then(Value::as_str)
        .ok_or_else(|| ProofFailure::Malformed("no proof".to_string()))?;
    if pid != check.pid || start != check.start {
        return Err(ProofFailure::WrongBackend { pid, start });
    }
    if !backend_proof::verify_prove_answer(token, check.key, challenge, pid, start, proof) {
        return Err(ProofFailure::Forged);
    }
    Ok(())
}

/// One bodyless HTTP/1.1 request over loopback: the status and the body,
/// capped. Sends no token.
pub async fn request(
    host: &str,
    port: u16,
    method: &str,
    path_and_query: &str,
) -> Result<(u16, String), String> {
    let mut stream = TcpStream::connect((host, port))
        .await
        .map_err(|error| format!("could not connect to {host}:{port}: {error}"))?;
    let request = format!(
        "{method} {path_and_query} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|error| error.to_string())?;
    let mut raw = Vec::new();
    (&mut stream)
        .take(ANSWER_MAX_BYTES)
        .read_to_end(&mut raw)
        .await
        .map_err(|error| error.to_string())?;
    let response = crate::http::parse_response(&raw).map_err(|error| format!("{error:#}"))?;
    Ok((response.status, response.body))
}

/// Proves the peer at `host:port` is the backend `check` names, before
/// `token` is sent there. One round trip, no retries, no sleeps.
pub async fn prove(
    host: &str,
    port: u16,
    token: &str,
    check: &PeerCheck,
) -> Result<(), ProofFailure> {
    prove_within(host, port, token, check, PROOF_TIMEOUT).await
}

/// [`prove`] with its own budget: the shutdown preparation gives a busy
/// backend (a 4K take finalizing) the preparation's own time to answer.
pub async fn prove_within(
    host: &str,
    port: u16,
    token: &str,
    check: &PeerCheck,
    budget: Duration,
) -> Result<(), ProofFailure> {
    let challenge = challenge();
    let path = format!(
        "{}?challenge={challenge}&key={}",
        backend_proof::PROVE_PATH,
        check.key.as_str()
    );
    let (status, body) = tokio::time::timeout(budget, request(host, port, "GET", &path))
        .await
        .map_err(|_| ProofFailure::Unreachable(format!("no answer within {budget:?}")))?
        .map_err(ProofFailure::Unreachable)?;
    check_answer(token, check, &challenge, status, &body)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    pub const TOKEN: &str = "11111111-1111-4111-8111-111111111111";

    pub fn check() -> PeerCheck {
        PeerCheck {
            key: ProofKey::Renderer,
            pid: 4242,
            start: Some(7),
        }
    }

    /// A squatter on a loopback port: records every byte it is sent and
    /// answers each request with `answer(challenge-or-empty)`.
    pub async fn squatter(
        answer: impl Fn(&str) -> String + Send + Sync + 'static,
    ) -> (u16, Arc<Mutex<Vec<u8>>>) {
        squatter_after(Duration::ZERO, answer).await
    }

    /// [`squatter`] that answers `delay` late (without blocking the runtime).
    pub async fn squatter_after(
        delay: Duration,
        answer: impl Fn(&str) -> String + Send + Sync + 'static,
    ) -> (u16, Arc<Mutex<Vec<u8>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let seen = received.clone();
        let answer = Arc::new(answer);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let seen = seen.clone();
                let answer = answer.clone();
                tokio::spawn(async move {
                    let mut buffer = vec![0u8; 8192];
                    let read = stream.read(&mut buffer).await.unwrap_or(0);
                    seen.lock().unwrap().extend_from_slice(&buffer[..read]);
                    let text = String::from_utf8_lossy(&buffer[..read]).to_string();
                    let challenge = text
                        .split("challenge=")
                        .nth(1)
                        .map(|rest| {
                            rest.chars()
                                .take_while(char::is_ascii_hexdigit)
                                .collect::<String>()
                        })
                        .unwrap_or_default();
                    tokio::time::sleep(delay).await;
                    let body = answer(&challenge);
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        (port, received)
    }

    #[test]
    fn a_true_answer_passes_and_every_other_is_refused_by_name() {
        let c = "0123456789abcdef0123456789abcdef";
        let proof = backend_proof::prove_answer(TOKEN, ProofKey::Renderer, c, 4242, Some(7));
        let body = |pid: u32, start: Option<u64>, proof: &str| {
            serde_json::json!({ "pid": pid, "start": start, "proof": proof }).to_string()
        };
        assert_eq!(
            check_answer(TOKEN, &check(), c, 200, &body(4242, Some(7), &proof)),
            Ok(())
        );
        let failure = |result: Result<(), ProofFailure>| result.unwrap_err().name();
        assert_eq!(
            failure(check_answer(TOKEN, &check(), c, 404, "")),
            "proof-refused"
        );
        assert_eq!(
            failure(check_answer(TOKEN, &check(), c, 200, "{")),
            "proof-malformed"
        );
        assert_eq!(
            failure(check_answer(
                TOKEN,
                &check(),
                c,
                200,
                &body(4243, Some(7), &proof)
            )),
            "proof-wrong-backend"
        );
        assert_eq!(
            failure(check_answer(
                TOKEN,
                &check(),
                c,
                200,
                &body(4242, Some(8), &proof)
            )),
            "proof-wrong-backend"
        );
        let forged = backend_proof::prove_answer(
            "33333333-3333-4333-8333-333333333333",
            ProofKey::Renderer,
            c,
            4242,
            Some(7),
        );
        assert_eq!(
            failure(check_answer(
                TOKEN,
                &check(),
                c,
                200,
                &body(4242, Some(7), &forged)
            )),
            "proof-forged"
        );
    }

    #[tokio::test]
    async fn a_squatter_never_receives_the_token() {
        // It claims to be the backend but can't compute the proof.
        let (port, received) = squatter(|_| {
            serde_json::json!({ "pid": 4242, "start": 7, "proof": "00".repeat(32) }).to_string()
        })
        .await;
        let failure = prove("127.0.0.1", port, TOKEN, &check()).await.unwrap_err();
        assert_eq!(failure.name(), "proof-forged");
        let received = String::from_utf8_lossy(&received.lock().unwrap()).to_string();
        assert!(received.contains("/supervisor/prove"), "{received}");
        assert!(
            !received.contains(TOKEN),
            "the token reached the squatter: {received}"
        );
    }

    #[tokio::test]
    async fn a_slow_backend_gets_the_budget_its_caller_gives() {
        // A backend busy finalizing a take answers its proof late: the
        // shutdown preparation's own budget must cover it.
        let (port, received) = squatter_after(Duration::from_millis(400), |challenge| {
            let proof =
                backend_proof::prove_answer(TOKEN, ProofKey::Renderer, challenge, 4242, Some(7));
            serde_json::json!({ "pid": 4242, "start": 7, "proof": proof }).to_string()
        })
        .await;
        let short = prove_within(
            "127.0.0.1",
            port,
            TOKEN,
            &check(),
            Duration::from_millis(100),
        )
        .await
        .unwrap_err();
        assert_eq!(short.name(), "proof-unreachable");
        assert_eq!(
            prove_within("127.0.0.1", port, TOKEN, &check(), Duration::from_secs(5)).await,
            Ok(())
        );
        assert!(!String::from_utf8_lossy(&received.lock().unwrap()).contains(TOKEN));
    }

    #[tokio::test]
    async fn the_real_backend_passes_in_one_round_trip() {
        let (port, _) = squatter(|challenge| {
            let proof =
                backend_proof::prove_answer(TOKEN, ProofKey::Renderer, challenge, 4242, Some(7));
            serde_json::json!({ "pid": 4242, "start": 7, "proof": proof }).to_string()
        })
        .await;
        assert_eq!(prove("127.0.0.1", port, TOKEN, &check()).await, Ok(()));
    }
}
