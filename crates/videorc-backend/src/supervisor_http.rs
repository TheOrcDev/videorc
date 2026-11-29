//! S4.M1 follow-up: the token-free endpoints that let a client check this is
//! the backend before it sends a token here (`videorc_protocol::backend_proof`).
//!
//! - `GET /supervisor/prove?challenge&key`: the HMAC, keyed by the named
//!   token, over the challenge and this backend's identity (pid, start
//!   time). Answers any well-formed challenge: a fresh random challenge per
//!   client check makes a precomputed answer useless, and the context
//!   strings keep it from being an oracle for anything else.
//! - `POST /supervisor/adopt?pid&challenge&proof`: an adoption proved with
//!   the admin token instead of carrying it. The proof must verify (else 401
//!   and no answer), and each verified challenge is accepted once (else 409:
//!   a replay). The answer is an HMAC over the challenge, the adopter, the
//!   verdict and this backend's identity, so the adopter can tell a real
//!   "adopted" from a forged one. Adopting is idempotent for one adopter, so
//!   an adopter whose answer was lost asks again with a new challenge.

use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use videorc_protocol::backend_proof::{self, ProofKey};

use crate::state::AppState;
use crate::supervisor_watch::AdoptRefusal;
use crate::{backend_rendezvous, supervisor_watch};

/// Verified adoption challenges kept for the replay check.
const SEEN_LIMIT: usize = 256;

/// The verified adoption challenges, oldest first (bounded).
#[derive(Default)]
pub(crate) struct SeenChallenges {
    order: VecDeque<String>,
    set: HashSet<String>,
}

impl SeenChallenges {
    /// True the first time a challenge is offered; false for a replay.
    pub(crate) fn first_use(&mut self, challenge: &str) -> bool {
        if self.set.contains(challenge) {
            return false;
        }
        self.set.insert(challenge.to_string());
        self.order.push_back(challenge.to_string());
        while self.order.len() > SEEN_LIMIT {
            if let Some(oldest) = self.order.pop_front() {
                self.set.remove(&oldest);
            }
        }
        true
    }
}

static SEEN: Mutex<Option<SeenChallenges>> = Mutex::new(None);

fn first_use(challenge: &str) -> bool {
    let mut seen = SEEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    seen.get_or_insert_with(SeenChallenges::default)
        .first_use(challenge)
}

/// The one adoption rule, for this endpoint and the admin socket's
/// `backend.supervisor.adopt`: only while a session runs (a backend with none
/// is on its way out); `Ok(false)` changes nothing. Idempotent for the
/// adopter that already supervises.
pub(crate) fn adopt_if_session(pid: u32) -> Result<bool, AdoptRefusal> {
    if !supervisor_watch::session_running() {
        return Ok(false);
    }
    supervisor_watch::adopt(pid)?;
    // A second crash is survivable too: the file names the new supervisor.
    backend_rendezvous::rewrite_adopted(pid);
    Ok(true)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProveQuery {
    challenge: String,
    key: String,
}

pub(crate) async fn prove_handler(
    State(state): State<AppState>,
    Query(query): Query<ProveQuery>,
) -> Response {
    let Some(key) = ProofKey::parse(&query.key) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !backend_proof::valid_challenge(&query.challenge) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let token = match key {
        ProofKey::Renderer => &state.token,
        ProofKey::Admin => &state.admin_token,
    };
    let (pid, start) = (std::process::id(), supervisor_watch::own_start());
    Json(serde_json::json!({
        "pid": pid,
        "start": start,
        "proof": backend_proof::prove_answer(token, key, &query.challenge, pid, start),
    }))
    .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AdoptQuery {
    pid: u32,
    challenge: String,
    proof: String,
}

/// The adoption endpoint's answer, before HTTP. Pure but for the adopt.
pub(crate) fn adopt_response(
    admin_token: &str,
    query: &AdoptQuery,
    first_use: impl FnOnce(&str) -> bool,
    adopt: impl FnOnce(u32) -> Result<bool, AdoptRefusal>,
    backend: (u32, Option<u64>),
) -> (StatusCode, serde_json::Value) {
    if !backend_proof::valid_challenge(&query.challenge) {
        return (
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "bad-challenge" }),
        );
    }
    if !backend_proof::verify_adopt_request(admin_token, &query.challenge, query.pid, &query.proof)
    {
        return (
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "bad-proof" }),
        );
    }
    if !first_use(&query.challenge) {
        return (
            StatusCode::CONFLICT,
            serde_json::json!({ "error": "replayed-challenge" }),
        );
    }
    // A final refusal (an adopter too old, out of range, this backend) is
    // answered as a proved "not adopted" with its reason: the adopter stops at
    // once. A transient one (an identity that can't be read this moment) gets
    // no proved answer, so the adopter's bounded retry asks again: a final
    // "no" there would make it reap a backend holding a live session.
    let (adopted, reason) = match adopt(query.pid) {
        Ok(adopted) => (adopted, None),
        Err(AdoptRefusal::Final(reason)) => (false, Some(reason)),
        Err(AdoptRefusal::Transient(reason)) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                serde_json::json!({ "error": "transient", "reason": reason }),
            );
        }
    };
    let (pid, start) = backend;
    (
        StatusCode::OK,
        serde_json::json!({
            "adopted": adopted,
            "sessionRunning": supervisor_watch::session_running(),
            "reason": reason,
            "pid": pid,
            "start": start,
            "answer": backend_proof::adopt_answer(
                admin_token,
                &query.challenge,
                query.pid,
                adopted,
                pid,
                start,
            ),
        }),
    )
}

pub(crate) async fn adopt_handler(
    State(state): State<AppState>,
    Query(query): Query<AdoptQuery>,
) -> Response {
    let (status, body) = adopt_response(
        &state.admin_token,
        &query,
        first_use,
        adopt_if_session,
        (std::process::id(), supervisor_watch::own_start()),
    );
    (status, Json(body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADMIN: &str = "22222222-2222-4222-8222-222222222222";

    fn query(pid: u32, challenge: &str, proof: String) -> AdoptQuery {
        AdoptQuery {
            pid,
            challenge: challenge.to_string(),
            proof,
        }
    }

    fn challenge(n: u8) -> String {
        format!("{n:02x}").repeat(16)
    }

    #[test]
    fn a_replayed_challenge_is_refused_and_the_set_stays_bounded() {
        let mut seen = SeenChallenges::default();
        assert!(seen.first_use("a"));
        assert!(!seen.first_use("a"), "a replay");
        for n in 0..(SEEN_LIMIT * 2) {
            seen.first_use(&n.to_string());
        }
        assert!(seen.order.len() <= SEEN_LIMIT && seen.set.len() <= SEEN_LIMIT);
    }

    #[test]
    fn an_adoption_without_the_admin_token_gets_no_answer() {
        let c = challenge(1);
        let forged = backend_proof::adopt_request_proof("not-the-token", &c, 900);
        let (status, body) = adopt_response(
            ADMIN,
            &query(900, &c, forged),
            |_| true,
            |_| panic!("never adopted on a bad proof"),
            (4242, Some(7)),
        );
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(body.get("answer").is_none());
    }

    #[test]
    fn a_proved_adoption_is_answered_bound_to_this_backend_and_a_replay_is_refused() {
        let c = challenge(2);
        let proof = backend_proof::adopt_request_proof(ADMIN, &c, 900);
        let mut seen = SeenChallenges::default();
        let (status, body) = adopt_response(
            ADMIN,
            &query(900, &c, proof.clone()),
            |challenge| seen.first_use(challenge),
            |pid| {
                assert_eq!(pid, 900);
                Ok(true)
            },
            (4242, Some(7)),
        );
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["adopted"], true);
        let answer = body["answer"].as_str().unwrap();
        assert!(backend_proof::verify_adopt_answer(
            ADMIN,
            &c,
            900,
            true,
            4242,
            Some(7),
            answer
        ));
        // The same proved request again: a replay.
        let (status, body) = adopt_response(
            ADMIN,
            &query(900, &c, proof),
            |challenge| seen.first_use(challenge),
            |_| panic!("never adopted on a replay"),
            (4242, Some(7)),
        );
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(body.get("answer").is_none());
    }

    #[test]
    fn a_refused_adopter_gets_a_proved_final_not_adopted() {
        let c = challenge(4);
        let proof = backend_proof::adopt_request_proof(ADMIN, &c, 900);
        let (status, body) = adopt_response(
            ADMIN,
            &query(900, &c, proof),
            |_| true,
            |_| {
                Err(AdoptRefusal::Final(
                    "Process 900 started before this backend.".to_string(),
                ))
            },
            (4242, Some(7)),
        );
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["adopted"], false);
        assert!(body["reason"].as_str().unwrap().contains("started before"));
        let answer = body["answer"].as_str().unwrap();
        assert!(backend_proof::verify_adopt_answer(
            ADMIN,
            &c,
            900,
            false,
            4242,
            Some(7),
            answer
        ));
    }

    #[test]
    fn a_transient_refusal_gets_no_proved_answer_so_the_adopter_retries() {
        let c = challenge(5);
        let proof = backend_proof::adopt_request_proof(ADMIN, &c, 900);
        let (status, body) = adopt_response(
            ADMIN,
            &query(900, &c, proof),
            |_| true,
            |_| {
                Err(AdoptRefusal::Transient(
                    "Process 900's start time can't be read.".to_string(),
                ))
            },
            (4242, Some(7)),
        );
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(
            body.get("answer").is_none(),
            "a transient refusal was answered as final"
        );
        assert_eq!(body["error"], "transient");
    }

    #[test]
    fn a_backend_with_no_session_answers_not_adopted_verifiably() {
        let c = challenge(3);
        let proof = backend_proof::adopt_request_proof(ADMIN, &c, 900);
        let (status, body) = adopt_response(
            ADMIN,
            &query(900, &c, proof),
            |_| true,
            |_| Ok(false),
            (4242, None),
        );
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["adopted"], false);
        let answer = body["answer"].as_str().unwrap();
        assert!(backend_proof::verify_adopt_answer(
            ADMIN, &c, 900, false, 4242, None, answer
        ));
        assert!(!backend_proof::verify_adopt_answer(
            ADMIN, &c, 900, true, 4242, None, answer
        ));
    }
}
