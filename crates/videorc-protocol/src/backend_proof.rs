//! Plan 260 S4.M1 follow-up: a backend token never goes to a peer that has
//! not proved it is the backend. The backend binds `127.0.0.1:<port>`; when
//! it dies, any local process may bind that port next. Before a client sends
//! a token there (a socket's `?token=`, a lease, the shutdown preparation, an
//! adoption), it sends a fresh random challenge to a token-free endpoint and
//! checks the answer: an HMAC-SHA256 keyed by the token it is about to send,
//! over the challenge and the backend's identity. Only the backend that
//! printed the token can compute it; a squatter learns nothing it can use.
//!
//! The adoption itself never sends the admin token at all: the adopter
//! proves it knows the token (an HMAC over its challenge and pid) and the
//! backend answers with an HMAC over the same challenge, the verdict and its
//! own identity, so a forged or replayed "adopted" is refused.
//!
//! Every message starts with its own context string, so a MAC for one kind of
//! message is never valid as another (the prove endpoint answers any
//! challenge, and must not be an oracle for adoption proofs or answers).
//! This module is the one definition both the backend and the app use.

use hmac::{Hmac, Mac};
use sha2::Sha256;

/// `GET /supervisor/prove?challenge=<hex>&key=renderer|admin` →
/// `{"pid": u32, "start": u64|null, "proof": "<hex>"}`.
pub const PROVE_PATH: &str = "/supervisor/prove";
/// `POST /supervisor/adopt?pid=<u32>&challenge=<hex>&proof=<hex>` →
/// `{"adopted": bool, "sessionRunning": bool, "pid": u32, "start": u64|null,
/// "answer": "<hex>"}` (or 4xx with no answer).
pub const ADOPT_PATH: &str = "/supervisor/adopt";

const PROVE_CONTEXT: &str = "videorc-backend-prove-v1";
const ADOPT_REQUEST_CONTEXT: &str = "videorc-backend-adopt-request-v1";
const ADOPT_ANSWER_CONTEXT: &str = "videorc-backend-adopt-answer-v1";

/// Challenges are random hex of this many characters (128 bits) at least...
pub const CHALLENGE_MIN_HEX: usize = 32;
/// ...and at most this many.
pub const CHALLENGE_MAX_HEX: usize = 128;

/// Which token keys a proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofKey {
    Renderer,
    Admin,
}

impl ProofKey {
    pub fn as_str(self) -> &'static str {
        match self {
            ProofKey::Renderer => "renderer",
            ProofKey::Admin => "admin",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "renderer" => Some(ProofKey::Renderer),
            "admin" => Some(ProofKey::Admin),
            _ => None,
        }
    }
}

/// A well-formed challenge: lowercase hex within the length bounds.
pub fn valid_challenge(challenge: &str) -> bool {
    (CHALLENGE_MIN_HEX..=CHALLENGE_MAX_HEX).contains(&challenge.len())
        && challenge
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn start_text(start: Option<u64>) -> String {
    start.map_or_else(|| "-".to_string(), |start| start.to_string())
}

/// The fields, each length-prefixed so no two field lists share bytes.
fn message(parts: &[&str]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for part in parts {
        bytes.extend_from_slice(&(part.len() as u64).to_be_bytes());
        bytes.extend_from_slice(part.as_bytes());
    }
    bytes
}

fn mac(token: &str, parts: &[&str]) -> Hmac<Sha256> {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(token.as_bytes()).expect("HMAC takes a key of any length");
    mac.update(&message(parts));
    mac
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(text.get(index..index + 2)?, 16).ok())
        .collect()
}

/// Constant-time check of `proof_hex` against the MAC of `parts`.
fn verify(token: &str, parts: &[&str], proof_hex: &str) -> bool {
    match unhex(proof_hex) {
        Some(proof) => mac(token, parts).verify_slice(&proof).is_ok(),
        None => false,
    }
}

fn prove_parts<'a>(
    key: ProofKey,
    challenge: &'a str,
    pid: &'a str,
    start: &'a str,
) -> [&'a str; 5] {
    [PROVE_CONTEXT, key.as_str(), challenge, pid, start]
}

/// The backend's answer to a prove challenge.
pub fn prove_answer(
    token: &str,
    key: ProofKey,
    challenge: &str,
    pid: u32,
    start: Option<u64>,
) -> String {
    let (pid, start) = (pid.to_string(), start_text(start));
    hex(&mac(token, &prove_parts(key, challenge, &pid, &start))
        .finalize()
        .into_bytes())
}

/// The client's check of a prove answer.
pub fn verify_prove_answer(
    token: &str,
    key: ProofKey,
    challenge: &str,
    pid: u32,
    start: Option<u64>,
    proof_hex: &str,
) -> bool {
    let (pid, start) = (pid.to_string(), start_text(start));
    verify(token, &prove_parts(key, challenge, &pid, &start), proof_hex)
}

/// The adopter's proof that it knows the admin token (sent instead of it).
pub fn adopt_request_proof(admin_token: &str, challenge: &str, adopter_pid: u32) -> String {
    let adopter = adopter_pid.to_string();
    hex(
        &mac(admin_token, &[ADOPT_REQUEST_CONTEXT, challenge, &adopter])
            .finalize()
            .into_bytes(),
    )
}

/// The backend's check of an adoption request.
pub fn verify_adopt_request(
    admin_token: &str,
    challenge: &str,
    adopter_pid: u32,
    proof_hex: &str,
) -> bool {
    let adopter = adopter_pid.to_string();
    verify(
        admin_token,
        &[ADOPT_REQUEST_CONTEXT, challenge, &adopter],
        proof_hex,
    )
}

fn answer_parts<'a>(
    challenge: &'a str,
    adopter: &'a str,
    verdict: &'a str,
    pid: &'a str,
    start: &'a str,
) -> [&'a str; 6] {
    [
        ADOPT_ANSWER_CONTEXT,
        challenge,
        adopter,
        verdict,
        pid,
        start,
    ]
}

fn verdict_text(adopted: bool) -> &'static str {
    if adopted { "adopted" } else { "not-adopted" }
}

/// The backend's answer to an adoption: bound to the challenge, the
/// adopter, the verdict and the backend's own identity (pid, start time).
pub fn adopt_answer(
    admin_token: &str,
    challenge: &str,
    adopter_pid: u32,
    adopted: bool,
    backend_pid: u32,
    backend_start: Option<u64>,
) -> String {
    let (adopter, pid, start) = (
        adopter_pid.to_string(),
        backend_pid.to_string(),
        start_text(backend_start),
    );
    let parts = answer_parts(challenge, &adopter, verdict_text(adopted), &pid, &start);
    hex(&mac(admin_token, &parts).finalize().into_bytes())
}

/// The adopter's check of an adoption answer, against the identity the
/// rendezvous named.
pub fn verify_adopt_answer(
    admin_token: &str,
    challenge: &str,
    adopter_pid: u32,
    adopted: bool,
    backend_pid: u32,
    backend_start: Option<u64>,
    answer_hex: &str,
) -> bool {
    let (adopter, pid, start) = (
        adopter_pid.to_string(),
        backend_pid.to_string(),
        start_text(backend_start),
    );
    let parts = answer_parts(challenge, &adopter, verdict_text(adopted), &pid, &start);
    verify(admin_token, &parts, answer_hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "11111111-1111-4111-8111-111111111111";
    const OTHER: &str = "22222222-2222-4222-8222-222222222222";
    const CHALLENGE: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn challenges_are_bounded_lowercase_hex() {
        assert!(valid_challenge(CHALLENGE));
        assert!(!valid_challenge("0123"), "too short");
        assert!(!valid_challenge(&"a".repeat(130)), "too long");
        assert!(
            !valid_challenge("0123456789ABCDEF0123456789ABCDEF"),
            "uppercase"
        );
        assert!(
            !valid_challenge("0123456789abcdef0123456789abcdeg"),
            "not hex"
        );
    }

    #[test]
    fn a_prove_answer_verifies_only_for_its_token_key_and_identity() {
        let proof = prove_answer(TOKEN, ProofKey::Renderer, CHALLENGE, 4242, Some(7));
        assert!(verify_prove_answer(
            TOKEN,
            ProofKey::Renderer,
            CHALLENGE,
            4242,
            Some(7),
            &proof
        ));
        // A squatter without the token, another key kind, another
        // challenge, another backend identity: all refused.
        assert!(!verify_prove_answer(
            OTHER,
            ProofKey::Renderer,
            CHALLENGE,
            4242,
            Some(7),
            &proof
        ));
        assert!(!verify_prove_answer(
            TOKEN,
            ProofKey::Admin,
            CHALLENGE,
            4242,
            Some(7),
            &proof
        ));
        let other_challenge = "f".repeat(32);
        assert!(!verify_prove_answer(
            TOKEN,
            ProofKey::Renderer,
            &other_challenge,
            4242,
            Some(7),
            &proof
        ));
        assert!(!verify_prove_answer(
            TOKEN,
            ProofKey::Renderer,
            CHALLENGE,
            4243,
            Some(7),
            &proof
        ));
        assert!(!verify_prove_answer(
            TOKEN,
            ProofKey::Renderer,
            CHALLENGE,
            4242,
            Some(8),
            &proof
        ));
        assert!(!verify_prove_answer(
            TOKEN,
            ProofKey::Renderer,
            CHALLENGE,
            4242,
            None,
            &proof
        ));
        assert!(!verify_prove_answer(
            TOKEN,
            ProofKey::Renderer,
            CHALLENGE,
            4242,
            Some(7),
            "zz"
        ));
    }

    #[test]
    fn a_forged_or_crossed_adoption_answer_is_refused() {
        let answer = adopt_answer(TOKEN, CHALLENGE, 900, true, 4242, Some(7));
        assert!(verify_adopt_answer(
            TOKEN,
            CHALLENGE,
            900,
            true,
            4242,
            Some(7),
            &answer
        ));
        // "adopted" flipped from a "not adopted" answer, or the other way.
        assert!(!verify_adopt_answer(
            TOKEN,
            CHALLENGE,
            900,
            false,
            4242,
            Some(7),
            &answer
        ));
        // Another adopter, another backend identity, a squatter's key.
        assert!(!verify_adopt_answer(
            TOKEN,
            CHALLENGE,
            901,
            true,
            4242,
            Some(7),
            &answer
        ));
        assert!(!verify_adopt_answer(
            TOKEN,
            CHALLENGE,
            900,
            true,
            4242,
            Some(9),
            &answer
        ));
        assert!(!verify_adopt_answer(
            OTHER,
            CHALLENGE,
            900,
            true,
            4242,
            Some(7),
            &answer
        ));
    }

    #[test]
    fn no_message_kind_is_valid_as_another() {
        // The prove endpoint answers any challenge: its MACs must never pass
        // as an adoption request or an adoption answer.
        let pid = 900;
        let prove = prove_answer(TOKEN, ProofKey::Admin, CHALLENGE, pid, None);
        assert!(!verify_adopt_request(TOKEN, CHALLENGE, pid, &prove));
        let request = adopt_request_proof(TOKEN, CHALLENGE, pid);
        assert!(verify_adopt_request(TOKEN, CHALLENGE, pid, &request));
        assert!(!verify_prove_answer(
            TOKEN,
            ProofKey::Admin,
            CHALLENGE,
            pid,
            None,
            &request
        ));
        assert!(!verify_adopt_answer(
            TOKEN, CHALLENGE, pid, true, pid, None, &request
        ));
    }

    #[test]
    fn the_messages_match_an_independent_known_answer() {
        // Computed outside Rust (Python's hmac + struct, the same
        // length-prefixed fields), so a silent change to the message layout
        // fails here rather than between a backend and an app of two builds.
        assert_eq!(
            prove_answer(TOKEN, ProofKey::Renderer, CHALLENGE, 4242, Some(7)),
            "df44d381fb153250ac7fb3c17ece28c1ced9d273cc8d83d9fb0a152e7699e82a"
        );
        assert_eq!(
            adopt_request_proof(TOKEN, CHALLENGE, 900),
            "7f3655970f10518d75055e66c9b4215d1bc9e2a2505cf787081eb4dd6e47804e"
        );
        assert_eq!(
            adopt_answer(TOKEN, CHALLENGE, 900, true, 4242, Some(7)),
            "72a63a63bc70b34c7db65de3180e1a0f637c4f5956e58b05389d5b18c1f9af72"
        );
    }
}
