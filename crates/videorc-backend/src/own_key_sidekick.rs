//! Sidekick on a person's own key (plan 285, S10): what a tick says to the
//! AI company the person chose, and what of the answer Videorc believes.
//!
//! The instructions (`own_key_sidekick/instructions.md`) are written for this
//! and approved by the owner on 2026-12-28. They are simpler than the ones
//! Videorc's cloud uses, and nothing here is taken from those.
//!
//! - **YouTube chat never goes out here.** The session doesn't take it in on
//!   an own key; [`ask`] drops it again, as the last guard.
//! - The company gets short ids made up here (`m1`, `q1`, `p1`), never the
//!   platforms' own.
//! - Every id, length and word of the answer is checked against what was
//!   asked. A warning is a hint, never about a moderator, and no question is
//!   marked urgent enough for Videorc to put it on stream by itself: nobody
//!   has checked here that it is fit to be seen.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::ai_keys::{AiKeyProvider, AiKeyRing};
use crate::cohost::{
    CohostErrorDetail, CohostFlagKind, CohostFlagSeverity, CohostMood, CohostPriority,
    CohostPromiseTriggerKind, CohostTone,
};
use crate::own_key_text::{Limits, Refusal, neon_model};
use crate::streaming::StreamPlatform;
use crate::videorc_api::{
    CohostApiError, CohostApiErrorKind, CohostTickFlag, CohostTickMessage, CohostTickPromise,
    CohostTickPromiseTrigger, CohostTickQuestion, CohostTickRequest, CohostTickResponse,
};

/// One tick may take this long and write this much. The plan asks for nine
/// seconds at most; a longer answer than this is no answer.
const LIMITS: Limits = Limits {
    max_tokens: 3000,
    timeout: Duration::from_secs(9),
};

pub const INSTRUCTIONS: &str = include_str!("own_key_sidekick/instructions.md");

const MAX_QUESTIONS: usize = 20;
const MAX_WARNINGS: usize = 10;
const MAX_PROMISES: usize = 20;
const QUESTION_CHARS: usize = 200;
const REPLY_CHARS: usize = 200;
const WHY_CHARS: usize = 140;
const STORY_CHARS: usize = 600;
const PROMISE_CHARS: usize = 160;
const RECAP_CHARS: usize = 140;

/// The first `max` characters of the trimmed text, without line breaks.
fn clip(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(max).collect::<String>().trim_end().into()
}

/// One tick for the company, and the key to its short ids.
pub struct Ask<'a> {
    pub input: Value,
    messages: HashMap<String, &'a CohostTickMessage>,
    questions: HashMap<String, &'a str>,
    promises: HashMap<String, &'a str>,
    /// The streamer was heard in this tick.
    heard: bool,
    prompt_version: u32,
}

/// `None` when nothing is left to read: no chat but YouTube's, and nobody
/// spoke.
pub fn ask(request: &CohostTickRequest) -> Option<Ask<'_>> {
    let messages: Vec<(String, &CohostTickMessage)> = request
        .messages
        .iter()
        .filter(|message| message.platform != StreamPlatform::Youtube)
        .enumerate()
        .map(|(index, message)| (format!("m{}", index + 1), message))
        .collect();
    let heard = request.transcript.as_deref().unwrap_or_default().trim();
    if messages.is_empty() && heard.is_empty() {
        return None;
    }
    let questions: Vec<(String, &str, &str)> = request
        .open_questions
        .iter()
        .enumerate()
        .map(|(index, open)| {
            (
                format!("q{}", index + 1),
                open.id.as_str(),
                open.text.as_str(),
            )
        })
        .collect();
    let promises: Vec<(String, &str, &str)> = request
        .open_promises
        .iter()
        .flatten()
        .enumerate()
        .map(|(index, open)| {
            (
                format!("p{}", index + 1),
                open.id.as_str(),
                open.text.as_str(),
            )
        })
        .collect();
    let waiting = |list: &[(String, &str, &str)]| {
        list.iter()
            .map(|(id, _, text)| json!({ "id": id, "text": text }))
            .collect::<Vec<_>>()
    };
    let input = json!({
        "title": request.stream_title.as_deref().unwrap_or_default(),
        "notes": request.notes,
        "tone": match request.tone {
            CohostTone::Friendly => "friendly",
            CohostTone::Short => "short",
            CohostTone::Professional => "professional",
        },
        "heard": heard,
        "story": request.summary.as_deref().unwrap_or_default(),
        "open": waiting(&questions),
        "promises": waiting(&promises),
        "messages": messages
            .iter()
            .map(|(id, message)| {
                json!({ "id": id, "name": message.author, "text": message.text })
            })
            .collect::<Vec<_>>(),
    });
    Some(Ask {
        input,
        messages: messages.into_iter().collect(),
        questions: questions
            .into_iter()
            .map(|(short, id, _)| (short, id))
            .collect(),
        promises: promises
            .into_iter()
            .map(|(short, id, _)| (short, id))
            .collect(),
        heard: !heard.is_empty(),
        prompt_version: request.prompt_version,
    })
}

/// One tick answered by the person's own company: one request, and nobody
/// else is ever asked.
pub async fn answer_tick(
    ring: &AiKeyRing,
    provider: AiKeyProvider,
    request: &CohostTickRequest,
) -> Result<CohostTickResponse, CohostApiError> {
    // The person's OK is for their chat. The session takes no speech in on an
    // own key; this is the last guard.
    let request = CohostTickRequest {
        transcript: None,
        ..request.clone()
    };
    let Some(ask) = ask(&request) else {
        return serde_json::from_value(json!({
            "promptVersion": request.prompt_version,
            "keepQuestions": true,
        }))
        .map_err(|_| failure(Refusal::Unreadable));
    };
    let answer = match provider {
        AiKeyProvider::NeonGateway => on_neon(ring, &ask).await,
        AiKeyProvider::VercelGateway | AiKeyProvider::Deepgram => Err(Refusal::NoRight),
    };
    answer
        .and_then(|json| ask.read(json).ok_or(Refusal::Unreadable))
        .map_err(failure)
}

async fn on_neon(ring: &AiKeyRing, ask: &Ask<'_>) -> Result<Value, Refusal> {
    // Removed a moment ago: the next pass says so.
    let (neon, settled) = ring.neon().ok_or(Refusal::WrongKey)?;
    let neon = neon?;
    let settle = |model| {
        *settled
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = model;
    };
    let known = *settled
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let model = match known {
        Some(model) => model,
        None => {
            let model = neon_model(&neon.models().await?)?;
            settle(Some(model));
            model
        }
    };
    match neon
        .answer(model, INSTRUCTIONS, &ask.input, &schema(), LIMITS)
        .await
    {
        Ok(answer) => Ok(answer.json),
        Err(refusal) => {
            if matches!(refusal, Refusal::UnknownModel | Refusal::BillingAddress) {
                // The account's list changed: read it again next time.
                settle(None);
            }
            Err(refusal)
        }
    }
}

fn failure(refusal: Refusal) -> CohostApiError {
    CohostApiError {
        kind: CohostApiErrorKind::OwnKey {
            may_pass: refusal.may_pass(),
            again_in: match refusal {
                Refusal::TooFast(wait) => wait,
                _ => None,
            },
        },
        detail: CohostErrorDetail::new(refusal.code(), refusal.neon_message(), None),
    }
}

/// The strict form of the answer.
pub fn schema() -> Value {
    fn object(properties: Value) -> Value {
        let required: Vec<&String> = properties
            .as_object()
            .map(|properties| properties.keys().collect())
            .unwrap_or_default();
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": required,
            "properties": properties,
        })
    }
    let text = json!({ "type": "string" });
    let list = |items: Value| json!({ "type": "array", "items": items });
    object(json!({
        "questions": list(object(json!({
            "id": text, "text": text, "messages": list(text.clone()),
            "urgent": { "type": "boolean" }, "reply": text,
        }))),
        "answered": list(text.clone()),
        "warnings": list(object(json!({
            "message": text,
            "kind": { "type": "string", "enum": ["insult", "spam", "ad", "private"] },
            "why": text,
        }))),
        "mood": { "type": "string", "enum": ["calm", "happy", "tense", "mixed"] },
        "story": text,
        "promises": list(object(json!({ "id": text, "text": text, "when": text }))),
        "kept": list(text.clone()),
        "recap": text,
    }))
}

#[derive(Deserialize)]
struct Said {
    questions: Vec<SaidQuestion>,
    #[serde(default)]
    answered: Vec<String>,
    #[serde(default)]
    warnings: Vec<SaidWarning>,
    #[serde(default)]
    mood: String,
    #[serde(default)]
    story: String,
    #[serde(default)]
    promises: Vec<SaidPromise>,
    #[serde(default)]
    kept: Vec<String>,
    #[serde(default)]
    recap: String,
}

#[derive(Deserialize)]
struct SaidQuestion {
    #[serde(default)]
    id: String,
    text: String,
    #[serde(default)]
    messages: Vec<String>,
    #[serde(default)]
    urgent: bool,
    #[serde(default)]
    reply: String,
}

#[derive(Deserialize)]
struct SaidWarning {
    message: String,
    kind: String,
    #[serde(default)]
    why: String,
}

#[derive(Deserialize)]
struct SaidPromise {
    #[serde(default)]
    id: String,
    text: String,
    #[serde(default)]
    when: String,
}

/// "100 viewers", "in 10 minutes" or nothing.
fn trigger(when: &str) -> CohostTickPromiseTrigger {
    let value = when
        .split(|c: char| !c.is_ascii_digit())
        .find(|digits| !digits.is_empty())
        .and_then(|digits| digits.parse::<u32>().ok())
        .filter(|value| *value > 0)
        .map(f64::from);
    let words = when.to_ascii_lowercase();
    let kind = match value {
        Some(_) if words.contains("viewer") => CohostPromiseTriggerKind::Viewers,
        Some(_) if words.contains("min") => CohostPromiseTriggerKind::Minutes,
        _ => CohostPromiseTriggerKind::None,
    };
    CohostTickPromiseTrigger {
        value: value.filter(|_| kind != CohostPromiseTriggerKind::None),
        kind,
    }
}

impl Ask<'_> {
    /// The answer as a tick's response, or `None` when it isn't one at all.
    pub fn read(&self, answer: Value) -> Option<CohostTickResponse> {
        let said: Said = serde_json::from_value(answer).ok()?;
        let mut open: HashSet<&str> = HashSet::new();
        let mut questions: Vec<(bool, CohostTickQuestion)> = Vec::new();
        for question in said.questions {
            let text = clip(&question.text, QUESTION_CHARS);
            let id = question.id.trim();
            let known = self.questions.get(id).copied();
            let mut seen = HashSet::new();
            let asked: Vec<&CohostTickMessage> = question
                .messages
                .iter()
                .filter(|short| seen.insert(short.as_str()))
                .filter_map(|short| self.messages.get(short.as_str()).copied())
                .collect();
            // A new question nobody in this chat asked is made up.
            if text.is_empty() || (known.is_none() && asked.is_empty()) {
                continue;
            }
            if known.is_some_and(|id| !open.insert(id)) {
                continue;
            }
            let mut askers: Vec<String> = Vec::new();
            let mut platforms: Vec<StreamPlatform> = Vec::new();
            for message in &asked {
                if !askers.contains(&message.author) {
                    askers.push(message.author.clone());
                }
                if !platforms.contains(&message.platform) {
                    platforms.push(message.platform);
                }
            }
            questions.push((
                question.urgent,
                CohostTickQuestion {
                    id: known
                        .map(str::to_string)
                        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
                    text,
                    message_ids: asked.iter().map(|message| message.id.clone()).collect(),
                    askers,
                    platforms,
                    // Never `High`: Videorc puts those on stream by itself.
                    priority: CohostPriority::Normal,
                    suggested_reply: clip(&question.reply, REPLY_CHARS),
                    from_notes: false,
                    on_topic: false,
                    addressed: false,
                    mood: None,
                },
            ));
        }
        // Urgent ones first, each group in the order they came.
        questions.sort_by_key(|(urgent, _)| !urgent);
        questions.truncate(MAX_QUESTIONS);
        let resolved = said
            .answered
            .iter()
            .filter_map(|short| self.questions.get(short.trim()).copied())
            .filter(|id| !open.contains(id))
            .map(str::to_string)
            .collect();
        let mut warned = HashSet::new();
        let flags = said
            .warnings
            .iter()
            .filter_map(|warning| {
                let message = self.messages.get(warning.message.trim())?;
                let staff = message
                    .roles
                    .iter()
                    .flatten()
                    .any(|role| role == "mod" || role == "owner");
                let kind = match warning.kind.as_str() {
                    "insult" => CohostFlagKind::Toxicity,
                    "spam" => CohostFlagKind::Spam,
                    "ad" => CohostFlagKind::SelfPromo,
                    "private" => CohostFlagKind::PersonalInfo,
                    _ => return None,
                };
                (!staff && warned.insert(message.id.as_str())).then(|| CohostTickFlag {
                    message_id: message.id.clone(),
                    kind,
                    severity: CohostFlagSeverity::Medium,
                    reason: clip(&warning.why, WHY_CHARS),
                    confidence: None,
                    target: None,
                    action: None,
                    also_kinds: Vec::new(),
                    rule_index: None,
                })
            })
            .take(MAX_WARNINGS)
            .collect();
        // A promise is something the streamer said aloud. Without a word from
        // them, a new or a kept one can only come from somebody in chat.
        let kept: Vec<String> = said
            .kept
            .iter()
            .filter(|_| self.heard)
            .filter_map(|short| self.promises.get(short.trim()).copied())
            .map(str::to_string)
            .collect();
        let mut listed = HashSet::new();
        let promises = said
            .promises
            .iter()
            .filter_map(|promise| {
                let id = self.promises.get(promise.id.trim()).copied();
                let text = clip(&promise.text, PROMISE_CHARS);
                let again = id.is_some_and(|id| {
                    kept.iter().any(|kept| kept == id) || !listed.insert(id.to_string())
                });
                let new = id.is_none();
                (!text.is_empty() && !again && (self.heard || !new)).then(|| CohostTickPromise {
                    id: id.map(str::to_string),
                    text,
                    trigger: trigger(&promise.when),
                })
            })
            .take(MAX_PROMISES)
            .collect();
        let recap = clip(&said.recap, RECAP_CHARS);
        let story = clip(&said.story, STORY_CHARS);
        Some(CohostTickResponse {
            prompt_version: self.prompt_version,
            questions: questions
                .into_iter()
                .map(|(_, question)| question)
                .collect(),
            resolved,
            keep_questions: false,
            flags,
            mood: match said.mood.as_str() {
                "calm" => Some(CohostMood::Calm),
                "happy" => Some(CohostMood::Hype),
                "tense" => Some(CohostMood::Tense),
                "mixed" => Some(CohostMood::Mixed),
                _ => None,
            },
            usage: None,
            highlights: Vec::new(),
            alerts: Vec::new(),
            mood_scores: None,
            summary: (!story.is_empty()).then_some(story),
            topic: None,
            promises: Some(promises),
            fulfilled_promise_ids: kept,
            recap: (!recap.is_empty()).then_some(recap),
            banter: None,
        })
    }
}

#[cfg(test)]
mod tests;
