use std::collections::VecDeque;
use std::sync::Mutex;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap as Headers, StatusCode, Uri};
use axum::response::{IntoResponse, Response};

use super::*;

const KEY: &str = "nt_live_canary-0123456789";
const LIMITS: Limits = Limits {
    max_tokens: 200,
    timeout: Duration::from_secs(5),
};

#[derive(Default)]
struct Fake {
    script: Mutex<VecDeque<(u16, Option<&'static str>, String)>>,
    seen: Mutex<Vec<(String, String, String)>>,
}

async fn handle(
    State(fake): State<Arc<Fake>>,
    uri: Uri,
    headers: Headers,
    body: Bytes,
) -> Response {
    let bearer = headers["authorization"].to_str().unwrap().to_string();
    fake.seen.lock().unwrap().push((
        uri.path().to_string(),
        bearer,
        String::from_utf8(body.to_vec()).unwrap(),
    ));
    let next = fake.script.lock().unwrap().pop_front();
    let Some((status, header, body)) = next else {
        // No script left: never answer.
        return std::future::pending().await;
    };
    let mut response = (StatusCode::from_u16(status).unwrap(), body).into_response();
    if let Some((name, value)) = header.and_then(|header| header.split_once(": ")) {
        response.headers_mut().insert(
            axum::http::HeaderName::from_static(name),
            value.parse().unwrap(),
        );
    }
    response
}

async fn stand_in(script: Vec<(u16, Option<&'static str>, Value)>) -> (Arc<Fake>, NeonText) {
    let fake = Arc::new(Fake::default());
    *fake.script.lock().unwrap() = script
        .into_iter()
        .map(|(status, header, body)| (status, header, body.to_string()))
        .collect();
    let app = Router::new().fallback(handle).with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let secret = Arc::new(Secret::for_tests(KEY));
    (fake, NeonText::over(&base, secret, false).unwrap())
}

fn schema() -> Value {
    json!({ "type": "object", "additionalProperties": false, "required": ["ok"],
            "properties": { "ok": { "type": "boolean" } } })
}

async fn ask(neon: &NeonText, limits: Limits) -> Result<Answer, Refusal> {
    neon.answer(
        "a-model",
        "Say yes.",
        &json!({ "messages": [] }),
        &schema(),
        limits,
    )
    .await
}

fn said(content: &str) -> Value {
    json!({ "choices": [{ "message": { "content": content } }],
            "usage": { "prompt_tokens": 12, "completion_tokens": 3 } })
}

#[tokio::test]
async fn a_strict_answer_comes_back_with_what_it_used() {
    let (fake, neon) = stand_in(vec![(200, None, said("{\"ok\":true}"))]).await;
    let answer = ask(&neon, LIMITS).await.unwrap();
    assert_eq!(
        answer,
        Answer {
            json: json!({ "ok": true }),
            input_tokens: 12,
            output_tokens: 3
        }
    );
    let seen = fake.seen.lock().unwrap();
    let (path, bearer, body) = &seen[0];
    assert_eq!(path, "/v1/chat/completions");
    assert_eq!(bearer, &format!("Bearer {KEY}"));
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["response_format"]["json_schema"]["strict"], true);
    assert_eq!(body["response_format"]["json_schema"]["schema"], schema());
    assert_eq!(body["max_tokens"], 200);
    assert!(!body.to_string().contains("canary"));
}

/// The bodies are Neon's own, from its troubleshooting page and the try-out.
#[tokio::test]
async fn every_refusal_is_told_apart() {
    let limit =
        |message: &str| json!({ "error_code": "REQUEST_LIMIT_EXCEEDED", "message": message });
    let said = |message: &str| json!({ "error": { "message": message } });
    let mut empty =
        limit("AI Gateway credit balance is below the required minimum. Add credits to continue.");
    empty["unavailable_reason"] = json!("credits_required");
    let too_fast = "You've exceeded your AI Gateway account input token limit (200000 input tokens per minute across all models).";
    let daily = "You've reached your AI Gateway daily spend limit.";
    let cases = [
        (
            401,
            None,
            said("invalid or missing credential"),
            Refusal::WrongKey,
        ),
        (
            403,
            None,
            said("credential not authorized for ai gateway"),
            Refusal::NoRight,
        ),
        (
            403,
            None,
            said("credential not authorized for this branch"),
            Refusal::NoRight,
        ),
        (
            403,
            None,
            said("model requires a billing address on file. Add one in Neon Billing"),
            Refusal::BillingAddress,
        ),
        (429, None, empty, Refusal::NoCredit),
        (429, None, limit(daily), Refusal::DailyLimit),
        (
            429,
            Some("retry-after: 3600"),
            limit(daily),
            Refusal::DailyLimit,
        ),
        (429, None, limit(too_fast), Refusal::TooFast(None)),
        (
            429,
            Some("retry-after: 7"),
            limit(too_fast),
            Refusal::TooFast(Some(Duration::from_secs(7))),
        ),
        (
            429,
            Some("retry-after: 999999"),
            said("The model is busy or rate limited."),
            Refusal::TooFast(Some(MAX_RETRY_AFTER)),
        ),
        (
            400,
            None,
            said("unknown model \"x\""),
            Refusal::UnknownModel,
        ),
        (400, None, said("something else"), Refusal::Trouble),
        (503, None, json!("down"), Refusal::Trouble),
        // A key is never sent on to where a redirect points.
        (
            307,
            Some("location: http://127.0.0.1:9/"),
            json!({}),
            Refusal::Trouble,
        ),
    ];
    let script = cases
        .iter()
        .map(|(status, header, body, _)| (*status, *header, body.clone()))
        .collect();
    let (fake, neon) = stand_in(script).await;
    for (status, _, body, expected) in &cases {
        assert_eq!(ask(&neon, LIMITS).await, Err(*expected), "{status} {body}");
    }
    assert_eq!(
        fake.seen.lock().unwrap().len(),
        cases.len(),
        "one request per call, whatever came back"
    );
}

#[tokio::test]
async fn an_answer_in_another_form_is_no_answer() {
    let (_, neon) = stand_in(vec![
        (200, None, said("Sure! Here you go")),
        (200, None, said("{\"ok\": tr")),
        (200, None, said("[1]")),
        (200, None, json!({ "choices": [] })),
        (200, None, json!("x".repeat(MAX_ANSWER_BYTES + 1))),
    ])
    .await;
    for _ in 0..5 {
        assert_eq!(ask(&neon, LIMITS).await, Err(Refusal::Unreadable));
    }
}

#[tokio::test]
async fn silence_ends_at_the_deadline() {
    let (_, neon) = stand_in(vec![]).await;
    let limits = Limits {
        timeout: Duration::from_millis(100),
        ..LIMITS
    };
    assert_eq!(ask(&neon, limits).await, Err(Refusal::TimedOut));
}

#[tokio::test]
async fn nobody_there_is_unreachable() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let secret = Arc::new(Secret::for_tests(KEY));
    let neon = NeonText::over(&base, secret.clone(), false).unwrap();
    assert_eq!(neon.models().await, Err(Refusal::Unreachable));
    // And the real client speaks TLS or nothing.
    let neon = NeonText::new(&base, secret).unwrap();
    assert_eq!(neon.models().await, Err(Refusal::Unreachable));
}

#[tokio::test]
async fn the_model_comes_from_the_accounts_own_list() {
    let list = |ids: &[&str]| json!({ "data": ids.iter().map(|id| json!({ "id": id })).collect::<Vec<_>>() });
    let (_, neon) = stand_in(vec![
        (
            200,
            None,
            list(&["glm-5-3", NEON_MODELS[1], NEON_MODELS[0]]),
        ),
        (200, None, list(&["glm-5-3", NEON_MODELS[1]])),
        (200, None, list(&["gpt-6-luna"])),
        (200, None, json!({ "surprise": true })),
        (
            401,
            None,
            json!({ "error": { "message": "invalid or missing credential" } }),
        ),
    ])
    .await;
    assert_eq!(
        neon_model(&neon.models().await.unwrap()),
        Ok(NEON_MODELS[0])
    );
    assert_eq!(
        neon_model(&neon.models().await.unwrap()),
        Ok(NEON_MODELS[1])
    );
    assert_eq!(
        neon_model(&neon.models().await.unwrap()),
        Err(Refusal::NoUsableModel)
    );
    assert_eq!(neon.models().await, Err(Refusal::Unreadable));
    assert_eq!(neon.models().await, Err(Refusal::WrongKey));
}

#[test]
fn only_what_passes_by_itself_is_worth_another_try() {
    for refusal in [
        Refusal::WrongKey,
        Refusal::NoRight,
        Refusal::BillingAddress,
        Refusal::NoCredit,
        Refusal::DailyLimit,
        Refusal::UnknownModel,
        Refusal::NoUsableModel,
    ] {
        assert!(!refusal.may_pass(), "{refusal:?}");
    }
    assert!(Refusal::TooFast(None).may_pass() && Refusal::Trouble.may_pass());
    assert!(
        Refusal::BillingAddress
            .neon_message()
            .contains("Add one in Neon under Billing")
    );
}
