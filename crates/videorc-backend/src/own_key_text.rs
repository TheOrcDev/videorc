//! Text answers on a person's own key (plan 285, S5): one small client that
//! asks for a strict JSON answer, lists the account's models and says in
//! plain words why a company refused.
//!
//! It knows Neon AI Gateway, as tried on 2026-12-28. Vercel follows once its
//! answers are known. It holds no instructions of its own: the caller brings
//! them.
//!
//! - The key goes only to the address the key ring checked, over TLS, in a
//!   header marked sensitive; no redirect is followed.
//! - Nothing here logs or passes on a request, an answer's text or a
//!   `reqwest::Error` (it quotes the person's own address).
//! - One request per call. Whether to try again is the caller's decision,
//!   because every try is on the person's bill.

use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue, RETRY_AFTER};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::ai_keys::Secret;

const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Far more than a model list or an answer, far less than a flood.
const MAX_ANSWER_BYTES: usize = 1024 * 1024;
/// The longest wait a company can ask of us.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(300);

/// Models for a Neon account, best first. All work without a billing address
/// in the account; which one is good enough is decided by S10's test set.
const NEON_MODELS: [&str; 2] = [
    "qwen3-next-80b-a3b-instruct",
    "deepseek-v4-1-flash-1017-fast",
];

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    WrongKey,
    /// A real key, without the right to use the AI Gateway here.
    NoRight,
    /// Neon opens this model only to accounts with a billing address.
    BillingAddress,
    NoCredit,
    DailyLimit,
    /// Too many requests; how long the company asks us to wait.
    TooFast(Option<Duration>),
    /// The company doesn't know the model.
    UnknownModel,
    /// None of the models Videorc can use is open to this account.
    NoUsableModel,
    /// The company had a problem of its own.
    Trouble,
    /// It answered, but not in the form asked for.
    Unreadable,
    TimedOut,
    Unreachable,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Refusal::WrongKey => "wrong-key",
            Refusal::NoRight => "no-right",
            Refusal::BillingAddress => "billing-address",
            Refusal::NoCredit => "no-credit",
            Refusal::DailyLimit => "daily-limit",
            Refusal::TooFast(_) => "too-fast",
            Refusal::UnknownModel => "unknown-model",
            Refusal::NoUsableModel => "no-usable-model",
            Refusal::Trouble => "trouble",
            Refusal::Unreadable => "unreadable",
            Refusal::TimedOut => "timed-out",
            Refusal::Unreachable => "unreachable",
        }
    }

    /// What a person reads: what happened, then what helps.
    pub fn neon_message(self) -> &'static str {
        match self {
            Refusal::WrongKey => {
                "Neon doesn't accept this key. It may be deleted or expired. Make a new one in Neon and replace it here."
            }
            Refusal::NoRight => {
                "This key may not use the AI Gateway at this address. Copy the key and the address together from Neon."
            }
            Refusal::BillingAddress => {
                "Neon only opens this model to accounts with a billing address. Add one in Neon under Billing, or use Qwen3 Next, which works without it."
            }
            Refusal::NoCredit => "Your Neon credit is used up. Add credit in Neon under Billing.",
            Refusal::DailyLimit => {
                "Your Neon account reached its limit for today. It works again tomorrow."
            }
            Refusal::TooFast(_) => "Neon asked for a short pause. Videorc tries again by itself.",
            Refusal::UnknownModel | Refusal::NoUsableModel => {
                "Your Neon account doesn't offer a model Videorc can use."
            }
            Refusal::Trouble => "Neon has a problem right now. Try again in a few minutes.",
            Refusal::Unreadable => "Neon's answer couldn't be read. Try again.",
            Refusal::TimedOut => "Neon took too long to answer. Try again.",
            Refusal::Unreachable => "Videorc can't reach Neon. Check your internet connection.",
        }
    }

    /// Whether the same request can work later without the person's help.
    pub fn may_pass(self) -> bool {
        matches!(
            self,
            Refusal::TooFast(_)
                | Refusal::Trouble
                | Refusal::Unreadable
                | Refusal::TimedOut
                | Refusal::Unreachable
        )
    }
}

/// Reads a Neon refusal. Three things share 429 and one code, so its fields
/// and words tell them apart, as Neon's troubleshooting page and the try-out
/// show them.
fn neon_refusal(status: u16, retry_after: Option<Duration>, body: &Value) -> Refusal {
    let message = body["error"]["message"]
        .as_str()
        .or_else(|| body["message"].as_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match status {
        401 => Refusal::WrongKey,
        403 if message.contains("billing address") => Refusal::BillingAddress,
        403 => Refusal::NoRight,
        429 if body["unavailable_reason"] == "credits_required"
            || body["error"]["unavailable_reason"] == "credits_required"
            || message.contains("credit balance") =>
        {
            Refusal::NoCredit
        }
        // Whatever wait it names: trying every few minutes all day helps nobody.
        429 if message.contains("daily spend limit") => Refusal::DailyLimit,
        429 => Refusal::TooFast(retry_after),
        400 | 404 if message.contains("unknown model") => Refusal::UnknownModel,
        408 | 504 => Refusal::TimedOut,
        _ => Refusal::Trouble,
    }
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let seconds = headers
        .get(RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

fn sent(error: &reqwest::Error) -> Refusal {
    if error.is_timeout() {
        Refusal::TimedOut
    } else {
        Refusal::Unreachable
    }
}

/// What one call may cost and take.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_tokens: u32,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub json: Value,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// One person's gateway for as long as a session or a check runs.
pub struct NeonText {
    http: reqwest::Client,
    base: String,
    secret: Arc<Secret>,
}

impl NeonText {
    /// `address` as the key ring gives it: checked, without a path.
    pub fn new(address: &str, secret: Arc<Secret>) -> Result<Self, Refusal> {
        Self::over(address, secret, true)
    }

    /// A stand-in on this computer, for a development build's own tests.
    pub fn stand_in(base: &str, secret: Arc<Secret>) -> Result<Self, Refusal> {
        Self::over(base, secret, false)
    }

    fn over(address: &str, secret: Arc<Secret>, https_only: bool) -> Result<Self, Refusal> {
        let http = reqwest::Client::builder()
            .https_only(https_only)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|_| Refusal::Unreachable)?;
        Ok(Self {
            http,
            base: address.to_string(),
            secret,
        })
    }

    async fn send(
        &self,
        request: reqwest::RequestBuilder,
        timeout: Duration,
    ) -> Result<Value, Refusal> {
        let text = Zeroizing::new(format!("Bearer {}", self.secret.expose()));
        let mut bearer = HeaderValue::from_str(&text).map_err(|_| Refusal::WrongKey)?;
        bearer.set_sensitive(true);
        // One deadline for the whole call, a slow body included.
        tokio::time::timeout(timeout, async {
            let mut response = request
                .header(AUTHORIZATION, bearer)
                .send()
                .await
                .map_err(|error| sent(&error))?;
            let status = response.status();
            let wait = retry_after(response.headers());
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|error| sent(&error))? {
                if body.len() + chunk.len() > MAX_ANSWER_BYTES {
                    return Err(Refusal::Unreadable);
                }
                body.extend_from_slice(&chunk);
            }
            let json = serde_json::from_slice(&body);
            if status.is_success() {
                json.map_err(|_| Refusal::Unreadable)
            } else {
                Err(neon_refusal(
                    status.as_u16(),
                    wait,
                    &json.unwrap_or_default(),
                ))
            }
        })
        .await
        .unwrap_or(Err(Refusal::TimedOut))
    }

    /// The models this account may use. It is free, and Neon refuses a wrong
    /// key here, so it also answers whether the key works.
    pub async fn models(&self) -> Result<Vec<String>, Refusal> {
        let list = self
            .send(
                self.http.get(format!("{}/v1/models", self.base)),
                CHECK_TIMEOUT,
            )
            .await?;
        Ok(list["data"]
            .as_array()
            .ok_or(Refusal::Unreadable)?
            .iter()
            .filter_map(|model| model["id"].as_str().map(str::to_string))
            .collect())
    }

    /// One strict answer: exactly `schema`, or a refusal.
    pub async fn answer(
        &self,
        model: &str,
        instructions: &str,
        input: &Value,
        schema: &Value,
        limits: Limits,
    ) -> Result<Answer, Refusal> {
        let body = json!({
            "model": model,
            "max_tokens": limits.max_tokens,
            "messages": [
                { "role": "system", "content": instructions },
                { "role": "user", "content": input.to_string() },
            ],
            "response_format": {
                "type": "json_schema",
                "json_schema": { "name": "answer", "strict": true, "schema": schema },
            },
        });
        let request = self
            .http
            .post(format!("{}/v1/chat/completions", self.base))
            .json(&body);
        let answer = self.send(request, limits.timeout).await?;
        // A cut-off answer has no whole JSON in it and ends here too.
        let json = answer["choices"][0]["message"]["content"]
            .as_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .filter(Value::is_object)
            .ok_or(Refusal::Unreadable)?;
        Ok(Answer {
            json,
            input_tokens: answer["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
            output_tokens: answer["usage"]["completion_tokens"].as_u64().unwrap_or(0),
        })
    }
}

/// The best model for Sidekick that the account may use. A model that isn't
/// in the account's list is never started.
pub fn neon_model(offered: &[String]) -> Result<&'static str, Refusal> {
    NEON_MODELS
        .into_iter()
        .find(|model| offered.iter().any(|offer| offer == model))
        .ok_or(Refusal::NoUsableModel)
}

#[cfg(test)]
mod tests;
