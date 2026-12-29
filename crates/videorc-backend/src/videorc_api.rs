//! HTTP client for the Videorc web API (videorc.com) — the desktop account auth
//! bridge.
//!
//! Base URL: release/packaged builds are pinned to Videorc's own two hosts
//! (`videorc_protocol::web_hosts`; `web_host` says which is used now), so a
//! stray environment variable can never redirect the user's Bearer token at
//! another host. Dev/debug builds default to a local `videorc-web` at
//! `http://localhost:3000` and may override via `VIDEORC_API_BASE_URL`, so
//! local sign-in testing works out of the box.

use anyhow::{Context, Result, bail};
use reqwest::multipart;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;

pub(crate) const CAPTION_CHUNK_UPLOAD_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(10);
pub(crate) const AI_CAPABILITIES_REQUEST_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(8);
/// Videorc Cloud control-plane calls (plan 184) are row reads, except
/// creating a show, which places it on a node: the web waits up to 8 s for
/// the node, so the create gets more room than the rest.
pub(crate) const CLOUD_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
pub(crate) const CLOUD_CREATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
/// The lost route asks the node's health for up to 8 s before it answers.
pub(crate) const CLOUD_LOST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
/// Plan 224: the guests list long-polls 25 s on the web; allow it and a margin.
pub(crate) const CLOUD_GUESTS_POLL_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(35);
/// Plan 234 (web control): the state route long-polls up to 25 s; the same
/// room as the guests poll (`docs/cloud/managed-media-wire.md`, section 3).
pub(crate) const CLOUD_STATE_POLL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(35);
/// Plan 234 (web control): a route that acts on the show's media may wait on
/// more than one LiveKit call, each given 8 s by the web. The create's room.
pub(crate) const CLOUD_CONTROL_TIMEOUT: std::time::Duration = CLOUD_CREATE_TIMEOUT;
const DESKTOP_AUTH_EXCHANGE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
/// Co-host ticks are synchronous and small, but the server fans one tick out
/// across a model ladder: a slow-but-alive gateway needs headroom beyond the
/// 8 s cadence floor, while a hung tick must still become a retryable failure,
/// never a stalled engine. The scheduler never overlaps ticks, so a 12 s tick
/// simply delays the next one.
pub(crate) const COHOST_TICK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(12);
const COHOST_TICK_PATH: &str = "/api/ai/cohost/tick";
/// Plan 223 D2: a push is best effort and never holds anything up.
pub(crate) const ALERTS_NOTIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);
/// Plan 223 B2: the watchdog's AI chat read.
pub(crate) const WATCHDOG_CHAT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const WATCHDOG_CHAT_PATH: &str = "/api/ai/watchdog/chat";

/// `POST /api/ai/watchdog/chat`'s body (plan 223 B2), exactly the web's
/// strict `watchdogChatRequestSchema`: `clientVersion`, `consentToProcessChat`
/// (true), `messages` (1 to 20 of `watchdog::ai_read_messages`), `seq`,
/// `sessionClientId`; nothing else. `watchdog::tests` holds it against the
/// schema's bounds.
pub(crate) fn watchdog_chat_request(
    session_client_id: &str,
    messages: Vec<serde_json::Value>,
) -> serde_json::Value {
    serde_json::json!({
        "clientVersion": env!("CARGO_PKG_VERSION"),
        "consentToProcessChat": true,
        "messages": messages,
        "seq": 0,
        "sessionClientId": session_client_id,
    })
}

/// Why a watchdog chat read did not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchdogChatError {
    /// 401 or 403: off for this account or deploy; the stream stops asking.
    Refused(String),
    Other(String),
}
/// The spotlight lane (plan 060 S3) is a fast lane: one evaluation-model call
/// every few seconds while the streamer talks. A slow answer is worth nothing
/// (the transcript has moved on), so the client gives up early and the engine
/// reads the timeout as "no signal", never as a co-host error.
pub(crate) const COHOST_SPOTLIGHT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
const COHOST_SPOTLIGHT_PATH: &str = "/api/ai/cohost/spotlight";
/// Plan 192 D4: the greet route's server budget is 3 s; the client gives it
/// half a second more before the line goes out instead.
pub(crate) const COHOST_GREET_TIMEOUT: std::time::Duration =
    std::time::Duration::from_millis(3_500);
const COHOST_GREET_PATH: &str = "/api/ai/cohost/greet";
/// Greetings one greet request may carry (the route's `items` cap).
pub(crate) const COHOST_GREET_ITEMS_MAX: usize = 6;
/// Plan 225 D10: the memory route's server budget is 20 s and its
/// `maxDuration` 30; the pass runs after the stream, so the client waits
/// for the whole of it.
// The real runner is compiled out of unit tests (they drive a fake), so
// the route's client is unused there.
#[cfg_attr(test, allow(dead_code))]
pub(crate) const COHOST_MEMORY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(32);
const COHOST_MEMORY_PATH: &str = "/api/ai/cohost/memory";
pub(crate) const COHOST_MEMORY_PROMPT_VERSION: u32 = 1;
/// The memory route's caps (zod strict; a bigger body is `invalid-request`).
pub(crate) const COHOST_MEMORY_MAX_BODY_BYTES: usize = 128 * 1024;
pub(crate) const COHOST_MEMORY_PEOPLE_MAX: usize = 15;
pub(crate) const COHOST_MEMORY_MESSAGES_MAX: usize = 20;
pub(crate) const COHOST_MEMORY_MESSAGE_MAX_CHARS: usize = 200;
pub(crate) const COHOST_MEMORY_TEXT_MAX_CHARS: usize = 100;
pub(crate) const COHOST_MEMORY_ADDS_MAX: usize = 2;
pub(crate) const COHOST_MEMORY_NOTE_MAX_CHARS: usize = 300;
pub(crate) const COHOST_MEMORY_SUMMARY_MAX_CHARS: usize = 280;
pub(crate) const COHOST_MEMORY_NAME_MAX_CHARS: usize = 120;
/// Tick v5 (plan 225 D10): the people behind a batch, at most 10 (5 on
/// banter), each with at most 3 memories.
pub(crate) const COHOST_TICK_VIEWERS_MAX: usize = 10;
pub(crate) const COHOST_TICK_BANTER_VIEWERS_MAX: usize = 5;
pub(crate) const COHOST_TICK_VIEWER_NAME_MAX_CHARS: usize = 160;
/// The server rejects a larger body (checked on content-length bytes) as
/// `invalid-request`; the engine trims candidates until the JSON fits.
pub(crate) const COHOST_SPOTLIGHT_MAX_BODY_BYTES: usize = 32 * 1024;
/// The Buddy command parser (plan 140 S8) answers a wake-word utterance the
/// local grammar could not read. The server's own budget is 2 s; past 2.5 s
/// the streamer has moved on, so the engine says "didn't catch that".
pub(crate) const COHOST_COMMAND_TIMEOUT: std::time::Duration =
    std::time::Duration::from_millis(2_500);
const COHOST_COMMAND_PATH: &str = "/api/ai/cohost/command";
/// Plan 209 S19, contract part F: Buddy's planner. The server budget is 3 s;
/// the desktop gives up at 3.5 s and says it did not catch that.
pub(crate) const BUDDY_ACT_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(3_500);
const BUDDY_ACT_PATH: &str = "/api/ai/buddy/act";
/// Plan 169 D4, D7: the set route's own `maxDuration` is 180 s (an idle,
/// then three edits of it in parallel), so the client waits 190. Four PNGs
/// as base64 stay well under 40 MB; a larger body is refused unread.
pub(crate) const COHOST_AVATAR_SET_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(190);
const COHOST_AVATAR_SET_PATH: &str = "/api/ai/cohost/avatar/set";
pub(crate) const COHOST_AVATAR_SET_MAX_RESPONSE_BYTES: usize = 40 * 1024 * 1024;
/// The route's limits (contract part E).
pub(crate) const COHOST_COMMAND_MAX_BODY_BYTES: usize = 16 * 1024;
pub(crate) const COHOST_COMMAND_MAX_CANDIDATES: usize = 20;
const COHOST_COMMAND_UTTERANCE_MAX_CHARS: usize = 300;
const COHOST_COMMAND_AUTHOR_MAX_CHARS: usize = 120;
const COHOST_COMMAND_TEXT_MAX_CHARS: usize = 500;
const COHOST_COMMAND_ID_MAX_CHARS: usize = 200;
const WINDOWS_PILOT_UPDATE_TOKEN_PATH: &str = "/api/desktop/updates/windows-pilot-token";
// --- Buddy pets (plan 168, Phase F) ---
/// The pet routes (videorc-web PR #75): the client timeouts the web side
/// names. A build session is a quick row; identity is one vision call; a
/// sheet is one image edit (the route's own budget is 150 s).
pub(crate) const COHOST_PET_BUILDS_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(15);
pub(crate) const COHOST_PET_IDENTITY_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(60);
pub(crate) const COHOST_PET_SHEET_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(155);
const COHOST_PET_BUILDS_PATH: &str = "/api/ai/cohost/pet/builds";
const COHOST_PET_IDENTITY_PATH: &str = "/api/ai/cohost/pet/identity";
const COHOST_PET_SHEET_PATH: &str = "/api/ai/cohost/pet/sheet";
/// A build session and the identity notes are small; a sheet is a PNG of up
/// to 3072 x 1024 (gaze) or 2048 x 2048 (narrow reactions) as base64, about
/// 8 MB, streamed by the web (plan 172), and refused unread above this.
const COHOST_PET_SMALL_RESPONSE_MAX_BYTES: usize = 256 * 1024;
pub(crate) const COHOST_PET_SHEET_MAX_RESPONSE_BYTES: usize = 24 * 1024 * 1024;
// --- end Buddy pets (plan 168, Phase F) ---
// --- Buddy library (plan 170 D5 to D8) ---
/// Create and redo run the plan 169 generation (the route's `maxDuration` is
/// 180 s), so the client waits as long as the set route's.
pub(crate) const BUDDY_LIBRARY_GENERATE_TIMEOUT: std::time::Duration = COHOST_AVATAR_SET_TIMEOUT;
/// The list, one avatar, an edit, a delete and the profile are plain rows.
pub(crate) const BUDDY_LIBRARY_SHORT_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(15);
/// A pose is a 302 to a short-lived signed URL, then one PNG.
pub(crate) const BUDDY_LIBRARY_POSE_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(30);
const BUDDY_LIBRARY_AVATARS_PATH: &str = "/api/buddy/avatars";
const BUDDY_LIBRARY_PROFILE_PATH: &str = "/api/buddy/profile";
/// 30 avatars of text (a context is at most 4000 characters) stay far under this.
const BUDDY_LIBRARY_SMALL_RESPONSE_MAX_BYTES: usize = 2 * 1024 * 1024;
/// A stored pose is one PNG the generation made (8 MB at most, like a draft's).
pub(crate) const BUDDY_LIBRARY_POSE_MAX_BYTES: usize = 8 * 1024 * 1024;
// --- end Buddy library (plan 170) ---
// --- Buddy alive packs (plan 172 D4, D7 to D10) ---
/// One alive pack file (the atlas is up to 32 MB) moves to or from storage
/// within this; the presign, commit and delete calls are plain rows.
pub(crate) const BUDDY_ALIVE_TRANSFER_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(300);
/// A commit reads every object back and checks the manifest rules.
pub(crate) const BUDDY_ALIVE_COMMIT_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(60);
/// Official packs are static files on the web (`public/buddy/official/`).
pub(crate) const BUDDY_OFFICIAL_ALIVE_PREFIX: &str = "/buddy/official/";
// --- end Buddy alive packs (plan 172) ---
/// Bounded well inside the provider-mutation RPC envelope: an update check must
/// never wait on a slow web edge for long.
pub(crate) const WINDOWS_PILOT_UPDATE_TOKEN_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(10);

/// A short-lived token that reads only the Windows pilot update feed. The web
/// mints it for a signed-in account while Windows is in pilot; the account
/// session itself never leaves the backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsPilotUpdateToken {
    pub token: String,
    pub expires_at: String,
}

/// The web answers "no pilot for this caller" (signed out, pilot closed, or an
/// older web without the endpoint) with these; they are an ordinary `None`, not
/// an update failure.
fn windows_pilot_update_token_refused(status: u16) -> bool {
    matches!(status, 401 | 403 | 404 | 409)
}

fn valid_windows_pilot_update_token(token: &str) -> bool {
    token.starts_with("wpu1.")
        && token.len() <= 512
        && token.bytes().all(|byte| byte.is_ascii_graphic())
}

use crate::cohost::{
    CohostAlertKind, CohostErrorDetail, CohostFlagAction, CohostFlagKind, CohostFlagSeverity,
    CohostFlagTarget, CohostHighlightType, CohostMood, CohostPriority, CohostPromiseTriggerKind,
    CohostReason, CohostTone,
};
use crate::streaming::StreamPlatform;

use crate::protocol::{AiCapabilities, AiQuotaStatus};

const DEV_API_BASE_URL: &str = "http://localhost:3000";
const API_BASE_URL_ENV: &str = "VIDEORC_API_BASE_URL";

/// The effective Videorc web API base URL for this build.
pub fn api_base_url() -> String {
    resolve_api_base_url(
        cfg!(debug_assertions),
        std::env::var(API_BASE_URL_ENV).ok().as_deref(),
    )
}

fn resolve_api_base_url(dev_build: bool, env_override: Option<&str>) -> String {
    if !dev_build {
        // Packaged builds are pinned — never honor the override in production.
        return crate::web_host::active_origin().to_string();
    }
    match env_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(url) => url.trim_end_matches('/').to_string(),
        // Dev defaults to a local videorc-web so sign-in testing is zero-config.
        None => DEV_API_BASE_URL.to_string(),
    }
}

/// The account identity + durable session token obtained by exchanging an
/// encrypted, PKCE-bound desktop authorization code.
pub struct VerifiedSession {
    pub session_token: String,
    pub name: Option<String>,
    pub email: String,
    /// Better Auth `user.image` — the account avatar (Google photo or the
    /// web-uploaded one). Absent for accounts without an avatar.
    pub image: Option<String>,
}

/// The outcome of validating the stored Bearer token via `/api/auth/get-session`.
pub struct SessionRefresh {
    pub status: SessionStatus,
    /// A rotated session token from the `set-auth-token` header, if the server
    /// refreshed it on this request.
    pub rotated_token: Option<String>,
}

pub enum SessionStatus {
    Active {
        name: Option<String>,
        email: String,
        image: Option<String>,
    },
    Unauthorized,
}

// --- Live Co-host tick wire types (contract v3, additive over v2 over v1; field names are load-bearing) ---

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickRequest {
    pub client_version: String,
    pub session_client_id: String,
    pub tick_seq: u64,
    pub prompt_version: u32,
    pub consent_to_process_chat: bool,
    pub tone: CohostTone,
    pub notes: String,
    /// v2 and later: the streamer's normalised chat rules. `None` in the v1
    /// fallback, where the key does not appear at all, so a v1 body stays
    /// byte-identical to what a v1 desktop sends (the server strips unknown
    /// keys now, but the older bodies are kept exact on purpose).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<String>>,
    pub stream_title: Option<String>,
    pub open_questions: Vec<CohostTickOpenQuestion>,
    pub messages: Vec<CohostTickMessage>,
    pub dropped_messages: u64,
    /// v3 (plan 068 D7): transcript finals since the previous tick, newest
    /// 1500 chars. Absent on v1/v2 and when nothing was said. `messages` may
    /// be empty when this is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    /// v3: the rolling stream summary the server returned last time (≤ 600
    /// chars); the server is stateless, the desktop echoes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// v3: the open promises (≤ 20, text ≤ 160; the server rejects more as
    /// `invalid-request`, so the desktop caps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_promises: Option<Vec<CohostTickOpenPromise>>,
    /// v4 (plan 164 S-D3): the user's creature. Absent below v4, so a v3 body
    /// stays byte-identical to what a v3 desktop sends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<CohostTickPersona>,
    /// v4: `banter` asks for one short line on dead air (S-D4); absent means
    /// a normal tick.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<CohostTickIntent>,
    /// v5 (plan 225 D10): read-only context about the people behind this
    /// batch (at most 10; the first 5 on banter): how often they come, what
    /// Buddy remembers them saying and the streamer's note. Absent below v5
    /// and when there is nothing to say, so a v4 body stays byte-identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewers: Option<Vec<CohostTickViewer>>,
}

/// v5 (plan 225 D10), and the greet route's `arrival`: how often a
/// returning person comes. The same three facts on both routes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickArrival {
    pub regular: bool,
    pub streams: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away_days: Option<u32>,
}

impl CohostTickArrival {
    pub fn from_viewer(arrival: &crate::community::ViewerArrival) -> Self {
        Self {
            regular: arrival.regular,
            streams: arrival.streams,
            away_days: arrival.away_days,
        }
    }
}

/// v5: one person behind the batch (plan 225 D10). `memories` holds at
/// most 3 of at most 100 characters, `note` at most 300; the note is the
/// streamer's own words and travels read-only.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickViewer {
    pub name: String,
    pub platform: StreamPlatform,
    pub regular: bool,
    pub streams: u32,
    pub memories: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// v4: the persona the prompt speaks as (plan 164).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickPersona {
    pub name: String,
    pub personality: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CohostTickIntent {
    Tick,
    Banter,
}

/// v4: the mood a reply is said in (plan 164 D18); unknown values read as
/// neutral.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CohostTickMood {
    #[default]
    Neutral,
    Amused,
    Thinking,
    #[serde(other)]
    Unknown,
}

/// v4: the one banter line (≤ 120 chars) a `banter` request returns.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickBanter {
    pub text: String,
    #[serde(default)]
    pub mood: Option<CohostTickMood>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickOpenPromise {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickOpenQuestion {
    pub id: String,
    pub text: String,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickMessage {
    pub id: String,
    pub platform: StreamPlatform,
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roles: Option<Vec<String>>,
    pub text: String,
    pub at: String,
    /// v3: the author's first message in the channel. Absent on v1/v2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_message: Option<bool>,
    /// v5 (plan 225 D10): a returning person's arrival row carries how
    /// often they come. Absent below v5 and on every other row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrival: Option<CohostTickArrival>,
    /// The author's account key (`platform:author_id`), for the engine's
    /// own bookkeeping of who is behind a batch (`viewers`). Never sent.
    #[serde(skip)]
    pub author_key: Option<String>,
}

/// Every v2 field is optional and absent means its default, so a v1 body
/// parses unchanged. Unknown extra fields are ignored; unknown enum strings
/// land on each enum's `Unknown` catch-all; and one item the desktop cannot
/// read (`flags`, `highlights`, `alerts`) is dropped on its own — none of these
/// may fail the whole tick as `MalformedResponse`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickResponse {
    #[serde(default)]
    pub prompt_version: u32,
    #[serde(default)]
    pub questions: Vec<CohostTickQuestion>,
    #[serde(default)]
    pub resolved: Vec<String>,
    /// v2: the server did not regenerate the open set this tick. `questions`
    /// is `[]` and must be ignored; only `resolved` ids leave.
    #[serde(default)]
    pub keep_questions: bool,
    #[serde(default, deserialize_with = "lenient_items")]
    pub flags: Vec<CohostTickFlag>,
    #[serde(default)]
    pub mood: Option<CohostMood>,
    #[serde(default)]
    pub usage: Option<CohostTickUsage>,
    /// v2: comments worth showing on stream, best first, already safety-gated.
    #[serde(default, deserialize_with = "lenient_items")]
    pub highlights: Vec<CohostTickHighlight>,
    /// v2: viewers telling the streamer something is broken.
    #[serde(default, deserialize_with = "lenient_items")]
    pub alerts: Vec<CohostTickAlert>,
    #[serde(default)]
    pub mood_scores: Option<CohostTickMoodScores>,
    /// v3 (plan 068 D7): the rolling stream summary (echoed back next tick).
    #[serde(default)]
    pub summary: Option<String>,
    /// v3: what the streamer is talking about (≤ 60 chars).
    #[serde(default)]
    pub topic: Option<String>,
    /// v3: the FULL open promise set, like `questions`: `id` echoed for a
    /// promise the desktop sent, absent for a new one. `None` when the server
    /// did not speak v3 (the desktop keeps its set).
    #[serde(default, deserialize_with = "lenient_items_opt")]
    pub promises: Option<Vec<CohostTickPromise>>,
    /// v3: promise ids the transcript shows were kept.
    #[serde(default)]
    pub fulfilled_promise_ids: Vec<String>,
    /// v3: a recap for viewers who asked what they missed (≤ 140 chars).
    #[serde(default)]
    pub recap: Option<String>,
    /// v4 (plan 164 S-D4): the banter line, only on an `intent: banter`
    /// request. An unreadable one is dropped, never the whole tick.
    #[serde(default, deserialize_with = "lenient_item")]
    pub banter: Option<CohostTickBanter>,
}

/// One optional item the desktop drops when it does not fit, like
/// `lenient_items` for arrays.
fn lenient_item<'de, D, T>(deserializer: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

/// `lenient_items` for an array the desktop must tell apart from an absent
/// key: `None` when absent or `null`, otherwise the readable items.
fn lenient_items_opt<'de, D, T>(deserializer: D) -> std::result::Result<Option<Vec<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned,
{
    let items = Option::<Vec<serde_json::Value>>::deserialize(deserializer)?;
    Ok(items.map(|items| {
        items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect()
    }))
}

/// A tolerant optional object: a value that does not fit the desktop's shape
/// reads as None instead of failing the body.
fn lenient_option<'de, D, T>(deserializer: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

/// Item-wise tolerant array: an entry that does not fit the desktop's shape is
/// skipped instead of failing the body. `null` reads as empty.
fn lenient_items<'de, D, T>(deserializer: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned,
{
    let items = Option::<Vec<serde_json::Value>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(items
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickQuestion {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub message_ids: Vec<String>,
    #[serde(default)]
    pub askers: Vec<String>,
    #[serde(default)]
    pub platforms: Vec<StreamPlatform>,
    #[serde(default)]
    pub priority: CohostPriority,
    #[serde(default)]
    pub suggested_reply: String,
    #[serde(default)]
    pub from_notes: bool,
    /// v3: the question is about what the streamer is talking about.
    #[serde(default)]
    pub on_topic: bool,
    /// v4 (plan 164 S-D3): the viewer named the Buddy or used `@<name>`.
    #[serde(default)]
    pub addressed: bool,
    /// v4: the mood the drafted reply is said in.
    #[serde(default)]
    pub mood: Option<CohostTickMood>,
}

/// v3 promise as the server returns it. An unknown trigger kind lands on
/// `Unknown` and the engine reads it as `none`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickPromise {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub text: String,
    #[serde(default)]
    pub trigger: CohostTickPromiseTrigger,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickPromiseTrigger {
    #[serde(default)]
    pub kind: CohostPromiseTriggerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickFlag {
    pub message_id: String,
    pub kind: CohostFlagKind,
    pub severity: CohostFlagSeverity,
    #[serde(default)]
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<CohostFlagTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<CohostFlagAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_kinds: Vec<CohostFlagKind>,
    /// Index into the REQUEST's `rules` when `kind` is `rule`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_index: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickHighlight {
    pub message_id: String,
    #[serde(default)]
    pub score: f64,
    #[serde(default, rename = "type")]
    pub highlight_type: CohostHighlightType,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickAlert {
    pub message_id: String,
    pub kind: CohostAlertKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickMoodScores {
    #[serde(default)]
    pub hype: f64,
    #[serde(default)]
    pub tension: f64,
    #[serde(default)]
    pub confusion: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CohostTickUsage {
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub model: String,
}

// --- Live Co-host spotlight wire types (plan 060 S2/S3; field names are load-bearing) ---

/// `POST /api/ai/cohost/spotlight`: the last seconds of the streamer's live
/// captions plus the chat messages they might be talking about. `seq` is the
/// lane's own counter (echoed back), independent of the tick's `tickSeq`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostSpotlightRequest {
    pub client_version: String,
    pub session_client_id: String,
    pub consent_to_process_chat: bool,
    pub transcript: String,
    pub seq: u64,
    pub candidates: Vec<CohostSpotlightCandidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostSpotlightCandidate {
    pub id: String,
    pub text: String,
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roles: Option<Vec<String>>,
    pub at: String,
    /// Present when the candidate is the first message of an open question:
    /// the server then also judges whether the transcript answers it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_text: Option<String>,
}

/// Raw probabilities in request order; a candidate the server could not judge
/// is simply absent. Thresholds are desktop-owned. Item-wise tolerant like the
/// tick response: one unreadable match never fails the call.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CohostSpotlightResponse {
    #[serde(default)]
    pub seq: u64,
    #[serde(default, deserialize_with = "lenient_items")]
    pub matches: Vec<CohostSpotlightMatch>,
    #[serde(default)]
    pub usage: Option<CohostTickUsage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CohostSpotlightMatch {
    pub message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_id: Option<String>,
    /// Is the streamer talking about this message right now (0..1).
    #[serde(default)]
    pub about: f64,
    /// Does the transcript answer the candidate's question (0..1); only for a
    /// candidate that carried a `questionId`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<f64>,
}

// --- Buddy greet wire types (plan 192 D3/D4; field names are load-bearing) ---

/// `POST /api/ai/cohost/greet`: up to [`COHOST_GREET_ITEMS_MAX`] ready
/// greetings the AI writes in the persona's voice. Synchronous and small,
/// like the spotlight: never on the tick. `seq` is the lane's own counter.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostGreetRequest {
    pub client_version: String,
    pub consent_to_process_chat: bool,
    /// The live-chat session id.
    pub session_client_id: String,
    pub seq: u64,
    pub tone: CohostTone,
    /// The persona the lines speak as; the route takes `null` too.
    pub persona: Option<CohostTickPersona>,
    /// The session's first AI greeting: the line may say once that viewers
    /// can ask the persona by name (D6).
    pub introduce: bool,
    pub items: Vec<CohostGreetItem>,
}

/// One greeting to write: the kind, who, the facts the kind has, and the
/// resolved line as the fallback and the style example.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostGreetItem {
    /// Unique in the request (the utterance id), at most 80.
    pub id: String,
    /// One of the 16 greeting kinds (`cohost_greetings::GreetingKind::wire`).
    pub kind: String,
    pub platform: StreamPlatform,
    /// The named viewers, 1 to 3, each at most 120.
    pub names: Vec<String>,
    /// The "and N others" of a collapsed burst.
    pub others: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub months: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streak: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reward: Option<String>,
    /// Welcomes only: the viewer's first message, at most 200.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_message_text: Option<String>,
    /// Plan 225 D10 (Premium): how often the viewer comes, on a welcome of
    /// a returning person. Absent, the request is byte-identical to plan
    /// 192's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrival: Option<CohostTickArrival>,
    /// Plan 225 D10 (Premium): what Buddy remembers them saying in earlier
    /// streams, at most 3 of at most 100; the model may use one, never
    /// word for word. Absent without "Buddy remembers".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memories: Option<Vec<String>>,
    pub fallback_line: String,
}

// --- Buddy memory wire types (plan 225 D10; field names are load-bearing) ---

/// `POST /api/ai/cohost/memory`: one pass after a stream, for the people
/// who chatted (never a YouTube message, never a bot, never anyone
/// forgotten). Strict on the server and at most 128 KB.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostMemoryRequest {
    pub prompt_version: u32,
    pub client_version: String,
    /// The live-chat session id.
    pub session_client_id: String,
    pub consent_to_process_chat: bool,
    /// The route takes `null` for both.
    pub persona: Option<CohostTickPersona>,
    pub stream_title: Option<String>,
    pub counts: CohostMemoryCounts,
    /// 1 to 15, by message count.
    pub people: Vec<CohostMemoryPerson>,
}

/// The stream's Community counts, for the audience summary.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostMemoryCounts {
    pub regulars_back: u32,
    pub first_timers: u32,
    pub first_timers_stayed: u32,
    pub comebacks: u32,
}

/// One person of the pass: their newest messages this stream (1 to 20,
/// each at most 200 characters, from Twitch, X or Kick only), what Buddy
/// already knows (at most 8) and the streamer's note (read-only).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostMemoryPerson {
    /// Unique in the request, at most 80.
    pub r#ref: String,
    pub name: String,
    pub platforms: Vec<StreamPlatform>,
    pub regular: bool,
    pub streams: u32,
    pub messages: Vec<CohostMemoryMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memories: Option<Vec<CohostMemoryKnown>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostMemoryMessage {
    pub at: String,
    pub platform: StreamPlatform,
    pub text: String,
}

/// A memory the desktop already holds, by its id; the answer updates or
/// removes it by that id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostMemoryKnown {
    pub id: String,
    pub text: String,
}

/// The route's 200: one entry per person in request order (an entry for a
/// ref the request did not send is ignored), the two-sentence summary when
/// there is one, the model and its usage. Item-wise tolerant like the tick.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CohostMemoryResponse {
    #[serde(default, deserialize_with = "lenient_items")]
    pub people: Vec<CohostMemoryPersonResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub usage: Option<CohostTickUsage>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostMemoryPersonResult {
    pub r#ref: String,
    #[serde(default)]
    pub add: Vec<CohostMemoryAdd>,
    #[serde(default)]
    pub update: Vec<CohostMemoryKnown>,
    #[serde(default)]
    pub remove: Vec<String>,
}

/// A new memory and the platform of the message that taught it, so it
/// lands on the right account (a split returns it there, D4).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostMemoryAdd {
    pub text: String,
    pub platform: StreamPlatform,
}

/// A missing id means "use the fallback". Item-wise tolerant like the tick
/// response: one unreadable line never fails the call.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CohostGreetResponse {
    #[serde(default, deserialize_with = "lenient_items")]
    pub lines: Vec<CohostGreetLine>,
    #[serde(default)]
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostGreetLine {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub mood: Option<CohostTickMood>,
}

// --- Buddy look wire types (plan 169 D4, D5) ---

/// `POST /api/ai/cohost/avatar/set`. A create carries a description, an
/// inspiration picture (base64 PNG, JPEG or WebP, at most 3 MB decoded) or
/// both; a redo carries `redo` (talk, laugh or think) and `base` (the
/// draft's idle PNG) and neither of the others. The route is strict.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CohostAvatarSetRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inspiration: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redo: Option<crate::cohost::CohostAvatarState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

/// One delivered picture: a PNG, returned even when the model gave no alpha.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostAvatarResponse {
    pub png_base64: String,
    #[serde(default)]
    pub opaque: bool,
}

/// The pictures a set delivered, per state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CohostAvatarSetImages {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<CohostAvatarResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub talk: Option<CohostAvatarResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub laugh: Option<CohostAvatarResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub think: Option<CohostAvatarResponse>,
}

impl CohostAvatarSetImages {
    pub fn get(&self, state: crate::cohost::CohostAvatarState) -> Option<&CohostAvatarResponse> {
        use crate::cohost::CohostAvatarState;
        match state {
            CohostAvatarState::Idle => self.idle.as_ref(),
            CohostAvatarState::Talk => self.talk.as_ref(),
            CohostAvatarState::Laugh => self.laugh.as_ref(),
            CohostAvatarState::Think => self.think.as_ref(),
        }
    }
}

/// Why the web left one state out of a set (its slot was released).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CohostAvatarSetFailure {
    pub code: String,
    pub message: String,
}

/// The set route's 200: the pictures it made and why any other state is
/// missing. A failed idle fails the whole call (an error envelope), so a
/// 200 always carries idle on a create.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CohostAvatarSetResponse {
    #[serde(default)]
    pub images: CohostAvatarSetImages,
    #[serde(default)]
    pub failed:
        std::collections::BTreeMap<crate::cohost::CohostAvatarState, CohostAvatarSetFailure>,
}

// --- Buddy library wire types (plan 170 D5 to D8; videorc-web lib/buddy/library.ts) ---
// Named `BuddyLibraryWeb*` so they never meet the persona's `BuddyAvatar`
// (Still or Alive). The desktop renderer never sees these: the backend turns
// them into `cohost_library::BuddyLibraryEntry`.

/// One pose of an account avatar: `/api/buddy/avatars/<id>/<state>?v=<8 hex>`
/// (the `v` changes exactly when the picture does).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebPose {
    pub url: String,
    #[serde(default)]
    pub opaque: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebPoses {
    pub idle: BuddyLibraryWebPose,
    #[serde(default)]
    pub talk: Option<BuddyLibraryWebPose>,
    #[serde(default)]
    pub laugh: Option<BuddyLibraryWebPose>,
    #[serde(default)]
    pub think: Option<BuddyLibraryWebPose>,
}

impl BuddyLibraryWebPoses {
    pub fn get(&self, state: crate::cohost::CohostAvatarState) -> Option<&BuddyLibraryWebPose> {
        use crate::cohost::CohostAvatarState;
        match state {
            CohostAvatarState::Idle => Some(&self.idle),
            CohostAvatarState::Talk => self.talk.as_ref(),
            CohostAvatarState::Laugh => self.laugh.as_ref(),
            CohostAvatarState::Think => self.think.as_ref(),
        }
    }
}

/// A user's own avatar as the web returns it (the shapes' `BuddyAvatar`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebAvatar {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub personality: String,
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub look_version: u32,
    pub created_at: String,
    pub updated_at: String,
    pub poses: BuddyLibraryWebPoses,
    /// The Buddy's alive pack (plan 172 D9); one this build cannot read
    /// reads as none, never as a broken avatar.
    #[serde(default, deserialize_with = "lenient_option")]
    pub alive: Option<BuddyLibraryWebAlive>,
}

/// One file of an account Buddy's alive pack:
/// `/api/buddy/avatars/<id>/alive/<name>?v=<first 8 of sha256>`, a 302 to a
/// short-lived signed URL.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebAliveFile {
    pub name: String,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}

/// An account Buddy's alive pack (plan 172 D9).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebAlive {
    pub pack_id: String,
    pub version: u32,
    pub cell_size: u32,
    pub frames: u32,
    pub files: Vec<BuddyLibraryWebAliveFile>,
}

/// A file the app declares before it uploads it (plan 172 D8).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyUploadFile {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}

/// `POST /api/buddy/avatars/:id/alive`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyAliveUploadRequest {
    pub pack_id: String,
    pub files: Vec<BuddyUploadFile>,
}

/// `POST /api/buddy/avatars/import`: a Buddy made on this computer joins the
/// library (no generation, no allowance).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyImportRequest {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personality: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    pub files: Vec<BuddyUploadFile>,
}

/// One presigned PUT: the file goes straight to storage with these headers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyUploadTarget {
    pub name: String,
    pub url: String,
    pub method: String,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
}

/// The presign answer of the alive and import routes: a signed token for the
/// commit and one PUT per declared file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyUploadPlan {
    pub upload_id: String,
    #[serde(default)]
    pub expires_at: Option<String>,
    pub uploads: Vec<BuddyUploadTarget>,
}

/// `POST .../alive/commit` and `.../import/commit`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyUploadCommit {
    pub upload_id: String,
}

/// Whether `url` is an alive file path this client may send the bearer to:
/// `/api/buddy/avatars/<avatarId>/alive/<name>`, on the API host.
pub(crate) fn buddy_alive_path_ok(url: &str, avatar_id: &str) -> bool {
    buddy_pose_path_ok(url) && url.starts_with(&format!("/api/buddy/avatars/{avatar_id}/alive/"))
}

/// Where a presigned PUT may go: https, or plain http on this machine (a
/// local web in development and the tests' fake storage).
pub(crate) fn presigned_url_ok(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    match parsed.scheme() {
        "https" => parsed.host_str().is_some(),
        "http" => matches!(parsed.host_str(), Some("127.0.0.1" | "localhost")),
        _ => false,
    }
}

/// `GET /api/buddy/avatars`: newest first. One avatar the desktop cannot
/// read is skipped, never the whole list.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebList {
    #[serde(default, deserialize_with = "lenient_items")]
    pub avatars: Vec<BuddyLibraryWebAvatar>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub active_avatar_id: Option<String>,
    #[serde(default)]
    pub profile_updated_at: Option<String>,
}

/// `POST /api/buddy/avatars`. `name` is required; a description or an
/// inspiration picture (base64, at most 3 MB decoded) is too.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebCreateRequest {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inspiration: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personality: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

/// The create's streamed 200: the stored avatar and the PNGs, so the desktop
/// needs no second download, and why any of talk, laugh or think is missing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebCreateResponse {
    pub avatar: BuddyLibraryWebAvatar,
    #[serde(default)]
    pub images: CohostAvatarSetImages,
    #[serde(default)]
    pub failed:
        std::collections::BTreeMap<crate::cohost::CohostAvatarState, CohostAvatarSetFailure>,
}

impl BuddyLibraryWebCreateResponse {
    /// The pictures as the plan 169 draft store reads a set.
    pub fn as_set(&self) -> CohostAvatarSetResponse {
        CohostAvatarSetResponse {
            images: self.images.clone(),
            failed: self.failed.clone(),
        }
    }
}

/// `GET` and `PATCH /api/buddy/avatars/:id`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebAvatarResponse {
    pub avatar: BuddyLibraryWebAvatar,
}

/// `PATCH /api/buddy/avatars/:id`: at least one field.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personality: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

impl BuddyLibraryWebPatch {
    pub fn is_empty(&self) -> bool {
        self.name.is_none() && self.personality.is_none() && self.context.is_none()
    }
}

/// `DELETE /api/buddy/avatars/:id`: deleting the active one clears the
/// profile and moves its clock.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebDeleted {
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub active_avatar_id: Option<String>,
    #[serde(default)]
    pub profile_updated_at: Option<String>,
}

/// `POST /api/buddy/avatars/:id/redo`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebRedoRequest {
    pub state: crate::cohost::CohostAvatarState,
}

/// The redo's streamed 200: the avatar with its new pose URL and the PNG.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebRedoResponse {
    pub avatar: BuddyLibraryWebAvatar,
    #[serde(default)]
    pub images: CohostAvatarSetImages,
}

/// `GET` and `PUT /api/buddy/profile`: the account's choice and its clock.
/// The request always carries `activeAvatarId` (null clears it).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct BuddyLibraryWebProfile {
    #[serde(default)]
    pub active_avatar_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_updated_at: Option<String>,
}

/// Whether `url` is a pose path this client may send the bearer to: a path
/// under `/api/buddy/avatars/` on the API host, never an absolute URL.
pub(crate) fn buddy_pose_path_ok(url: &str) -> bool {
    url.starts_with("/api/buddy/avatars/")
        && !url.contains("..")
        && !url.contains('\\')
        && !url.contains("//")
        && url.len() <= 512
        && url.bytes().all(|byte| byte.is_ascii_graphic())
}

/// A static path on the web this client reads without credentials: plain
/// path characters only, no `..`, no query.
pub(crate) fn buddy_static_path_ok(path: &str) -> bool {
    path.starts_with('/')
        && !path.contains("..")
        && !path.contains("//")
        && path.len() <= 256
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.'))
}

// --- end Buddy library wire types (plan 170) ---

// --- Buddy pets (plan 168, Phase F) ---

/// `POST /api/ai/cohost/pet/builds`: one creation's server-side session.
/// Nothing is metered when it opens.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostPetBuildSession {
    pub build_id: String,
    pub sheets_allowed: u32,
    pub redos_allowed: u32,
    pub pilots_allowed: u32,
    /// ISO 8601, 24 h after the session opened.
    pub expires_at: String,
}

/// `POST /api/ai/cohost/pet/identity`: the reference as base64 PNG.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostPetIdentityRequest {
    pub build_id: String,
    pub reference: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostPetIdentityResponse {
    pub notes: crate::buddy_pet_create::BuddyPetIdentityNotes,
}

/// `POST /api/ai/cohost/pet/sheet`: one generated sheet, an edit of the
/// reference with the identity notes. `row` rides with `gaze` only.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostPetSheetRequest {
    pub build_id: String,
    pub kind: crate::buddy_pet_create::BuddyPetSheetKindName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<crate::buddy_pet_build::GazeRow>,
    pub reference: String,
    pub notes: crate::buddy_pet_create::BuddyPetIdentityNotes,
    pub redo: bool,
}

/// The route's answer: the sheet (returned even when it came back opaque)
/// and what is left of this creation's allowance.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostPetSheetResponse {
    pub png_base64: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub opaque: bool,
    pub sheets_remaining: u32,
    pub redos_remaining: u32,
}

// --- end Buddy pets (plan 168, Phase F) ---

// --- Buddy command parser wire types (plan 140 S8, contract part E) ---

/// `POST /api/ai/cohost/command`: what the streamer said after "Buddy" that
/// the local grammar could not read, plus the chat comments it may mean.
/// Build it with `CohostCommandRequest::shaped`, which enforces the route's
/// limits; the client refuses anything else without sending.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostCommandRequest {
    pub client_version: String,
    pub session_client_id: String,
    pub consent_to_process_chat: bool,
    pub seq: u64,
    pub utterance: String,
    /// The comment the streamer is talking about (or the one on stream), so
    /// "this one" can resolve. Always one of `candidates` when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_message_id: Option<String>,
    pub candidates: Vec<CohostCommandCandidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CohostCommandCandidate {
    pub id: String,
    pub author: String,
    pub text: String,
    pub at: String,
}

impl CohostCommandRequest {
    /// The request the route accepts, or `None` when nothing worth sending
    /// is left. The utterance is trimmed and capped at 300 UTF-16 units.
    /// Candidates keep their order (newest first): one with an empty or
    /// overlong id, a repeated id, empty text or an unreadable time is
    /// dropped; author (120) and text (500) are trimmed and capped, an empty
    /// author reads "Viewer". At most 20 are kept, the focus always among
    /// them (it replaces the last one when it fell outside), and the oldest
    /// non-focus ones go until the body fits 16 KB. A focus that names no
    /// kept candidate is dropped.
    pub fn shaped(
        client_version: &str,
        session_client_id: &str,
        seq: u64,
        utterance: &str,
        focus_message_id: Option<&str>,
        candidates: Vec<CohostCommandCandidate>,
    ) -> Option<Self> {
        let utterance =
            crate::cohost::truncate_utf16(utterance.trim(), COHOST_COMMAND_UTTERANCE_MAX_CHARS)
                .trim()
                .to_string();
        if utterance.is_empty() {
            return None;
        }
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut shaped: Vec<CohostCommandCandidate> = candidates
            .into_iter()
            .filter_map(shape_cohost_command_candidate)
            .filter(|candidate| seen.insert(candidate.id.clone()))
            .collect();
        let focus = focus_message_id
            .map(str::trim)
            .filter(|focus| shaped.iter().any(|candidate| candidate.id == *focus))
            .map(str::to_string);
        if shaped.len() > COHOST_COMMAND_MAX_CANDIDATES {
            let focus_index = focus.as_deref().and_then(|focus| {
                shaped
                    .iter()
                    .position(|candidate| candidate.id == focus)
                    .filter(|index| *index >= COHOST_COMMAND_MAX_CANDIDATES)
            });
            let focus_candidate = focus_index.map(|index| shaped.remove(index));
            shaped.truncate(COHOST_COMMAND_MAX_CANDIDATES);
            if let Some(focus_candidate) = focus_candidate {
                shaped.pop();
                shaped.push(focus_candidate);
            }
        }
        if shaped.is_empty() {
            return None;
        }
        let mut request = Self {
            client_version: client_version.to_string(),
            session_client_id: session_client_id.to_string(),
            consent_to_process_chat: true,
            seq,
            utterance,
            focus_message_id: focus,
            candidates: shaped,
        };
        while request.body_bytes() > COHOST_COMMAND_MAX_BODY_BYTES {
            let drop_index = request
                .candidates
                .iter()
                .rposition(|candidate| {
                    request.focus_message_id.as_deref() != Some(candidate.id.as_str())
                })
                .filter(|_| request.candidates.len() > 1);
            request.candidates.remove(drop_index?);
        }
        Some(request)
    }

    fn body_bytes(&self) -> usize {
        serde_json::to_vec(self)
            .map(|body| body.len())
            .unwrap_or(usize::MAX)
    }

    /// The route's own limits, checked again by the client before it sends.
    pub fn validate(&self) -> std::result::Result<(), String> {
        let units = |value: &str| value.encode_utf16().count();
        if !self.consent_to_process_chat {
            return Err("consent to process chat is required".to_string());
        }
        let utterance = self.utterance.trim();
        if utterance.is_empty() || units(utterance) > COHOST_COMMAND_UTTERANCE_MAX_CHARS {
            return Err("the utterance must be 1 to 300 characters".to_string());
        }
        if self.candidates.is_empty() || self.candidates.len() > COHOST_COMMAND_MAX_CANDIDATES {
            return Err("there must be 1 to 20 candidates".to_string());
        }
        let mut ids = std::collections::HashSet::new();
        for candidate in &self.candidates {
            if shape_cohost_command_candidate(candidate.clone()).as_ref() != Some(candidate) {
                return Err(format!("candidate {} is out of shape", candidate.id));
            }
            if !ids.insert(candidate.id.as_str()) {
                return Err(format!("candidate {} is repeated", candidate.id));
            }
        }
        if let Some(focus) = self.focus_message_id.as_deref()
            && !ids.contains(focus)
        {
            return Err("the focus must be one of the candidates".to_string());
        }
        if self.body_bytes() > COHOST_COMMAND_MAX_BODY_BYTES {
            return Err("the body is larger than 16 KB".to_string());
        }
        Ok(())
    }
}

/// One candidate as the route accepts it, or `None` when it cannot be.
fn shape_cohost_command_candidate(
    candidate: CohostCommandCandidate,
) -> Option<CohostCommandCandidate> {
    let id = candidate.id.trim();
    if id.is_empty() || id.encode_utf16().count() > COHOST_COMMAND_ID_MAX_CHARS {
        return None;
    }
    let text = crate::cohost::truncate_utf16(candidate.text.trim(), COHOST_COMMAND_TEXT_MAX_CHARS)
        .trim()
        .to_string();
    if text.is_empty() {
        return None;
    }
    let at = candidate.at.trim();
    if at.is_empty() || at.len() > 64 || chrono::DateTime::parse_from_rfc3339(at).is_err() {
        return None;
    }
    let author =
        crate::cohost::truncate_utf16(candidate.author.trim(), COHOST_COMMAND_AUTHOR_MAX_CHARS)
            .trim()
            .to_string();
    Some(CohostCommandCandidate {
        id: id.to_string(),
        author: if author.is_empty() {
            "Viewer".to_string()
        } else {
            author
        },
        text,
        at: at.to_string(),
    })
}

/// Raw probabilities; the desktop owns the thresholds (`cohost.rs`). Read
/// open: `usage` and any newer key are ignored, a missing `intent` reads as
/// an empty choice (nothing to do), and an unreadable target is skipped.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CohostCommandResponse {
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub intent: CohostCommandIntent,
    #[serde(default, deserialize_with = "lenient_items")]
    pub targets: Vec<CohostCommandTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CohostCommandIntent {
    /// `highlight`, `remove`, `clear` or `none`; an open string so a newer
    /// choice reads as "nothing to do" instead of failing the body.
    #[serde(default)]
    pub choice: String,
    #[serde(default)]
    pub probabilities: CohostCommandProbabilities,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CohostCommandProbabilities {
    #[serde(default)]
    pub highlight: f64,
    #[serde(default)]
    pub remove: f64,
    #[serde(default)]
    pub clear: f64,
    #[serde(default)]
    pub none: f64,
}

impl CohostCommandProbabilities {
    /// The probability of `choice`; 0 for a choice this build does not know.
    pub fn of(&self, choice: &str) -> f64 {
        match choice {
            "highlight" => self.highlight,
            "remove" => self.remove,
            "clear" => self.clear,
            "none" => self.none,
            _ => 0.0,
        }
    }
}

/// "Is the streamer pointing at this comment?" for one candidate. A
/// candidate the server could not judge is absent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CohostCommandTarget {
    pub message_id: String,
    #[serde(default)]
    pub probability: f64,
}

/// Every failed tick outcome: the classification the engine acts on
/// (`kind` → status/backoff, `reason()` → renderer reason) plus the server's
/// own diagnosis (`detail`) that rides `cohost.state` so "AI returned an
/// error" is never the whole story.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CohostApiError {
    pub kind: CohostApiErrorKind,
    pub detail: CohostErrorDetail,
}

/// Classified from the error envelope code first and the HTTP status second.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CohostApiErrorKind {
    /// 401: the stored bearer no longer works (session expired/rotated).
    Unauthorized,
    /// 403 `premium-required` (and any other 403: ops blocklist).
    PremiumRequired,
    /// 400 `consent-required`.
    ConsentRequired,
    /// 400 `prompt-version-unsupported`: this build is behind the server.
    PromptVersionUnsupported,
    /// 400 `invalid-request`: a desktop-side request bug (zod rejection).
    InvalidRequest,
    /// 429 `quota-exhausted` (+ Retry-After seconds when the server sent one).
    QuotaExhausted {
        retry_after: Option<std::time::Duration>,
    },
    /// 503 `ai-gateway-not-configured` | `cohost-disabled`.
    ServerUnconfigured,
    /// 502 `ai-gateway-error` and any other server failure.
    GatewayError,
    /// Transport failure (`network`) or the tick timeout (`timeout`).
    Network,
    /// 200 with a body that does not match the contract.
    MalformedResponse,
    /// Plan 285: a person's own AI key gave no answer. `may_pass`: it can
    /// work later without their help.
    OwnKey {
        may_pass: bool,
        again_in: Option<std::time::Duration>,
    },
}

/// Detail codes the desktop assigns itself when no server envelope exists.
pub const COHOST_DETAIL_CODE_NETWORK: &str = "network";
pub const COHOST_DETAIL_CODE_TIMEOUT: &str = "timeout";
pub const COHOST_DETAIL_CODE_MALFORMED_RESPONSE: &str = "malformed-response";

impl CohostApiError {
    pub fn reason(&self) -> CohostReason {
        match self.kind {
            CohostApiErrorKind::Unauthorized => CohostReason::SessionExpired,
            CohostApiErrorKind::PremiumRequired => CohostReason::PremiumRequired,
            CohostApiErrorKind::ConsentRequired => CohostReason::ConsentRequired,
            CohostApiErrorKind::PromptVersionUnsupported
            | CohostApiErrorKind::ServerUnconfigured => CohostReason::ServerUnconfigured,
            CohostApiErrorKind::QuotaExhausted { .. } => CohostReason::QuotaExhausted,
            CohostApiErrorKind::InvalidRequest
            | CohostApiErrorKind::GatewayError
            | CohostApiErrorKind::MalformedResponse => CohostReason::GatewayError,
            CohostApiErrorKind::Network => CohostReason::Network,
            CohostApiErrorKind::OwnKey { .. } => CohostReason::OwnKey,
        }
    }

    pub fn message(&self) -> &str {
        &self.detail.message
    }

    /// A transport failure before any HTTP status existed.
    pub fn network(message: impl Into<String>) -> Self {
        Self {
            kind: CohostApiErrorKind::Network,
            detail: CohostErrorDetail::new(COHOST_DETAIL_CODE_NETWORK, message, None),
        }
    }

    /// The request outlived `COHOST_TICK_TIMEOUT`.
    pub fn timeout(message: impl Into<String>) -> Self {
        Self {
            kind: CohostApiErrorKind::Network,
            detail: CohostErrorDetail::new(COHOST_DETAIL_CODE_TIMEOUT, message, None),
        }
    }

    /// A success status whose body does not match the tick contract.
    pub fn malformed_response(status: u16, message: impl Into<String>) -> Self {
        Self {
            kind: CohostApiErrorKind::MalformedResponse,
            detail: CohostErrorDetail::new(
                COHOST_DETAIL_CODE_MALFORMED_RESPONSE,
                message,
                Some(status),
            ),
        }
    }

    pub(crate) fn from_transport(error: reqwest::Error) -> Self {
        Self::from_transport_within(error, COHOST_TICK_TIMEOUT)
    }

    fn from_transport_within(error: reqwest::Error, timeout: std::time::Duration) -> Self {
        if error.is_timeout() {
            Self::timeout(format!(
                "Sidekick did not answer within {} s.",
                timeout.as_secs()
            ))
        } else {
            Self::network(format!("Could not reach Sidekick: {error}"))
        }
    }
}

/// `Retry-After` as delay-seconds. HTTP-date forms are not parsed; the engine
/// falls back to its default quota pause.
pub(crate) fn parse_retry_after_seconds(value: Option<&str>) -> Option<std::time::Duration> {
    value
        .map(str::trim)
        .and_then(|value| value.parse::<u64>().ok())
        .map(std::time::Duration::from_secs)
}

/// `/api/buddy/avatars/<id>` for a user avatar id (a lowercase uuid); any
/// other id is refused before anything is sent.
fn buddy_avatar_path(avatar_id: &str) -> std::result::Result<String, CohostApiError> {
    if crate::cohost_library::user_avatar_id_ok(avatar_id) {
        Ok(format!("{BUDDY_LIBRARY_AVATARS_PATH}/{avatar_id}"))
    } else {
        Err(CohostApiError {
            kind: CohostApiErrorKind::InvalidRequest,
            detail: CohostErrorDetail::new(
                "invalid-request",
                "That is not a library avatar id.",
                None,
            ),
        })
    }
}

/// A success body read whole, refused above `max_bytes` (by its length
/// header first, then by what arrived).
async fn read_capped_body(
    response: reqwest::Response,
    status: reqwest::StatusCode,
    timeout: std::time::Duration,
    max_bytes: usize,
) -> std::result::Result<Vec<u8>, CohostApiError> {
    let too_large = || {
        CohostApiError::malformed_response(
            status.as_u16(),
            "The response is larger than this route ever sends.",
        )
    };
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err(too_large());
    }
    let body = response.bytes().await.map_err(|error| {
        if error.is_timeout() {
            return CohostApiError::from_transport_within(error, timeout);
        }
        CohostApiError::malformed_response(
            status.as_u16(),
            format!("Could not read the response: {error}"),
        )
    })?;
    if body.len() > max_bytes {
        return Err(too_large());
    }
    Ok(body.to_vec())
}

pub(crate) fn classify_cohost_failure(
    status: u16,
    code: &str,
    message: String,
    retry_after: Option<&str>,
) -> CohostApiError {
    let kind = match code {
        "unauthorized" => CohostApiErrorKind::Unauthorized,
        "premium-required" => CohostApiErrorKind::PremiumRequired,
        "consent-required" => CohostApiErrorKind::ConsentRequired,
        "prompt-version-unsupported" => CohostApiErrorKind::PromptVersionUnsupported,
        "invalid-request" => CohostApiErrorKind::InvalidRequest,
        "quota-exhausted" => CohostApiErrorKind::QuotaExhausted {
            retry_after: parse_retry_after_seconds(retry_after),
        },
        "ai-gateway-not-configured" | "cohost-disabled" => CohostApiErrorKind::ServerUnconfigured,
        _ => match status {
            401 => CohostApiErrorKind::Unauthorized,
            403 => CohostApiErrorKind::PremiumRequired,
            400 => CohostApiErrorKind::InvalidRequest,
            429 => CohostApiErrorKind::QuotaExhausted {
                retry_after: parse_retry_after_seconds(retry_after),
            },
            503 => CohostApiErrorKind::ServerUnconfigured,
            _ => CohostApiErrorKind::GatewayError,
        },
    };
    CohostApiError {
        kind,
        detail: CohostErrorDetail::new(code, message, Some(status)),
    }
}

/// Plan 191: one HTTP client for every `VideorcApiClient` in the process. A
/// `reqwest::Client` owns its connection pool and TLS config, so building one
/// per `new()` paid a fresh TCP + TLS handshake on every Buddy tick, voice
/// command, captions start and account refresh. A clone is an `Arc` bump that
/// shares the pool. Its one option, the user agent, is fixed for the process:
/// Electron sets `VIDEORC_APP_VERSION` once, when it spawns the backend.
static SHARED_HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();

/// How many times `shared_http()` built a client (tests only).
#[cfg(test)]
static SHARED_HTTP_BUILDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The process-wide client, built on first use. A failed build returns its
/// error and is not cached, so a later call tries again. Two first callers may
/// both build; the one that loses the race drops its client and shares the
/// stored one.
fn shared_http() -> Result<reqwest::Client> {
    if let Some(http) = SHARED_HTTP.get() {
        return Ok(http.clone());
    }
    let http = reqwest::Client::builder()
        .user_agent(crate::performance_check::desktop_user_agent())
        .build()
        .context("Could not build the Videorc API HTTP client.")?;
    #[cfg(test)]
    SHARED_HTTP_BUILDS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Ok(SHARED_HTTP.get_or_init(|| http).clone())
}

/// The downloader shares the feed's dev-only extra root. Production keeps
/// normal rustls roots and never even reads the override environment variable.
/// HTTPS-only also refuses redirects from a segment to plain HTTP.
fn build_recording_http(
    dev_build: bool,
    read_ca_file: impl FnOnce() -> Option<String>,
) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder().https_only(true);
    if dev_build {
        let ca_file = read_ca_file();
        if let Some(pem) = crate::recording::cloud_feed_extra_ca_pem(true, ca_file.as_deref())? {
            for certificate in reqwest::Certificate::from_pem_bundle(&pem)
                .context("The recording download test root is not a PEM certificate.")?
            {
                builder = builder.add_root_certificate(certificate);
            }
        }
    }
    builder
        .build()
        .context("Could not build the recording download HTTP client.")
}

fn recording_http() -> Result<&'static reqwest::Client> {
    static RECORDING_HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    if let Some(client) = RECORDING_HTTP.get() {
        return Ok(client);
    }
    let client = build_recording_http(cfg!(debug_assertions), || {
        std::env::var(crate::recording::CLOUD_FEED_CA_FILE_ENV).ok()
    })?;
    Ok(RECORDING_HTTP.get_or_init(|| client))
}

/// A thin client over the Videorc web API.
#[derive(Clone)]
pub struct VideorcApiClient {
    base_url: String,
    http: reqwest::Client,
}

impl VideorcApiClient {
    pub fn new() -> Result<Self> {
        Ok(Self {
            base_url: api_base_url(),
            http: shared_http()?,
        })
    }

    /// The client over a service a test runs itself.
    #[cfg(test)]
    pub(crate) fn at_for_test(base_url: String) -> Result<Self> {
        Ok(Self {
            base_url,
            http: shared_http()?,
        })
    }

    pub(crate) async fn clips_bytes(
        &self,
        token: &str,
        show: &str,
        method: &str,
        query: &[(&str, String)],
        body: Option<serde_json::Value>,
        limit: usize,
    ) -> Result<Vec<u8>> {
        anyhow::ensure!(
            show.starts_with("sh_")
                && show.len() <= 160
                && show.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "invalid-clip-show"
        );
        let path = format!("/api/cloud/shows/{show}/clips");
        let mut url = reqwest::Url::parse(&self.endpoint(&path))?;
        for (key, value) in query {
            url.query_pairs_mut().append_pair(key, value);
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let mut req = client
            .request(reqwest::Method::from_bytes(method.as_bytes())?, url)
            .bearer_auth(token);
        if let Some(body) = body {
            req = req.json(&body);
        }
        let mut response = self
            .cloud_send(req, &path, std::time::Duration::from_secs(12))
            .await
            .map_err(|(_, body)| {
                let code = body
                    .get("error")
                    .and_then(|e| {
                        e.as_str()
                            .or_else(|| e.get("code").and_then(|v| v.as_str()))
                    })
                    .unwrap_or("clips-unavailable");
                anyhow::anyhow!(
                    "{}",
                    if code.len() <= 80 && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                    {
                        code
                    } else {
                        "clips-unavailable"
                    }
                )
            })?;
        let mut data = Vec::new();
        while let Some(c) = response.chunk().await? {
            anyhow::ensure!(data.len() + c.len() <= limit, "clip-response-too-large");
            data.extend_from_slice(&c);
        }
        Ok(data)
    }
    pub(crate) async fn clips_json(
        &self,
        token: &str,
        show: &str,
        method: &str,
        generation: Option<&str>,
        marker: Option<&str>,
        body: Option<serde_json::Value>,
    ) -> Result<serde_json::Value> {
        let mut q = vec![];
        if let Some(g) = generation {
            q.push(("generation", g.into()));
        }
        if let Some(m) = marker {
            q.push(("marker", m.into()));
        }
        Ok(serde_json::from_slice(
            &self
                .clips_bytes(token, show, method, &q, body, 65536)
                .await?,
        )?)
    }
    pub(crate) async fn clips_segment(
        &self,
        token: &str,
        plan: &crate::cloud_clips::Plan,
        segment: &crate::cloud_clips::Segment,
    ) -> Result<Vec<u8>> {
        anyhow::ensure!(
            segment.bytes > 0 && segment.bytes <= 8 * 1024 * 1024,
            "clip-invalid-size"
        );
        self.clips_bytes(
            token,
            &plan.show_id,
            "GET",
            &[
                ("generation", plan.generation.clone()),
                ("marker", plan.marker_id.clone()),
                ("clip", plan.id.clone()),
                ("segment", segment.sequence.to_string()),
            ],
            None,
            segment.bytes as usize,
        )
        .await
    }

    /// Archive requests remain on the pinned account API; redirects cannot forward a bearer.
    #[allow(clippy::too_many_arguments)]
    async fn archive_bytes(
        &self,
        token: &str,
        show: &str,
        generation: Option<&str>,
        method: &str,
        body: Option<serde_json::Value>,
        segment: Option<u64>,
        limit: usize,
    ) -> Result<Vec<u8>> {
        anyhow::ensure!(
            !show.is_empty()
                && show.len() <= 80
                && show
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'),
            "invalid-archive-show"
        );
        let mut url =
            reqwest::Url::parse(&self.endpoint(&format!("/api/cloud/shows/{show}/archive")))?;
        if let Some(g) = generation {
            url.query_pairs_mut().append_pair("generation", g);
        }
        if let Some(s) = segment {
            url.query_pairs_mut().append_pair("segment", &s.to_string());
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let mut request = client
            .request(reqwest::Method::from_bytes(method.as_bytes())?, url)
            .bearer_auth(token)
            .timeout(std::time::Duration::from_secs(12));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("archive-network-unavailable"))?;
        let status = response.status();
        let bound = if status.is_success() { limit } else { 8192 };
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow::anyhow!("archive-network-unavailable"))?
        {
            anyhow::ensure!(
                bytes.len() + chunk.len() <= bound,
                "archive-response-too-large"
            );
            bytes.extend_from_slice(&chunk);
        }
        if !status.is_success() {
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
            let code = value
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("archive-request-refused");
            anyhow::ensure!(
                code.len() <= 80 && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
                "archive-request-refused"
            );
            anyhow::bail!("{code}");
        }
        Ok(bytes)
    }
    pub(crate) async fn archive_json<T: DeserializeOwned>(
        &self,
        token: &str,
        show: &str,
        generation: Option<&str>,
        method: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T> {
        let bytes = self
            .archive_bytes(token, show, generation, method, body, None, 65536)
            .await?;
        serde_json::from_slice(&bytes).context("archive-invalid-response")
    }
    pub(crate) async fn archive_segment(
        &self,
        token: &str,
        show: &str,
        generation: &str,
        sequence: u64,
        expected: u64,
    ) -> Result<Vec<u8>> {
        anyhow::ensure!(
            expected > 0 && expected <= 8 * 1024 * 1024,
            "archive-invalid-size"
        );
        self.archive_bytes(
            token,
            show,
            Some(generation),
            "GET",
            None,
            Some(sequence),
            expected as usize,
        )
        .await
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}/{}", self.base_url, path.trim_start_matches('/'))
    }

    async fn get_bearer_json<T: DeserializeOwned>(
        &self,
        path: &str,
        bearer_token: &str,
    ) -> Result<T> {
        let response = self
            .http
            .get(self.endpoint(path))
            .bearer_auth(bearer_token)
            .send()
            .await
            .with_context(|| format!("Could not reach Videorc API path {path}."))?;

        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            bail!("Sign in to use cloud AI.");
        }

        if !response.status().is_success() {
            let status = response.status();
            let message = read_safe_error_message(response).await;
            bail!("Videorc API request failed ({status}): {message}");
        }

        response
            .json()
            .await
            .with_context(|| format!("Could not read Videorc API response for {path}."))
    }

    /// Exchange an encrypted, state + PKCE-bound desktop authorization code for
    /// a durable Better Auth session token and account identity.
    pub async fn verify_desktop_authorization(
        &self,
        code: &str,
        state: &str,
        verifier: &str,
    ) -> Result<VerifiedSession> {
        // The code and verifier are in the body, which a 307 would carry to
        // whatever host it names: no redirect is followed.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(crate::performance_check::desktop_user_agent())
            .build()
            .context("Could not build the sign-in HTTP client.")?;
        let response = http
            .post(self.endpoint("/api/desktop/session/verify"))
            .timeout(DESKTOP_AUTH_EXCHANGE_TIMEOUT)
            .json(&serde_json::json!({
                "code": code,
                "state": state,
                "verifier": verifier,
            }))
            .send()
            .await
            .context("Could not reach the Videorc sign-in service.")?;

        if !response.status().is_success() {
            bail!(
                "Desktop authorization exchange failed ({}).",
                response.status()
            );
        }

        let body: VerifyResponse = response
            .json()
            .await
            .context("Could not read the sign-in response.")?;

        Ok(VerifiedSession {
            session_token: body.session.token,
            name: body.user.name,
            email: body.user.email,
            image: body.user.image,
        })
    }

    /// Validate the stored Bearer token and fetch the current account identity.
    /// A rotated token is captured from the `set-auth-token` response header (the
    /// bearer plugin emits it when the session token is refreshed) so callers can
    /// persist it and avoid a future 401.
    pub async fn get_session(&self, bearer_token: &str) -> Result<SessionRefresh> {
        let response = self
            .http
            .get(self.endpoint("/api/auth/get-session"))
            .bearer_auth(bearer_token)
            .send()
            .await
            .context("Could not reach the Videorc session service.")?;

        let rotated_token = response
            .headers()
            .get("set-auth-token")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);

        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Ok(SessionRefresh {
                status: SessionStatus::Unauthorized,
                rotated_token,
            });
        }
        if !response.status().is_success() {
            bail!("Session check failed ({}).", response.status());
        }

        // get-session returns the session object, or null once the token is dead.
        let body: Option<GetSessionResponse> = response
            .json()
            .await
            .context("Could not read the session response.")?;

        let status = match body {
            Some(session) => SessionStatus::Active {
                name: session.user.name,
                email: session.user.email,
                image: session.user.image,
            },
            None => SessionStatus::Unauthorized,
        };
        Ok(SessionRefresh {
            status,
            rotated_token,
        })
    }

    /// Fetch safe client-facing AI capability metadata for the signed-in user.
    pub async fn get_ai_capabilities(&self, bearer_token: &str) -> Result<AiCapabilities> {
        let path = "/api/ai/capabilities";
        let response = self
            .http
            .get(self.endpoint(path))
            .bearer_auth(bearer_token)
            .timeout(AI_CAPABILITIES_REQUEST_TIMEOUT)
            .send()
            .await
            .with_context(|| format!("Could not reach Videorc API path {path}."))?;

        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            bail!("Sign in to use cloud AI.");
        }
        if !response.status().is_success() {
            let status = response.status();
            let message = read_safe_error_message(response).await;
            bail!("Videorc API request failed ({status}): {message}");
        }
        response
            .json()
            .await
            .with_context(|| format!("Could not read Videorc API response for {path}."))
    }

    pub(crate) async fn show_marker_request(
        &self,
        bearer: &str,
        show: &str,
        method: &str,
        id: Option<&str>,
        body: Option<serde_json::Value>,
    ) -> Result<serde_json::Value> {
        let path = format!("/api/cloud/shows/{show}/markers");
        let mut request = self
            .http
            .request(
                reqwest::Method::from_bytes(method.as_bytes())?,
                self.endpoint(&path),
            )
            .bearer_auth(bearer);
        if let Some(id) = id {
            request = request.query(&[("id", id)]);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        self.cloud_json(request, &path, CLOUD_REQUEST_TIMEOUT)
            .await
            .map_err(Into::into)
    }

    // --- Videorc Cloud (plan 184, Wire shape: Desktop -> web) -----------------
    // Bearer, `private, no-store`, the `{ error: { code, message } }` envelope.
    // A 409 body carries the live show and a 429 body its `resetAt`; both are
    // read leniently from the top level or from inside `error`.

    async fn cloud_json<T: DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
        path: &str,
        timeout: std::time::Duration,
    ) -> std::result::Result<T, crate::cloud_show::CloudApiError> {
        self.cloud_json_or_body(request, path, timeout)
            .await
            .map_err(|(error, _)| error)
    }

    /// `cloud_json`, with a failure's parsed body beside its error (`Null`
    /// when there was none): one route's refusal carries a list (plan 234,
    /// `PUT …/destinations`).
    async fn cloud_json_or_body<T: DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
        path: &str,
        timeout: std::time::Duration,
    ) -> std::result::Result<T, (crate::cloud_show::CloudApiError, serde_json::Value)> {
        use crate::cloud_show::CloudApiError;
        let response = self.cloud_send(request, path, timeout).await?;
        let status = response.status();
        response.json().await.map_err(|error| {
            (
                CloudApiError::Other {
                    status: status.as_u16(),
                    code: "malformed-response".to_string(),
                    message: format!("Could not read {path}: {error}"),
                },
                serde_json::Value::Null,
            )
        })
    }

    /// A cloud route whose answer is text, not JSON (plan 234: a recording's
    /// playlist). Failures are the same envelope. The text is the caller's
    /// alone: it is never logged here.
    async fn cloud_text(
        &self,
        request: reqwest::RequestBuilder,
        path: &str,
        timeout: std::time::Duration,
    ) -> std::result::Result<String, crate::cloud_show::CloudApiError> {
        use crate::cloud_show::CloudApiError;
        let response = self
            .cloud_send(request, path, timeout)
            .await
            .map_err(|(error, _)| error)?;
        let status = response.status();
        response.text().await.map_err(|error| CloudApiError::Other {
            status: status.as_u16(),
            code: "malformed-response".to_string(),
            message: format!("Could not read {path}: {error}"),
        })
    }

    /// One cloud request: the response of a 2xx, or the failure classified
    /// from the `{ error: { code, message } }` envelope, with its body.
    pub(crate) async fn cloud_send(
        &self,
        request: reqwest::RequestBuilder,
        path: &str,
        timeout: std::time::Duration,
    ) -> std::result::Result<reqwest::Response, (crate::cloud_show::CloudApiError, serde_json::Value)>
    {
        cloud_send_fenced(
            request,
            path,
            timeout,
            crate::cloud_controller::renewal_gate(),
            &crate::cloud_controller::fence_header_for,
        )
        .await
    }

    /// One synchronous Live Co-host tick. Every failure class is mapped to a
    /// `CohostApiError` so the engine can pause/back off with an honest reason.
    pub async fn post_cohost_tick(
        &self,
        bearer_token: &str,
        request: &CohostTickRequest,
    ) -> std::result::Result<CohostTickResponse, CohostApiError> {
        let response = self
            .http
            .post(self.endpoint(COHOST_TICK_PATH))
            .bearer_auth(bearer_token)
            .json(request)
            .timeout(COHOST_TICK_TIMEOUT)
            .send()
            .await
            .map_err(CohostApiError::from_transport)?;

        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|error| {
                CohostApiError::malformed_response(
                    status.as_u16(),
                    format!("Could not read Sidekick's response: {error}"),
                )
            });
        }
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let (code, message) = read_error_code_and_message(response).await;
        Err(classify_cohost_failure(
            status.as_u16(),
            &code,
            message,
            retry_after.as_deref(),
        ))
    }

    /// The stream watchdog's phone push (plan 223 D2): `POST /api/alerts/notify`
    /// with the alert's own words. A refusal is a string for the session log;
    /// nothing here is ever a toast.
    pub async fn post_alert_notify(
        &self,
        bearer_token: &str,
        body: &serde_json::Value,
    ) -> std::result::Result<(), String> {
        let response = self
            .http
            .post(self.endpoint(crate::watchdog::push::ALERTS_NOTIFY_PATH))
            .bearer_auth(bearer_token)
            .json(body)
            .timeout(ALERTS_NOTIFY_TIMEOUT)
            .send()
            .await
            .map_err(|error| format!("could not reach videorc.com: {error}"))?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let (code, _message) = read_error_code_and_message(response).await;
        Err(format!("videorc.com answered {} {code}", status.as_u16()))
    }

    /// The account's alert devices (plan 223 D2): ids and labels, never an
    /// endpoint.
    pub async fn get_alert_devices(
        &self,
        bearer_token: &str,
    ) -> Result<crate::watchdog::push::AlertDevicesView> {
        self.get_bearer_json(crate::watchdog::push::ALERTS_DEVICES_PATH, bearer_token)
            .await
    }

    /// The watchdog's AI chat read (plan 223 B2): the last messages as text,
    /// platform and a per-call author index, never ids or names. Answers the
    /// raw class probabilities; the desktop keeps its own threshold.
    pub async fn post_watchdog_chat(
        &self,
        bearer_token: &str,
        session_client_id: &str,
        messages: Vec<serde_json::Value>,
    ) -> std::result::Result<Vec<(crate::watchdog::chat_signals::ChatClass, f64)>, WatchdogChatError>
    {
        let request = watchdog_chat_request(session_client_id, messages);
        let response = self
            .http
            .post(self.endpoint(WATCHDOG_CHAT_PATH))
            .bearer_auth(bearer_token)
            .json(&request)
            .timeout(WATCHDOG_CHAT_TIMEOUT)
            .send()
            .await
            .map_err(|error| {
                WatchdogChatError::Other(format!("could not reach videorc.com: {error}"))
            })?;
        let status = response.status();
        if !status.is_success() {
            let (code, message) = read_error_code_and_message(response).await;
            return Err(match status.as_u16() {
                // Off for this account or this deploy: stop asking this stream.
                401 | 403 => WatchdogChatError::Refused(format!("{code}: {message}")),
                _ => WatchdogChatError::Other(format!("{} {code}: {message}", status.as_u16())),
            });
        }
        let body: serde_json::Value = response
            .json()
            .await
            .map_err(|error| WatchdogChatError::Other(format!("unreadable answer: {error}")))?;
        let probabilities = &body["problem"]["probabilities"];
        let read = |key: &str| probabilities.get(key).and_then(serde_json::Value::as_f64);
        match (read("audio"), read("video"), read("lag")) {
            (Some(audio), Some(video), Some(lag)) => Ok(vec![
                (crate::watchdog::chat_signals::ChatClass::Audio, audio),
                (crate::watchdog::chat_signals::ChatClass::Video, video),
                (crate::watchdog::chat_signals::ChatClass::Lag, lag),
            ]),
            _ => Err(WatchdogChatError::Other(
                "the answer carried no probabilities".to_string(),
            )),
        }
    }

    /// One spotlight call (plan 060 S3). Same failure mapping as the tick so
    /// the engine's breaker can read the envelope code and the HTTP status;
    /// the lane itself decides what each class means (never a paused engine).
    pub async fn post_cohost_spotlight(
        &self,
        bearer_token: &str,
        request: &CohostSpotlightRequest,
    ) -> std::result::Result<CohostSpotlightResponse, CohostApiError> {
        let response = self
            .http
            .post(self.endpoint(COHOST_SPOTLIGHT_PATH))
            .bearer_auth(bearer_token)
            .json(request)
            .timeout(COHOST_SPOTLIGHT_TIMEOUT)
            .send()
            .await
            .map_err(|error| {
                CohostApiError::from_transport_within(error, COHOST_SPOTLIGHT_TIMEOUT)
            })?;

        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|error| {
                CohostApiError::malformed_response(
                    status.as_u16(),
                    format!("Could not read Sidekick's spotlight response: {error}"),
                )
            });
        }
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let (code, message) = read_error_code_and_message(response).await;
        Err(classify_cohost_failure(
            status.as_u16(),
            &code,
            message,
            retry_after.as_deref(),
        ))
    }

    /// One greet call (plan 192 D4): the AI writes up to six ready greetings
    /// in the persona's voice. Same auth and failure mapping as the
    /// spotlight; the lane decides what each class means (a 403 stops AI
    /// greetings for the session, anything else falls back for the batch).
    pub async fn post_cohost_greet(
        &self,
        bearer_token: &str,
        request: &CohostGreetRequest,
    ) -> std::result::Result<CohostGreetResponse, CohostApiError> {
        let response = self
            .http
            .post(self.endpoint(COHOST_GREET_PATH))
            .bearer_auth(bearer_token)
            .json(request)
            .timeout(COHOST_GREET_TIMEOUT)
            .send()
            .await
            .map_err(|error| CohostApiError::from_transport_within(error, COHOST_GREET_TIMEOUT))?;

        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|error| {
                CohostApiError::malformed_response(
                    status.as_u16(),
                    format!("Could not read Sidekick's greet response: {error}"),
                )
            });
        }
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let (code, message) = read_error_code_and_message(response).await;
        Err(classify_cohost_failure(
            status.as_u16(),
            &code,
            message,
            retry_after.as_deref(),
        ))
    }

    /// One memory pass (plan 225 D10): the people who chatted and what Buddy
    /// should add, rewrite or forget about them, plus the audience summary.
    /// Same auth and failure mapping as the greet; the job decides what each
    /// class means (a 403 or a 429 keeps the pass queued for later, anything
    /// else retries sooner).
    #[cfg_attr(test, allow(dead_code))]
    pub async fn post_cohost_memory(
        &self,
        bearer_token: &str,
        request: &CohostMemoryRequest,
    ) -> std::result::Result<CohostMemoryResponse, CohostApiError> {
        let response = self
            .http
            .post(self.endpoint(COHOST_MEMORY_PATH))
            .bearer_auth(bearer_token)
            .json(request)
            .timeout(COHOST_MEMORY_TIMEOUT)
            .send()
            .await
            .map_err(|error| CohostApiError::from_transport_within(error, COHOST_MEMORY_TIMEOUT))?;

        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|error| {
                CohostApiError::malformed_response(
                    status.as_u16(),
                    format!("Could not read Sidekick's memory response: {error}"),
                )
            });
        }
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let (code, message) = read_error_code_and_message(response).await;
        Err(classify_cohost_failure(
            status.as_u16(),
            &code,
            message,
            retry_after.as_deref(),
        ))
    }

    /// One Buddy command parse (plan 140 S8). Same auth, client version and
    /// failure mapping as the spotlight; a request out of the route's shape
    /// is refused here, before anything is sent.
    pub async fn post_cohost_command(
        &self,
        bearer_token: &str,
        request: &CohostCommandRequest,
    ) -> std::result::Result<CohostCommandResponse, CohostApiError> {
        self.post_cohost_command_within(bearer_token, request, COHOST_COMMAND_TIMEOUT)
            .await
    }

    async fn post_cohost_command_within(
        &self,
        bearer_token: &str,
        request: &CohostCommandRequest,
        timeout: std::time::Duration,
    ) -> std::result::Result<CohostCommandResponse, CohostApiError> {
        if let Err(problem) = request.validate() {
            return Err(CohostApiError {
                kind: CohostApiErrorKind::InvalidRequest,
                detail: CohostErrorDetail::new(
                    "invalid-request",
                    format!("Sidekick did not send the command: {problem}."),
                    None,
                ),
            });
        }
        let response = self
            .http
            .post(self.endpoint(COHOST_COMMAND_PATH))
            .bearer_auth(bearer_token)
            .json(request)
            .timeout(timeout)
            .send()
            .await
            .map_err(|error| CohostApiError::from_transport_within(error, timeout))?;

        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|error| {
                if error.is_timeout() {
                    return CohostApiError::from_transport_within(error, timeout);
                }
                CohostApiError::malformed_response(
                    status.as_u16(),
                    format!("Could not read Sidekick's command response: {error}"),
                )
            });
        }
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let (code, message) = read_error_code_and_message(response).await;
        Err(classify_cohost_failure(
            status.as_u16(),
            &code,
            message,
            retry_after.as_deref(),
        ))
    }

    /// Plan 209 S19: one planner call (contract part F). Bearer JSON of at
    /// most 128 KB, a 3.5 s timeout, and the tick's failure mapping (code
    /// first, then status). The caller checks every returned call against
    /// the catalog and Buddy's subset; nothing here trusts the answer.
    pub async fn post_buddy_act(
        &self,
        bearer_token: &str,
        request: &crate::buddy_act::PlannerRequest,
    ) -> std::result::Result<crate::buddy_act::PlannerResponse, CohostApiError> {
        let body = request.body().map_err(|problem| CohostApiError {
            kind: CohostApiErrorKind::InvalidRequest,
            detail: CohostErrorDetail::new(
                "invalid-request",
                format!("Sidekick did not send the request: {problem}."),
                None,
            ),
        })?;
        let response = self
            .http
            .post(self.endpoint(BUDDY_ACT_PATH))
            .bearer_auth(bearer_token)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .timeout(BUDDY_ACT_TIMEOUT)
            .send()
            .await
            .map_err(|error| CohostApiError::from_transport_within(error, BUDDY_ACT_TIMEOUT))?;
        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|error| {
                if error.is_timeout() {
                    return CohostApiError::from_transport_within(error, BUDDY_ACT_TIMEOUT);
                }
                CohostApiError::malformed_response(
                    status.as_u16(),
                    format!("Could not read Sidekick's planner response: {error}"),
                )
            });
        }
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let (code, message) = read_error_code_and_message(response).await;
        Err(classify_cohost_failure(
            status.as_u16(),
            &code,
            message,
            retry_after.as_deref(),
        ))
    }

    /// One Buddy look call (plan 169 D4, D5): a whole set, or one state
    /// redone from the draft's idle. Bearer JSON, a 190 s timeout, a 40 MB cap
    /// on the body read before it is parsed, and the tick's failure mapping
    /// (code first, then status; `Retry-After` kept for the quota hint).
    pub async fn post_cohost_avatar_set(
        &self,
        bearer_token: &str,
        request: &CohostAvatarSetRequest,
    ) -> std::result::Result<CohostAvatarSetResponse, CohostApiError> {
        self.post_cohost_pet_json(
            COHOST_AVATAR_SET_PATH,
            bearer_token,
            request,
            COHOST_AVATAR_SET_TIMEOUT,
            COHOST_AVATAR_SET_MAX_RESPONSE_BYTES,
        )
        .await
    }

    // --- Buddy library (plan 170 D5 to D8) ---

    /// `GET /api/buddy/avatars`: the account's avatars and its choice.
    pub async fn get_buddy_library(
        &self,
        bearer_token: &str,
    ) -> std::result::Result<BuddyLibraryWebList, CohostApiError> {
        self.send_cohost_json::<(), _>(
            reqwest::Method::GET,
            BUDDY_LIBRARY_AVATARS_PATH,
            bearer_token,
            None,
            BUDDY_LIBRARY_SHORT_TIMEOUT,
            BUDDY_LIBRARY_SMALL_RESPONSE_MAX_BYTES,
        )
        .await
    }

    /// `POST /api/buddy/avatars`: make a whole avatar and save it to the library.
    pub async fn post_buddy_avatar(
        &self,
        bearer_token: &str,
        request: &BuddyLibraryWebCreateRequest,
    ) -> std::result::Result<BuddyLibraryWebCreateResponse, CohostApiError> {
        self.send_cohost_json(
            reqwest::Method::POST,
            BUDDY_LIBRARY_AVATARS_PATH,
            bearer_token,
            Some(request),
            BUDDY_LIBRARY_GENERATE_TIMEOUT,
            COHOST_AVATAR_SET_MAX_RESPONSE_BYTES,
        )
        .await
    }

    /// `GET /api/buddy/avatars/:id`.
    pub async fn get_buddy_avatar(
        &self,
        bearer_token: &str,
        avatar_id: &str,
    ) -> std::result::Result<BuddyLibraryWebAvatarResponse, CohostApiError> {
        self.send_cohost_json::<(), _>(
            reqwest::Method::GET,
            &buddy_avatar_path(avatar_id)?,
            bearer_token,
            None,
            BUDDY_LIBRARY_SHORT_TIMEOUT,
            BUDDY_LIBRARY_SMALL_RESPONSE_MAX_BYTES,
        )
        .await
    }

    /// `PATCH /api/buddy/avatars/:id`.
    pub async fn patch_buddy_avatar(
        &self,
        bearer_token: &str,
        avatar_id: &str,
        patch: &BuddyLibraryWebPatch,
    ) -> std::result::Result<BuddyLibraryWebAvatarResponse, CohostApiError> {
        self.send_cohost_json(
            reqwest::Method::PATCH,
            &buddy_avatar_path(avatar_id)?,
            bearer_token,
            Some(patch),
            BUDDY_LIBRARY_SHORT_TIMEOUT,
            BUDDY_LIBRARY_SMALL_RESPONSE_MAX_BYTES,
        )
        .await
    }

    /// `DELETE /api/buddy/avatars/:id`.
    pub async fn delete_buddy_avatar(
        &self,
        bearer_token: &str,
        avatar_id: &str,
    ) -> std::result::Result<BuddyLibraryWebDeleted, CohostApiError> {
        self.send_cohost_json::<(), _>(
            reqwest::Method::DELETE,
            &buddy_avatar_path(avatar_id)?,
            bearer_token,
            None,
            BUDDY_LIBRARY_SHORT_TIMEOUT,
            BUDDY_LIBRARY_SMALL_RESPONSE_MAX_BYTES,
        )
        .await
    }

    /// `POST /api/buddy/avatars/:id/redo`: talk, laugh or think again from the
    /// stored idle (one image of the daily allowance).
    pub async fn post_buddy_avatar_redo(
        &self,
        bearer_token: &str,
        avatar_id: &str,
        state: crate::cohost::CohostAvatarState,
    ) -> std::result::Result<BuddyLibraryWebRedoResponse, CohostApiError> {
        let path = format!("{}/redo", buddy_avatar_path(avatar_id)?);
        self.send_cohost_json(
            reqwest::Method::POST,
            &path,
            bearer_token,
            Some(&BuddyLibraryWebRedoRequest { state }),
            BUDDY_LIBRARY_GENERATE_TIMEOUT,
            COHOST_AVATAR_SET_MAX_RESPONSE_BYTES,
        )
        .await
    }

    /// `PUT /api/buddy/profile`: a user avatar id, `official:<slug>` or None.
    pub async fn put_buddy_profile(
        &self,
        bearer_token: &str,
        active_avatar_id: Option<&str>,
    ) -> std::result::Result<BuddyLibraryWebProfile, CohostApiError> {
        self.send_cohost_json(
            reqwest::Method::PUT,
            BUDDY_LIBRARY_PROFILE_PATH,
            bearer_token,
            Some(&serde_json::json!({ "activeAvatarId": active_avatar_id })),
            BUDDY_LIBRARY_SHORT_TIMEOUT,
            BUDDY_LIBRARY_SMALL_RESPONSE_MAX_BYTES,
        )
        .await
    }

    /// One pose's PNG: `GET /api/buddy/avatars/:id/:state` answers a 302 to a
    /// short-lived signed URL, which the client follows (reqwest drops the
    /// bearer when the redirect leaves the API host). Only a pose path the
    /// web gave is ever requested.
    pub async fn get_buddy_pose(
        &self,
        bearer_token: &str,
        pose_path: &str,
    ) -> std::result::Result<Vec<u8>, CohostApiError> {
        if !buddy_pose_path_ok(pose_path) {
            return Err(CohostApiError::malformed_response(
                200,
                "The library gave a picture address this app does not read.",
            ));
        }
        let timeout = BUDDY_LIBRARY_POSE_TIMEOUT;
        let response = self
            .http
            .get(self.endpoint(pose_path))
            .bearer_auth(bearer_token)
            .timeout(timeout)
            .send()
            .await
            .map_err(|error| CohostApiError::from_transport_within(error, timeout))?;
        let status = response.status();
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            let (code, message) = read_error_code_and_message(response).await;
            return Err(classify_cohost_failure(
                status.as_u16(),
                &code,
                message,
                retry_after.as_deref(),
            ));
        }
        read_capped_body(response, status, timeout, BUDDY_LIBRARY_POSE_MAX_BYTES).await
    }

    // --- Buddy alive packs (plan 172 D4, D7 to D10) ---

    /// `POST /api/buddy/avatars/:id/alive`: one presigned PUT per pack file.
    pub async fn post_buddy_alive(
        &self,
        bearer_token: &str,
        avatar_id: &str,
        request: &BuddyAliveUploadRequest,
    ) -> std::result::Result<BuddyUploadPlan, CohostApiError> {
        let path = format!("{}/alive", buddy_avatar_path(avatar_id)?);
        self.send_cohost_json(
            reqwest::Method::POST,
            &path,
            bearer_token,
            Some(request),
            BUDDY_LIBRARY_SHORT_TIMEOUT,
            BUDDY_LIBRARY_SMALL_RESPONSE_MAX_BYTES,
        )
        .await
    }

    /// `POST /api/buddy/avatars/:id/alive/commit`: the web checks what was
    /// uploaded and the avatar comes back with `alive` filled.
    pub async fn post_buddy_alive_commit(
        &self,
        bearer_token: &str,
        avatar_id: &str,
        upload_id: &str,
    ) -> std::result::Result<BuddyLibraryWebAvatarResponse, CohostApiError> {
        let path = format!("{}/alive/commit", buddy_avatar_path(avatar_id)?);
        self.send_cohost_json(
            reqwest::Method::POST,
            &path,
            bearer_token,
            Some(&BuddyUploadCommit {
                upload_id: upload_id.to_string(),
            }),
            BUDDY_ALIVE_COMMIT_TIMEOUT,
            BUDDY_LIBRARY_SMALL_RESPONSE_MAX_BYTES,
        )
        .await
    }

    /// `DELETE /api/buddy/avatars/:id/alive`: the avatar comes back with
    /// `alive: null`.
    pub async fn delete_buddy_alive(
        &self,
        bearer_token: &str,
        avatar_id: &str,
    ) -> std::result::Result<BuddyLibraryWebAvatarResponse, CohostApiError> {
        let path = format!("{}/alive", buddy_avatar_path(avatar_id)?);
        self.send_cohost_json::<(), _>(
            reqwest::Method::DELETE,
            &path,
            bearer_token,
            None,
            BUDDY_LIBRARY_SHORT_TIMEOUT,
            BUDDY_LIBRARY_SMALL_RESPONSE_MAX_BYTES,
        )
        .await
    }

    /// `POST /api/buddy/avatars/import`: one presigned PUT per pose.
    pub async fn post_buddy_import(
        &self,
        bearer_token: &str,
        request: &BuddyImportRequest,
    ) -> std::result::Result<BuddyUploadPlan, CohostApiError> {
        self.send_cohost_json(
            reqwest::Method::POST,
            &format!("{BUDDY_LIBRARY_AVATARS_PATH}/import"),
            bearer_token,
            Some(request),
            BUDDY_LIBRARY_SHORT_TIMEOUT,
            BUDDY_LIBRARY_SMALL_RESPONSE_MAX_BYTES,
        )
        .await
    }

    /// `POST /api/buddy/avatars/import/commit`: the imported Buddy.
    pub async fn post_buddy_import_commit(
        &self,
        bearer_token: &str,
        upload_id: &str,
    ) -> std::result::Result<BuddyLibraryWebAvatarResponse, CohostApiError> {
        self.send_cohost_json(
            reqwest::Method::POST,
            &format!("{BUDDY_LIBRARY_AVATARS_PATH}/import/commit"),
            bearer_token,
            Some(&BuddyUploadCommit {
                upload_id: upload_id.to_string(),
            }),
            BUDDY_ALIVE_COMMIT_TIMEOUT,
            BUDDY_LIBRARY_SMALL_RESPONSE_MAX_BYTES,
        )
        .await
    }

    /// PUT one file straight to storage at a presigned URL: never the bearer,
    /// only the headers the web signed (never a credential or a host).
    pub async fn put_presigned(
        &self,
        target: &BuddyUploadTarget,
        bytes: Vec<u8>,
    ) -> std::result::Result<(), CohostApiError> {
        if !target.method.eq_ignore_ascii_case("PUT") || !presigned_url_ok(&target.url) {
            return Err(CohostApiError::malformed_response(
                200,
                "The library gave an upload address this app does not use.",
            ));
        }
        let timeout = BUDDY_ALIVE_TRANSFER_TIMEOUT;
        let mut builder = self.http.put(&target.url).timeout(timeout).body(bytes);
        for (name, value) in &target.headers {
            let lower = name.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "authorization" | "cookie" | "host" | "content-length" | "proxy-authorization"
            ) {
                continue;
            }
            builder = builder.header(name.as_str(), value.as_str());
        }
        let response = builder
            .send()
            .await
            .map_err(|error| CohostApiError::from_transport_within(error, timeout))?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        Err(classify_cohost_failure(
            status.as_u16(),
            "buddy-upload-failed",
            format!("The upload was refused ({status})."),
            None,
        ))
    }

    /// One alive pack file, at most `max_bytes`: an official pack's static
    /// file (no bearer, `/buddy/official/...`) or an account Buddy's
    /// (`/api/buddy/avatars/<id>/alive/<name>` with the bearer, a 302 to a
    /// signed URL that reqwest follows without it). The caller checks the
    /// size and SHA-256.
    pub async fn get_buddy_alive_file(
        &self,
        path: &str,
        bearer_token: Option<&str>,
        max_bytes: u64,
    ) -> std::result::Result<Vec<u8>, CohostApiError> {
        let official = path.starts_with(BUDDY_OFFICIAL_ALIVE_PREFIX) && buddy_static_path_ok(path);
        let account = bearer_token.is_some() && buddy_pose_path_ok(path);
        if !(official && bearer_token.is_none()) && !account {
            return Err(CohostApiError::malformed_response(
                200,
                "The library gave a pack address this app does not read.",
            ));
        }
        let timeout = BUDDY_ALIVE_TRANSFER_TIMEOUT;
        let mut builder = self.http.get(self.endpoint(path)).timeout(timeout);
        if let Some(token) = bearer_token {
            builder = builder.bearer_auth(token);
        }
        let response = builder
            .send()
            .await
            .map_err(|error| CohostApiError::from_transport_within(error, timeout))?;
        let status = response.status();
        if !status.is_success() {
            let (code, message) = read_error_code_and_message(response).await;
            return Err(classify_cohost_failure(
                status.as_u16(),
                &code,
                message,
                None,
            ));
        }
        read_capped_body(
            response,
            status,
            timeout,
            usize::try_from(max_bytes).unwrap_or(usize::MAX),
        )
        .await
    }

    // --- end Buddy alive packs (plan 172) ---

    /// One JSON call to a co-host or Buddy library route: the bearer, the
    /// timeout, a response cap, and the `{ error: { code, message } }`
    /// envelope classified like every co-host failure.
    async fn send_cohost_json<Req: Serialize + ?Sized, Resp: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        bearer_token: &str,
        request: Option<&Req>,
        timeout: std::time::Duration,
        max_bytes: usize,
    ) -> std::result::Result<Resp, CohostApiError> {
        let mut builder = self
            .http
            .request(method, self.endpoint(path))
            .bearer_auth(bearer_token)
            .timeout(timeout);
        if let Some(request) = request {
            builder = builder.json(request);
        }
        let response = builder
            .send()
            .await
            .map_err(|error| CohostApiError::from_transport_within(error, timeout))?;
        let status = response.status();
        if status.is_success() {
            let body = read_capped_body(response, status, timeout, max_bytes).await?;
            return serde_json::from_slice(&body).map_err(|error| {
                CohostApiError::malformed_response(
                    status.as_u16(),
                    format!("Could not read the response: {error}"),
                )
            });
        }
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let (code, message) = read_error_code_and_message(response).await;
        Err(classify_cohost_failure(
            status.as_u16(),
            &code,
            message,
            retry_after.as_deref(),
        ))
    }

    // --- end Buddy library (plan 170) ---

    // --- Buddy pets (plan 168, Phase F) ---

    /// Open a pet build session (`POST /api/ai/cohost/pet/builds`).
    pub async fn post_cohost_pet_build(
        &self,
        bearer_token: &str,
    ) -> std::result::Result<CohostPetBuildSession, CohostApiError> {
        self.post_cohost_pet_json(
            COHOST_PET_BUILDS_PATH,
            bearer_token,
            &serde_json::json!({}),
            COHOST_PET_BUILDS_TIMEOUT,
            COHOST_PET_SMALL_RESPONSE_MAX_BYTES,
        )
        .await
    }

    /// Read the reference's identity notes (`POST /api/ai/cohost/pet/identity`).
    pub async fn post_cohost_pet_identity(
        &self,
        bearer_token: &str,
        request: &CohostPetIdentityRequest,
    ) -> std::result::Result<CohostPetIdentityResponse, CohostApiError> {
        self.post_cohost_pet_json(
            COHOST_PET_IDENTITY_PATH,
            bearer_token,
            request,
            COHOST_PET_IDENTITY_TIMEOUT,
            COHOST_PET_SMALL_RESPONSE_MAX_BYTES,
        )
        .await
    }

    /// Generate one sheet (`POST /api/ai/cohost/pet/sheet`).
    pub async fn post_cohost_pet_sheet(
        &self,
        bearer_token: &str,
        request: &CohostPetSheetRequest,
    ) -> std::result::Result<CohostPetSheetResponse, CohostApiError> {
        self.post_cohost_pet_json(
            COHOST_PET_SHEET_PATH,
            bearer_token,
            request,
            COHOST_PET_SHEET_TIMEOUT,
            COHOST_PET_SHEET_MAX_RESPONSE_BYTES,
        )
        .await
    }

    /// One bearer JSON call to a Buddy route (the pet routes and the look's
    /// set route): the route's own timeout, the body capped before it is
    /// parsed, and the tick's failure mapping (code first, then status;
    /// `Retry-After` kept).
    async fn post_cohost_pet_json<Req: Serialize + ?Sized, Resp: DeserializeOwned>(
        &self,
        path: &str,
        bearer_token: &str,
        request: &Req,
        timeout: std::time::Duration,
        max_bytes: usize,
    ) -> std::result::Result<Resp, CohostApiError> {
        self.send_cohost_json(
            reqwest::Method::POST,
            path,
            bearer_token,
            Some(request),
            timeout,
            max_bytes,
        )
        .await
    }

    /// A client for a local fake web (tests only).
    #[cfg(test)]
    pub(crate) fn for_base_url(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            http: reqwest::Client::new(),
        }
    }

    // --- end Buddy pets (plan 168, Phase F) ---

    /// Fetch safe client-facing AI quota metadata for the signed-in user.
    pub async fn get_ai_quota(&self, bearer_token: &str) -> Result<AiQuotaStatus> {
        self.get_bearer_json("/api/ai/quota", bearer_token).await
    }

    /// Transcribe one live-caption chunk (16kHz mono WAV, ~3s). Errors are
    /// split into terminal (premium required, quota exhausted, signed out,
    /// captions disabled — stop the session) and transient (retry/skip).
    pub async fn transcribe_caption_chunk(
        &self,
        bearer_token: &str,
        session_client_id: &str,
        wav: Vec<u8>,
        language: Option<&str>,
        purpose: CaptionChunkPurpose,
    ) -> std::result::Result<CaptionChunkResponse, CaptionChunkFailure> {
        let file_part = multipart::Part::bytes(wav)
            .file_name("videorc-caption-chunk.wav")
            .mime_str("audio/wav")
            .map_err(|error| CaptionChunkFailure::Transient {
                status: None,
                code: None,
                message: format!("Could not build the caption upload: {error}"),
            })?;
        let mut form = multipart::Form::new()
            .text("sessionClientId", session_client_id.to_string())
            .text("purpose", purpose.as_str())
            .part("audio", file_part);
        if let Some(language) = language {
            form = form.text("language", language.to_string());
        }

        let response = self
            .http
            .post(self.endpoint("/api/ai/captions/chunks"))
            .bearer_auth(bearer_token)
            .multipart(form)
            // A hung upload must become a retryable failure, not a stalled
            // caption loop (R0) — chunks are ~3s of audio, 10s is generous.
            .timeout(CAPTION_CHUNK_UPLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|error| CaptionChunkFailure::Transient {
                status: None,
                code: None,
                message: format!("Could not reach the caption service: {error}"),
            })?;

        let status = response.status();
        if status.is_success() {
            return response
                .json()
                .await
                .map_err(|error| CaptionChunkFailure::Transient {
                    status: None,
                    code: None,
                    message: format!("Could not read the caption response: {error}"),
                });
        }

        let (code, message) = read_error_code_and_message(response).await;
        let failure = classify_caption_failure(status.as_u16(), code, message);
        Err(failure)
    }

    /// Mint a single-use gateway streaming-transcription client secret plus
    /// a metered lease (plan 175). The body names the transcription dialect:
    /// a web deploy that only knows the retired voice dialect answers 503,
    /// which falls back to chunked like any unavailable stream. `Terminal`
    /// failures end the caption session (auth/premium/quota); `Transient`
    /// ones mean "fall back to chunked transcription".
    pub async fn mint_caption_realtime_token(
        &self,
        bearer_token: &str,
        session_client_id: &str,
        language: Option<&str>,
    ) -> std::result::Result<CaptionRealtimeToken, CaptionChunkFailure> {
        let mut body = serde_json::json!({
            "sessionClientId": session_client_id,
            "transport": CAPTION_STREAMING_TRANSPORT,
        });
        if let Some(language) = language {
            body["language"] = serde_json::Value::String(language.to_string());
        }
        let response = self
            .http
            .post(self.endpoint("/api/ai/captions/realtime-token"))
            .bearer_auth(bearer_token)
            .json(&body)
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .map_err(|error| CaptionChunkFailure::Transient {
                status: None,
                code: None,
                message: format!("Could not reach the caption service: {error}"),
            })?;

        let status = response.status();
        if status.is_success() {
            return response
                .json()
                .await
                .map_err(|error| CaptionChunkFailure::Transient {
                    status: None,
                    code: None,
                    message: format!("Could not read the streaming token: {error}"),
                });
        }
        let (code, message) = read_error_code_and_message(response).await;
        Err(classify_caption_failure(status.as_u16(), code, message))
    }

    /// Exchange the stored account session for a Windows pilot update token.
    /// `Ok(None)` when the web declines (signed out or pilot closed).
    pub async fn mint_windows_pilot_update_token(
        &self,
        bearer_token: &str,
    ) -> Result<Option<WindowsPilotUpdateToken>> {
        let response = self
            .http
            .post(self.endpoint(WINDOWS_PILOT_UPDATE_TOKEN_PATH))
            .bearer_auth(bearer_token)
            .timeout(WINDOWS_PILOT_UPDATE_TOKEN_TIMEOUT)
            .send()
            .await
            .context("Could not reach the Videorc update service.")?;
        let status = response.status();
        if windows_pilot_update_token_refused(status.as_u16()) {
            return Ok(None);
        }
        if !status.is_success() {
            bail!("Windows pilot update token request failed ({status}).");
        }
        let token: WindowsPilotUpdateToken = response
            .json()
            .await
            .context("Could not read the Windows pilot update token.")?;
        if !valid_windows_pilot_update_token(&token.token) {
            bail!("The Windows pilot update token was malformed.");
        }
        Ok(Some(token))
    }

    /// Settle one streaming lease with the audio the provider consumed
    /// (plan 175 D2). The server reserved the whole lease at mint and refunds
    /// the unused part; a lease never settled stays fully counted, so this is
    /// best-effort and accounting failures never interrupt captions.
    pub async fn settle_caption_lease(
        &self,
        bearer_token: &str,
        session_client_id: &str,
        lease_id: &str,
        duration_seconds: f64,
    ) -> Result<()> {
        let response = self
            .http
            .post(self.endpoint("/api/ai/captions/usage"))
            .bearer_auth(bearer_token)
            .json(&caption_lease_settlement_body(
                session_client_id,
                lease_id,
                duration_seconds,
            ))
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .context("Could not reach the caption usage service.")?;
        if !response.status().is_success() {
            bail!("Caption lease settlement failed ({}).", response.status());
        }
        Ok(())
    }

    // --- Clean cut (plan 119; docs/clean-cut-contract.md) --------------------

    /// One verbatim, word-timed transcript chunk (contract part A). The WAV
    /// is canonical PCM s16le mono 16 kHz, at most 120 s and 4 000 000 bytes.
    /// Every failure keeps the server's `error.code`, so the job can tell a
    /// used-up allowance from a network blip.
    pub async fn transcribe_transcript_chunk(
        &self,
        bearer_token: &str,
        request: TranscriptChunkRequest,
    ) -> std::result::Result<TranscriptChunkResponse, AiApiFailure> {
        let file_part = multipart::Part::bytes(request.wav)
            .file_name(format!("clean-cut-chunk-{}.wav", request.chunk_index))
            .mime_str("audio/wav")
            .map_err(|error| AiApiFailure::Transport {
                message: format!("Could not build the transcript chunk upload: {error}"),
            })?;
        let mut form = multipart::Form::new()
            .text("sessionClientId", request.session_client_id)
            .text("chunkIndex", request.chunk_index.to_string())
            .text("chunkStartMs", request.chunk_start_ms.to_string())
            .part("audio", file_part);
        if let Some(language) = request.language {
            form = form.text("language", language);
        }

        let response = self
            .http
            .post(self.endpoint(TRANSCRIPT_CHUNKS_PATH))
            .bearer_auth(bearer_token)
            .multipart(form)
            .timeout(TRANSCRIPT_CHUNK_UPLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|error| AiApiFailure::Transport {
                message: format!("Could not reach the transcription service: {error}"),
            })?;
        let status = response.status();
        if status.is_success() {
            return response
                .json::<TranscriptChunkResponse>()
                .await
                .map_err(|error| AiApiFailure::Transport {
                    message: format!("Could not read the transcript chunk response: {error}"),
                });
        }
        let (code, message) = read_error_code_and_message(response).await;
        Err(AiApiFailure::Http {
            status: status.as_u16(),
            code,
            message,
        })
    }

    /// `POST /api/ai/jobs` keeping the error envelope's code. The publish
    /// path's `create_ai_job` flattens the code into a message and stays as
    /// it is.
    pub async fn create_ai_job_checked(
        &self,
        bearer_token: &str,
        body: &serde_json::Value,
    ) -> std::result::Result<AiJobPollSnapshot, AiApiFailure> {
        let response = self
            .http
            .post(self.endpoint("/api/ai/jobs"))
            .bearer_auth(bearer_token)
            .json(body)
            .timeout(AI_JOB_REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|error| AiApiFailure::Transport {
                message: format!("Could not reach the Videorc AI job service: {error}"),
            })?;
        read_ai_job_poll_response(response).await
    }

    /// `GET /api/ai/jobs/{id}` as a lenient snapshot: only the fields the
    /// Clean cut poller reads, every one of them defaulted.
    pub async fn get_ai_job_checked(
        &self,
        bearer_token: &str,
        job_id: &str,
    ) -> std::result::Result<AiJobPollSnapshot, AiApiFailure> {
        let response = self
            .http
            .get(self.endpoint(&format!("/api/ai/jobs/{job_id}")))
            .bearer_auth(bearer_token)
            .timeout(AI_JOB_REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|error| AiApiFailure::Transport {
                message: format!("Could not reach the Videorc AI job service: {error}"),
            })?;
        read_ai_job_poll_response(response).await
    }
}

const TRANSCRIPT_CHUNKS_PATH: &str = "/api/ai/transcripts/chunks";
// A 120 s chunk is under 4 MB; a provider call sits behind the upload.
const TRANSCRIPT_CHUNK_UPLOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);
const AI_JOB_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

async fn read_ai_job_poll_response(
    response: reqwest::Response,
) -> std::result::Result<AiJobPollSnapshot, AiApiFailure> {
    let status = response.status();
    if status.is_success() {
        let envelope: AiJobPollEnvelope =
            response
                .json()
                .await
                .map_err(|error| AiApiFailure::Transport {
                    message: format!("Could not read the Videorc AI job response: {error}"),
                })?;
        return Ok(envelope.job);
    }
    let (code, message) = read_error_code_and_message(response).await;
    Err(AiApiFailure::Http {
        status: status.as_u16(),
        code,
        message,
    })
}

/// A failed `/api/ai/*` call with the envelope's code kept whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiApiFailure {
    /// The server answered with `{ error: { code, message } }` (or a body that
    /// was not the envelope: then `code` is `unknown`).
    Http {
        status: u16,
        code: String,
        message: String,
    },
    /// No usable answer: network, timeout, or an unreadable body.
    Transport { message: String },
}

impl AiApiFailure {
    /// Worth another attempt after a pause: the network, a timeout or a
    /// server-side failure. Quota, auth, consent and validation answers are
    /// final until something changes.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Transport { .. } => true,
            Self::Http { status, .. } => *status >= 500 || *status == 408,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Http { message, .. } | Self::Transport { message } => message.as_str(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TranscriptChunkRequest {
    pub session_client_id: String,
    pub chunk_index: u32,
    pub chunk_start_ms: u64,
    pub language: Option<String>,
    pub wav: Vec<u8>,
}

/// One word of a transcript chunk, timed relative to the chunk start. Times
/// are read as numbers (the contract says integers; a provider rounding slip
/// must not fail a whole chunk).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptChunkWord {
    pub text: String,
    pub start_ms: f64,
    pub end_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filler: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptChunkResponse {
    #[serde(default)]
    pub chunk_index: u32,
    #[serde(default)]
    pub chunk_seconds: f64,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub words: Vec<TranscriptChunkWord>,
    #[serde(default)]
    pub remaining_seconds: Option<u64>,
    #[serde(default)]
    pub monthly_seconds_limit: Option<u64>,
}

/// The owner job snapshot as the Clean cut poller reads it (contract part C).
/// Publish-pack fields are ignored; nothing here is required.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiJobPollSnapshot {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub workflow_kind: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub artifacts: Option<AiJobPollArtifacts>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiJobPollArtifacts {
    /// `artifacts.cleanCut`: present only once the job is completed.
    #[serde(default)]
    pub clean_cut: Option<serde_json::Value>,
    /// `artifacts.cleanCutProgress`: present while the job runs.
    #[serde(default)]
    pub clean_cut_progress: Option<AiJobCleanCutProgress>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AiJobCleanCutProgress {
    #[serde(default)]
    pub windows: AiJobCleanCutWindows,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AiJobCleanCutWindows {
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub completed: u32,
}

#[derive(Deserialize)]
struct AiJobPollEnvelope {
    job: AiJobPollSnapshot,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptionChunkResponse {
    pub text: String,
    pub chunk_seconds: u64,
    pub remaining_seconds: u64,
    #[allow(dead_code)]
    pub monthly_seconds_limit: u64,
    #[serde(default)]
    #[allow(dead_code)]
    pub latency_ms: Option<u64>,
    #[allow(dead_code)]
    pub model: String,
    /// Word timing within this chunk (empty on older web deploys).
    #[serde(default)]
    pub segments: Vec<crate::captions::CaptionSegment>,
}

/// The only streaming dialect this desktop speaks (plan 175): the gateway's
/// transcription-only WebSocket envelope. Sent in the mint body and expected
/// back in the token.
pub const CAPTION_STREAMING_TRANSPORT: &str = "transcription";

/// A minted streaming-transcription session. Deserialize-only: every optional
/// field tolerates absence and `null`, and nothing here reaches the renderer.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptionRealtimeToken {
    pub token: String,
    pub url: String,
    pub model: String,
    #[serde(default)]
    pub remaining_seconds: Option<u64>,
    /// `transcription` for the streaming envelope. Absent means a web deploy
    /// that still mints the retired voice-model socket.
    #[serde(default)]
    pub transport: Option<String>,
    /// WebSocket subprotocols, auth included, in the server's order.
    #[serde(default)]
    pub subprotocols: Vec<String>,
    #[serde(default)]
    pub input_audio_format: Option<CaptionInputAudioFormat>,
    /// Opaque provider tuning + gateway attribution, echoed into the start
    /// frame unchanged: the server owns model options.
    #[serde(default)]
    pub provider_options: Option<serde_json::Value>,
    #[serde(default)]
    pub lease_id: Option<String>,
    #[serde(default)]
    pub lease_seconds: Option<u64>,
}

impl CaptionRealtimeToken {
    pub fn speaks_streaming_transcription(&self) -> bool {
        self.transport.as_deref() == Some(CAPTION_STREAMING_TRANSPORT)
    }

    /// PCM s16le mono rate the provider expects; 16 kHz when unspecified.
    pub fn input_rate(&self) -> u32 {
        self.input_audio_format
            .as_ref()
            .and_then(|format| format.rate)
            .unwrap_or(16_000)
    }

    /// The only encoding the desktop sends is raw PCM (`audio/pcm`).
    pub fn input_is_pcm(&self) -> bool {
        self.input_audio_format
            .as_ref()
            .is_none_or(|format| format.kind == "audio/pcm")
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptionInputAudioFormat {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub rate: Option<u32>,
}

/// Settlement body: whole seconds, rounded up, never negative or non-finite.
pub(crate) fn caption_lease_settlement_body(
    session_client_id: &str,
    lease_id: &str,
    duration_seconds: f64,
) -> serde_json::Value {
    let seconds = if duration_seconds.is_finite() {
        duration_seconds.max(0.0).ceil()
    } else {
        0.0
    };
    serde_json::json!({
        "sessionClientId": session_client_id,
        "leaseId": lease_id,
        "durationSeconds": seconds as u64,
    })
}

/// Which allowance one transcription chunk is metered against (plan 068 D5).
/// `Captions` wins while captions present: one upload, one charge. `Listen`
/// is Buddy's own bucket and an old chunk route ignores the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionChunkPurpose {
    Captions,
    Listen,
}

impl CaptionChunkPurpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Captions => "captions",
            Self::Listen => "listen",
        }
    }
}

/// Terminal codes that end only Buddy's listen intent (plan 068 D5): the
/// listen allowance is separate from captions, so a presenting caption
/// session keeps going when one of these arrives.
pub fn is_listen_block_code(code: &str) -> bool {
    matches!(code, "listen-monthly-quota-exhausted" | "listen-disabled")
}

/// Terminal codes a caption-metered request (a `captions` chunk, the realtime
/// token) gets for captions alone: the caption allowance, or the captions
/// switch. The web answers `ai-disabled` for its global AI switch as well; a
/// listen chunk that follows tells the two apart. Premium, sign-in, the
/// account blocklist and server configuration apply to listening too.
pub fn is_caption_scoped_code(code: &str) -> bool {
    matches!(code, "captions-monthly-quota-exhausted" | "ai-disabled")
}

#[derive(Debug, Clone)]
pub enum CaptionChunkFailure {
    /// Stop the caption session and surface the reason (premium required,
    /// quota exhausted, signed out, captions disabled).
    Terminal { code: String, message: String },
    /// Skip this chunk; the session keeps going (network blip, 5xx).
    Transient {
        status: Option<u16>,
        code: Option<String>,
        message: String,
    },
}

fn classify_caption_failure(status: u16, code: String, message: String) -> CaptionChunkFailure {
    let terminal = matches!(
        code.as_str(),
        "cloud-ai-premium-required"
            | "captions-monthly-quota-exhausted"
            | "listen-monthly-quota-exhausted"
            | "listen-disabled"
            | "ai-user-disabled"
            | "ai-disabled"
            | "ai-transcription-not-configured"
            | "captions-config-missing"
            | "unauthorized"
    ) || status == 401
        || status == 403
        || status == 429;
    if terminal {
        CaptionChunkFailure::Terminal { code, message }
    } else {
        CaptionChunkFailure::Transient {
            status: Some(status),
            code: Some(code),
            message: format!("caption chunk failed ({status}): {message}"),
        }
    }
}

impl crate::cloud_show::CloudWebApi for VideorcApiClient {
    async fn create_show(
        &self,
        bearer: &str,
        request: &crate::cloud_show::CreateShowRequest,
    ) -> std::result::Result<crate::cloud_show::CreateShowResponse, crate::cloud_show::CloudApiError>
    {
        let path = "/api/cloud/shows";
        self.cloud_json(
            self.http
                .post(self.endpoint(path))
                .bearer_auth(bearer)
                .json(request),
            path,
            CLOUD_CREATE_TIMEOUT,
        )
        .await
    }

    async fn current_show(
        &self,
        bearer: &str,
    ) -> std::result::Result<crate::cloud_show::CurrentShowResponse, crate::cloud_show::CloudApiError>
    {
        let path = "/api/cloud/shows/current";
        self.cloud_json(
            self.http.get(self.endpoint(path)).bearer_auth(bearer),
            path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
    }

    async fn on_air(
        &self,
        bearer: &str,
        show_id: &str,
        device: &crate::cloud_show::CloudDevice,
        source: &str,
        step: &str,
    ) -> std::result::Result<crate::cloud_show::OnAirAnswer, crate::cloud_show::CloudApiError> {
        let path = format!("/api/cloud/shows/{show_id}/on-air");
        self.cloud_json(
            self.http
                .post(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(&serde_json::json!({"device":device,"source":source,"step":step})),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
        .map_err(crate::cloud_show::safe_continuation_error)
    }

    async fn hand_off(
        &self,
        bearer: &str,
        show_id: &str,
        device: &crate::cloud_show::CloudDevice,
    ) -> std::result::Result<(), crate::cloud_show::CloudApiError> {
        let path = format!("/api/cloud/shows/{show_id}/hand-off");
        self.cloud_json::<serde_json::Value>(
            self.http
                .post(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(&serde_json::json!({"device":{"id":device.id}})),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
        .map_err(crate::cloud_show::safe_continuation_error)
        .map(|_| ())
    }

    async fn end_show(
        &self,
        bearer: &str,
        show_id: &str,
    ) -> std::result::Result<(), crate::cloud_show::CloudApiError> {
        let path = format!("/api/cloud/shows/{show_id}/end");
        self.cloud_json::<serde_json::Value>(
            self.http.post(self.endpoint(&path)).bearer_auth(bearer),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
        .and_then(|answer| {
            if answer.get("ending").and_then(serde_json::Value::as_bool) == Some(true) {
                Err(crate::cloud_show::CloudApiError::Other {
                    status: 409,
                    code: "cloud-show-ending".to_string(),
                    message: String::new(),
                })
            } else {
                Ok(())
            }
        })
    }

    async fn allowance(
        &self,
        bearer: &str,
    ) -> std::result::Result<crate::protocol::AiCapabilitiesCloud, crate::cloud_show::CloudApiError>
    {
        let path = "/api/cloud/allowance";
        self.cloud_json(
            self.http.get(self.endpoint(path)).bearer_auth(bearer),
            path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
    }

    async fn report_lost_show(
        &self,
        bearer: &str,
        show_id: &str,
        report: &crate::cloud_show::LostShowReport,
    ) -> std::result::Result<crate::cloud_show::LostShowResponse, crate::cloud_show::CloudApiError>
    {
        let path = format!("/api/cloud/shows/{show_id}/lost");
        self.cloud_json(
            self.http
                .post(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(report),
            &path,
            CLOUD_LOST_TIMEOUT,
        )
        .await
    }

    // --- Plan 224: talk shows (`docs/cloud.md` "Talk shows", the web's routes) ---

    async fn room_token(
        &self,
        bearer: &str,
        show_id: &str,
    ) -> std::result::Result<crate::cloud_talk::RoomTokenAnswer, crate::cloud_show::CloudApiError>
    {
        let path = format!("/api/cloud/shows/{show_id}/room/token");
        self.cloud_json(
            self.http.post(self.endpoint(&path)).bearer_auth(bearer),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
    }

    async fn get_room(
        &self,
        bearer: &str,
        show_id: &str,
    ) -> std::result::Result<crate::cloud_talk::RoomSettingsAnswer, crate::cloud_show::CloudApiError>
    {
        let path = format!("/api/cloud/shows/{show_id}/room");
        self.cloud_json(
            self.http.get(self.endpoint(&path)).bearer_auth(bearer),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
    }

    async fn patch_room(
        &self,
        bearer: &str,
        show_id: &str,
        patch: &crate::cloud_talk::RoomPatch,
    ) -> std::result::Result<crate::cloud_talk::RoomSettingsAnswer, crate::cloud_show::CloudApiError>
    {
        let path = format!("/api/cloud/shows/{show_id}/room");
        self.cloud_json(
            self.http
                .patch(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(patch),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
    }

    async fn rotate_invite(
        &self,
        bearer: &str,
        show_id: &str,
    ) -> std::result::Result<crate::cloud_talk::ShowInvite, crate::cloud_show::CloudApiError> {
        #[derive(serde::Deserialize)]
        struct Answer {
            invite: crate::cloud_talk::ShowInvite,
        }
        let path = format!("/api/cloud/shows/{show_id}/invite/rotate");
        self.cloud_json::<Answer>(
            self.http.post(self.endpoint(&path)).bearer_auth(bearer),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
        .map(|answer| answer.invite)
    }

    async fn list_guests(
        &self,
        bearer: &str,
        show_id: &str,
        since: Option<&str>,
    ) -> std::result::Result<crate::cloud_talk::GuestsAnswer, crate::cloud_show::CloudApiError>
    {
        let path = format!("/api/cloud/shows/{show_id}/guests");
        let mut request = self.http.get(self.endpoint(&path)).bearer_auth(bearer);
        if let Some(since) = since {
            request = request.query(&[("since", since)]);
        }
        // The web long-polls 25 s (plan 224 Wire shape): wait that out.
        self.cloud_json(request, &path, CLOUD_GUESTS_POLL_TIMEOUT)
            .await
    }

    async fn decide_request(
        &self,
        bearer: &str,
        show_id: &str,
        request_id: &str,
        decision: crate::cloud_talk::GuestDecision,
    ) -> std::result::Result<(), crate::cloud_show::CloudApiError> {
        let path = format!("/api/cloud/shows/{show_id}/guests/requests/{request_id}");
        self.cloud_json::<serde_json::Value>(
            self.http
                .post(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(&serde_json::json!({ "decision": decision })),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
        .map(|_| ())
    }

    async fn guest_action(
        &self,
        bearer: &str,
        show_id: &str,
        guest_id: &str,
        body: &crate::cloud_talk::GuestActionBody,
    ) -> std::result::Result<crate::cloud_talk::GuestActionAnswer, crate::cloud_show::CloudApiError>
    {
        let path = format!("/api/cloud/shows/{show_id}/guests/{guest_id}");
        self.cloud_json(
            self.http
                .post(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(body),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
    }

    // --- Plan 234: web control (`docs/cloud/managed-media-wire.md`, section 2) ---

    async fn control_state(
        &self,
        bearer: &str,
        show_id: &str,
        since: Option<u64>,
        idle: bool,
    ) -> std::result::Result<
        crate::cloud_control_web::ControlStateAnswer,
        crate::cloud_show::CloudApiError,
    > {
        let path = crate::cloud_control_web::state_path(show_id);
        let mut request = self.http.get(self.endpoint(&path)).bearer_auth(bearer);
        if let Some(since) = since {
            request = request.query(&[(crate::cloud_control_web::STATE_SINCE_QUERY, since)]);
        }
        if idle {
            request = request.query(&[("viewer", "idle")]);
        }
        // The web long-polls up to 25 s: wait that out.
        self.cloud_json(request, &path, CLOUD_STATE_POLL_TIMEOUT)
            .await
    }

    async fn set_destinations(
        &self,
        bearer: &str,
        show_id: &str,
        body: &crate::cloud_control_web::DestinationsBody,
    ) -> std::result::Result<
        crate::cloud_control_web::DestinationsAnswer,
        crate::cloud_control_web::DestinationsFailure,
    > {
        let path = crate::cloud_control_web::destinations_path(show_id);
        // The one request that carries the stream keys: in its body, over
        // TLS to the configured base URL, and in nothing this client logs.
        self.cloud_json_or_body(
            self.http
                .put(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(body.as_json()),
            &path,
            CLOUD_CONTROL_TIMEOUT,
        )
        .await
        .map_err(|(error, failure_body)| {
            crate::cloud_control_web::DestinationsFailure::from_body(error, &failure_body)
        })
    }

    async fn set_hold_image(
        &self,
        bearer: &str,
        show_id: &str,
        png_base64: &str,
    ) -> std::result::Result<(), crate::cloud_show::CloudApiError> {
        let path = crate::cloud_control_web::hold_image_path(show_id);
        self.cloud_json::<serde_json::Value>(
            self.http
                .put(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(&serde_json::json!({ "pngBase64": png_base64 })),
            &path,
            CLOUD_CONTROL_TIMEOUT,
        )
        .await
        .map(|_| ())
    }

    async fn set_stage(
        &self,
        bearer: &str,
        show_id: &str,
        stage: &serde_json::Value,
    ) -> std::result::Result<
        crate::cloud_control_web::ControlRevAnswer,
        crate::cloud_show::CloudApiError,
    > {
        let path = crate::cloud_control_web::stage_path(show_id);
        self.cloud_json(
            self.http
                .put(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(stage),
            &path,
            CLOUD_CONTROL_TIMEOUT,
        )
        .await
    }

    async fn end_legs(
        &self,
        bearer: &str,
        show_id: &str,
        body: &crate::cloud_control_web::DestinationsBody,
    ) -> std::result::Result<
        crate::cloud_control_web::ControlRevAnswer,
        crate::cloud_show::CloudApiError,
    > {
        let path = crate::cloud_control_web::legs_end_path(show_id);
        // Like the destinations: the addresses ride the body and nothing
        // this client logs.
        self.cloud_json(
            self.http
                .post(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(body.as_json()),
            &path,
            CLOUD_CONTROL_TIMEOUT,
        )
        .await
    }

    async fn set_recording(
        &self,
        bearer: &str,
        show_id: &str,
        on: bool,
    ) -> std::result::Result<
        crate::cloud_control_web::ControlRevAnswer,
        crate::cloud_show::CloudApiError,
    > {
        let path = crate::cloud_control_web::recording_path(show_id);
        self.cloud_json(
            self.http
                .post(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(&serde_json::json!({ "on": on })),
            &path,
            CLOUD_CONTROL_TIMEOUT,
        )
        .await
    }

    // --- Plan 234: cloud recordings (wire section 13.2) ---

    async fn list_recordings(
        &self,
        bearer: &str,
    ) -> std::result::Result<
        Vec<crate::cloud_control_web::CloudRecordingItem>,
        crate::cloud_show::CloudApiError,
    > {
        let path = crate::cloud_control_web::RECORDINGS_PATH;
        self.cloud_json::<crate::cloud_control_web::CloudRecordingsAnswer>(
            self.http.get(self.endpoint(path)).bearer_auth(bearer),
            path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
        .map(|answer| answer.recordings)
    }

    async fn recording_playlist(
        &self,
        bearer: &str,
        recording_id: &str,
    ) -> std::result::Result<String, crate::cloud_show::CloudApiError> {
        let path = crate::cloud_control_web::recording_playlist_path(recording_id);
        // The answer's segment lines are presigned URLs: it goes to the
        // caller and into nothing this client logs.
        self.cloud_text(
            self.http.get(self.endpoint(&path)).bearer_auth(bearer),
            &path,
            CLOUD_CONTROL_TIMEOUT,
        )
        .await
    }
    async fn recording_segment(
        &self,
        url: &str,
        path: &std::path::Path,
    ) -> std::result::Result<(), crate::cloud_control_web::SegmentFetchError> {
        use crate::cloud_control_web::SegmentFetchError;
        use tokio::io::AsyncWriteExt as _;
        // Certificate AND hostname verification stay on, including with the
        // feed's dev test root. No bearer is sent to storage.
        let client = recording_http().map_err(|_| SegmentFetchError::Network)?;
        let mut response = client
            .get(url)
            .timeout(std::time::Duration::from_secs(90))
            .send()
            .await
            .map_err(|_| SegmentFetchError::Network)?
            .error_for_status()
            .map_err(|_| SegmentFetchError::Network)?;
        let mut options = tokio::fs::OpenOptions::new();
        options.create(true).truncate(true).write(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options
            .open(path)
            .await
            .map_err(SegmentFetchError::Storage)?;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| SegmentFetchError::Network)?
        {
            file.write_all(&chunk)
                .await
                .map_err(SegmentFetchError::Storage)?;
        }
        file.flush().await.map_err(SegmentFetchError::Storage)
    }
}

pub(crate) async fn read_error_code_and_message(response: reqwest::Response) -> (String, String) {
    let text = response.text().await.unwrap_or_default();
    parse_error_envelope(&text)
}

/// `cloud_send` with its controller state passed in: `renewal` is the claim
/// a restarted process still owes its show, and `epoch_for` reads the epoch
/// a request to a path carries.
///
/// Plan 254 S6: a write about a show whose claim is awaited waits for it
/// (bounded, `RenewalGate::settled`), so it goes out with the epoch and not
/// ahead of it. Reads go at once: the launch check reads the show's state
/// before it claims. Any request that went out with no epoch and was refused
/// for it (`cloud-controller-required`) is sent once more after the claim,
/// when this process holds the epoch by then.
async fn cloud_send_fenced(
    request: reqwest::RequestBuilder,
    path: &str,
    timeout: std::time::Duration,
    renewal: &crate::cloud_controller::RenewalGate,
    epoch_for: &(dyn Fn(&str) -> Option<u64> + Sync),
) -> std::result::Result<reqwest::Response, (crate::cloud_show::CloudApiError, serde_json::Value)> {
    use crate::cloud_show::CloudApiError;
    let (client, built) = request.build_split();
    let mut request = built.map_err(|error| {
        (
            CloudApiError::Transport(format!("{path}: {error}")),
            serde_json::Value::Null,
        )
    })?;
    *request.timeout_mut() = Some(timeout);
    let write = !matches!(
        *request.method(),
        reqwest::Method::GET | reqwest::Method::HEAD
    );
    if write {
        renewal.settled(path).await;
    }
    // Plan 249 S24: every request about the show this process controls
    // carries its controller epoch, so the web refuses it once another
    // device took the show over (never ending the successor's).
    let fenced = epoch_for(path);
    // Kept only for a request that goes out with no epoch: the one that can
    // be refused for lacking it. A streamed body has no copy.
    let again = match fenced {
        None => request.try_clone(),
        Some(_) => None,
    };
    let refused = match cloud_attempt(&client, request, fenced, path).await {
        Ok(response) => return Ok(response),
        Err(refused) => refused,
    };
    let required = refused.status == 409 && refused.code == "cloud-controller-required";
    if let Some(again) = again.filter(|_| required) {
        renewal.settled(path).await;
        if let Some(epoch) = epoch_for(path) {
            tracing::info!(
                "[cloud] {path} went out ahead of the controller claim; sent again with epoch {epoch}."
            );
            return cloud_attempt(&client, again, Some(epoch), path)
                .await
                .map_err(CloudRefusal::classified);
        }
    }
    Err(refused.classified())
}

/// A cloud request that did not answer 2xx: its status, its envelope's code,
/// and the failure classified from them, with the parsed body.
struct CloudRefusal {
    status: u16,
    code: String,
    error: crate::cloud_show::CloudApiError,
    body: serde_json::Value,
}

impl CloudRefusal {
    fn classified(self) -> (crate::cloud_show::CloudApiError, serde_json::Value) {
        (self.error, self.body)
    }
}

/// One attempt of a cloud request, carrying `fenced` as its controller epoch.
async fn cloud_attempt(
    client: &reqwest::Client,
    mut request: reqwest::Request,
    fenced: Option<u64>,
    path: &str,
) -> std::result::Result<reqwest::Response, CloudRefusal> {
    use crate::cloud_show::{CloudApiError, ShowRecord, classify_cloud_failure};
    if let Some(epoch) = fenced {
        request.headers_mut().insert(
            crate::cloud_controller::CONTROLLER_EPOCH_HEADER,
            reqwest::header::HeaderValue::from(epoch),
        );
    }
    let response = client
        .execute(request)
        .await
        .map_err(|error| CloudRefusal {
            status: 0,
            code: String::new(),
            error: CloudApiError::Transport(format!("{path}: {error}")),
            body: serde_json::Value::Null,
        })?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let text = response.text().await.unwrap_or_default();
    let (code, message) = parse_error_envelope(&text);
    // A fenced request refused as stale: another device controls the show.
    if let Some(epoch) = fenced
        && status.as_u16() == 409
        && code == "cloud-controller-stale"
    {
        crate::cloud_controller::mark_lost(epoch, "stale-command");
    }
    let body: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    let live_show = body
        .get("show")
        .or_else(|| body.pointer("/error/show"))
        .cloned()
        .and_then(|value| serde_json::from_value::<ShowRecord>(value).ok());
    let reset_at = body
        .get("resetAt")
        .or_else(|| body.pointer("/error/resetAt"))
        .and_then(|value| value.as_str())
        .map(str::to_string);
    Err(CloudRefusal {
        status: status.as_u16(),
        error: classify_cloud_failure(status.as_u16(), &code, message, live_show, reset_at),
        code,
        body,
    })
}

/// `{ error: { code, message } }` → `(code, message)` with honest fallbacks:
/// `unknown` / `request failed` when the body is not the envelope (HTML from
/// a proxy, an empty body, a different JSON shape) or a part is blank.
pub(crate) fn parse_error_envelope(text: &str) -> (String, String) {
    #[derive(Deserialize)]
    struct ErrorEnvelope {
        error: Option<ErrorBody>,
    }

    #[derive(Deserialize)]
    struct ErrorBody {
        code: Option<String>,
        message: Option<String>,
    }

    let body = serde_json::from_str::<ErrorEnvelope>(text)
        .ok()
        .and_then(|envelope| envelope.error);
    (
        body.as_ref()
            .and_then(|error| error.code.as_deref())
            .map(str::trim)
            .filter(|code| !code.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| "unknown".to_string()),
        body.and_then(|error| error.message)
            .map(|message| message.trim().to_string())
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| "request failed".to_string()),
    )
}

async fn read_safe_error_message(response: reqwest::Response) -> String {
    #[derive(Deserialize)]
    struct ErrorEnvelope {
        error: Option<ErrorBody>,
    }

    #[derive(Deserialize)]
    struct ErrorBody {
        message: Option<String>,
    }

    match response.text().await {
        Ok(text) => serde_json::from_str::<ErrorEnvelope>(&text)
            .ok()
            .and_then(|envelope| envelope.error.and_then(|error| error.message))
            .filter(|message| !message.trim().is_empty())
            .unwrap_or_else(|| "request failed".to_string()),
        Err(_) => "request failed".to_string(),
    }
}

#[derive(Deserialize)]
struct VerifyResponse {
    session: VerifySession,
    user: VerifyUser,
}

#[derive(Deserialize)]
struct VerifySession {
    token: String,
}

#[derive(Deserialize)]
struct VerifyUser {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    image: Option<String>,
    email: String,
}

#[derive(Deserialize)]
struct GetSessionResponse {
    user: VerifyUser,
}

/// Plan 249 S25: one effect of one live interval (a Discord announcement)
/// happens once, whichever computer controls the show: the web keeps the
/// first claim. The controller fence (S24) refuses a computer that lost the
/// show, so it never claims for its successor.
impl VideorcApiClient {
    pub(crate) async fn cloud_interval_effect(
        &self,
        bearer: &str,
        show_id: &str,
        interval_id: &str,
        effect: &str,
    ) -> std::result::Result<bool, crate::cloud_show::CloudApiError> {
        #[derive(Deserialize)]
        struct Claimed {
            claimed: bool,
        }
        let path = format!("/api/cloud/shows/{show_id}/effects");
        let answer: Claimed = self
            .cloud_json(
                self.http
                    .post(self.endpoint(&path))
                    .bearer_auth(bearer)
                    .json(&serde_json::json!({ "intervalId": interval_id, "effect": effect })),
                &path,
                CLOUD_REQUEST_TIMEOUT,
            )
            .await?;
        Ok(answer.claimed)
    }
}

/// Plan 249 S24: the controller and kept-presentation routes. Each answers
/// its body beside its error, so a 409 still names the current controller.
impl VideorcApiClient {
    pub(crate) async fn cloud_controller(
        &self,
        bearer: &str,
        show_id: &str,
        body: &serde_json::Value,
    ) -> std::result::Result<serde_json::Value, (crate::cloud_show::CloudApiError, serde_json::Value)>
    {
        let path = format!("/api/cloud/shows/{show_id}/controller");
        self.cloud_json_or_body(
            self.http
                .post(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(body),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
    }

    pub(crate) async fn cloud_controller_desired(
        &self,
        bearer: &str,
        show_id: &str,
        body: &serde_json::Value,
    ) -> std::result::Result<serde_json::Value, (crate::cloud_show::CloudApiError, serde_json::Value)>
    {
        let path = format!("/api/cloud/shows/{show_id}/controller");
        self.cloud_json_or_body(
            self.http
                .put(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(body),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
    }

    pub(crate) async fn cloud_presentation_put(
        &self,
        bearer: &str,
        show_id: &str,
        body: &serde_json::Value,
    ) -> std::result::Result<serde_json::Value, (crate::cloud_show::CloudApiError, serde_json::Value)>
    {
        let path = format!("/api/cloud/shows/{show_id}/presentation");
        self.cloud_json_or_body(
            self.http
                .put(self.endpoint(&path))
                .bearer_auth(bearer)
                .json(body),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
    }

    pub(crate) async fn cloud_presentation_get(
        &self,
        bearer: &str,
        show_id: &str,
    ) -> std::result::Result<serde_json::Value, crate::cloud_show::CloudApiError> {
        let path = format!("/api/cloud/shows/{show_id}/presentation");
        self.cloud_json(
            self.http.get(self.endpoint(&path)).bearer_auth(bearer),
            &path,
            CLOUD_REQUEST_TIMEOUT,
        )
        .await
    }

    /// One kept PNG, as standard base64 (the renderer's asset shape).
    pub(crate) async fn cloud_presentation_asset(
        &self,
        bearer: &str,
        show_id: &str,
        hash: &str,
    ) -> std::result::Result<String, crate::cloud_show::CloudApiError> {
        use base64::Engine as _;
        let path = format!("/api/cloud/shows/{show_id}/presentation?asset={hash}");
        let response = self
            .cloud_send(
                self.http.get(self.endpoint(&path)).bearer_auth(bearer),
                &path,
                CLOUD_REQUEST_TIMEOUT,
            )
            .await
            .map_err(|(error, _)| error)?;
        let status = response.status().as_u16();
        let bytes =
            response
                .bytes()
                .await
                .map_err(|error| crate::cloud_show::CloudApiError::Other {
                    status,
                    code: "malformed-response".to_string(),
                    message: format!("Could not read {path}: {error}"),
                })?;
        Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type SeenCommands = std::sync::Arc<std::sync::Mutex<Vec<(Option<String>, serde_json::Value)>>>;

    #[test]
    fn release_recording_downloads_never_read_the_dev_ca_variable() {
        build_recording_http(false, || {
            panic!("a release downloader must not read VIDEORC_CLOUD_FEED_CA_FILE")
        })
        .unwrap();
    }

    #[tokio::test]
    async fn recording_downloads_refuse_plain_http_with_or_without_the_dev_root() {
        for dev_build in [false, true] {
            let client = build_recording_http(dev_build, || None).unwrap();
            let error = client
                .get("http://127.0.0.1/segment.ts")
                .send()
                .await
                .unwrap_err();
            assert!(
                error.is_builder(),
                "HTTP is refused before a request, dev={dev_build}"
            );
        }
    }

    #[test]
    fn dev_recording_downloads_append_the_feeds_test_root() {
        use base64::Engine as _;
        let path =
            std::env::temp_dir().join(format!("cloud-download-ca-{}.pem", uuid::Uuid::new_v4()));
        let encoded = base64::engine::general_purpose::STANDARD
            .encode(webpki_root_certs::TLS_SERVER_ROOT_CERTS[0].as_ref());
        std::fs::write(
            &path,
            format!("-----BEGIN CERTIFICATE-----\n{encoded}\n-----END CERTIFICATE-----\n"),
        )
        .unwrap();
        build_recording_http(true, || Some(path.to_string_lossy().into_owned())).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(build_recording_http(true, || Some(path.to_string_lossy().into_owned())).is_err());
        // An override naming an unreadable file is inert on the release path.
        build_recording_http(false, || Some(path.to_string_lossy().into_owned())).unwrap();
    }

    #[test]
    fn caption_service_unavailable_preserves_http_status_and_stable_code() {
        for status in [502, 503] {
            let failure = classify_caption_failure(
                status,
                "ai-service-unavailable".into(),
                "Service paused".into(),
            );
            assert!(
                matches!(failure, CaptionChunkFailure::Transient { status: Some(got), code: Some(code), .. } if got == status && code == "ai-service-unavailable")
            );
        }
    }

    #[test]
    fn release_builds_pin_the_production_base_url() {
        assert_eq!(
            resolve_api_base_url(false, Some("http://localhost:3000")),
            "https://www.videorc.com"
        );
        assert_eq!(resolve_api_base_url(false, None), "https://www.videorc.com");
    }

    #[test]
    fn dev_builds_default_to_localhost_and_honor_the_env_override() {
        assert_eq!(
            resolve_api_base_url(true, Some("http://localhost:3000/")),
            "http://localhost:3000"
        );
        assert_eq!(resolve_api_base_url(true, Some("   ")), DEV_API_BASE_URL);
        assert_eq!(resolve_api_base_url(true, None), DEV_API_BASE_URL);
    }

    #[test]
    fn entitlement_capability_request_finishes_before_the_rpc_deadline() {
        assert!(!AI_CAPABILITIES_REQUEST_TIMEOUT.is_zero());
        // Headroom over the 8 s cadence floor (a model ladder can take longer),
        // but well under the updater/RPC deadlines; see cohost.rs for the
        // min-gap interaction test.
        assert_eq!(COHOST_TICK_TIMEOUT.as_secs(), 12);
        assert!(AI_CAPABILITIES_REQUEST_TIMEOUT < std::time::Duration::from_secs(10));
    }

    #[test]
    fn windows_pilot_update_token_refusals_and_shape() {
        for status in [401, 403, 404, 409] {
            assert!(windows_pilot_update_token_refused(status), "{status}");
        }
        for status in [200, 400, 429, 500, 502] {
            assert!(!windows_pilot_update_token_refused(status), "{status}");
        }
        assert!(valid_windows_pilot_update_token(
            "wpu1.1790000000.abcdefghijklmnopqrstuvwx.0123456789abcdefghijklmnopqrstuvwxyzABCDEFG"
        ));
        for invalid in [
            "",
            "Bearer wpu1.1.a.b",
            "wpu2.1.a.b",
            "wpu1.1.a b.c",
            "wpu1.1.a\nb.c",
            &format!("wpu1.{}", "x".repeat(600)),
        ] {
            assert!(!valid_windows_pilot_update_token(invalid), "{invalid:?}");
        }
        let token: WindowsPilotUpdateToken = serde_json::from_str(
            r#"{"token":"wpu1.1.a.b","expiresAt":"2026-09-23T13:00:00.000Z"}"#,
        )
        .unwrap();
        assert_eq!(token.expires_at, "2026-09-23T13:00:00.000Z");
        assert_eq!(
            serde_json::to_value(&token).unwrap(),
            serde_json::json!({"token":"wpu1.1.a.b","expiresAt":"2026-09-23T13:00:00.000Z"})
        );
        assert!(WINDOWS_PILOT_UPDATE_TOKEN_TIMEOUT < std::time::Duration::from_secs(30));
    }

    #[test]
    fn endpoint_joins_paths_without_double_slashes() {
        let client = VideorcApiClient {
            base_url: "https://videorc.com".to_string(),
            http: reqwest::Client::new(),
        };
        assert_eq!(
            client.endpoint("/api/auth/one-time-token/verify"),
            "https://videorc.com/api/auth/one-time-token/verify"
        );
        assert_eq!(
            client.endpoint("api/ai/capabilities"),
            "https://videorc.com/api/ai/capabilities"
        );
    }

    #[test]
    fn verify_response_parses_the_session_token_and_user_identity() {
        let json = r#"{"session":{"token":"sess_abc","expiresAt":"2026-07-01T00:00:00Z"},"user":{"id":"u1","name":"Orc Dev","email":"orc@videorc.com"}}"#;
        let parsed: VerifyResponse = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.session.token, "sess_abc");
        assert_eq!(parsed.user.email, "orc@videorc.com");
        assert_eq!(parsed.user.name.as_deref(), Some("Orc Dev"));
    }

    #[test]
    fn ai_capabilities_response_parses_safe_metadata() {
        let json = r#"{
            "entitlement":{"checkedAt":"2026-06-15T12:00:00.000Z","cloudAi":true,"expiresAt":"2026-06-15T12:05:00.000Z","isPremium":true,"subscriptionStatus":"active","tier":"premium"},
            "features":{"cloudAiEnabled":true,"gatewayConfigured":true,"modelTestingEnabled":true,"multipartAudioJobsEnabled":true,"objectBackedJobsEnabled":false,"transcriptJobsEnabled":true,"uploadTicketsEnabled":false},
            "generatedAt":"2026-06-15T12:30:00.000Z",
            "limits":{"dailyJobs":25,"maxAudioBytes":13107200,"maxAudioMegabytes":12.5,"maxOutputTokens":1900,"maxTranscriptCharacters":90000,"monthlyJobs":600},
            "models":{"allowedTextModelCount":2,"allowedTextModelsConfigured":true,"defaultTextModel":"openai/gpt-5.5","fallbackTextModels":["google/gemini"]},
            "objectStorage":{"deleteConfigured":false,"downloadConfigured":false,"provider":null,"providerError":null,"proofConfigured":false,"proofTtlMs":null,"uploadConfigured":false},
            "readiness":{"access":{"cloudAiEntitled":true,"globallyDisabled":false},"gateway":{"configError":null,"configured":true},"objectStorage":{"deleteConfigError":null,"downloadConfigError":null,"proofConfigError":null,"providerError":null,"uploadConfigError":null},"transcription":{"configError":null,"configured":true}},
            "transcription":{"configured":true,"configError":null,"maxAudioBytes":13107200,"maxAudioMegabytes":12.5,"requestTimeoutMs":65000},
            "workflow":{"inputModes":[{"enabled":true,"kind":"transcript"},{"enabled":true,"kind":"multipart-audio"}],"kind":"post-recording-publish-pack","outputs":["summary"]}
        }"#;
        let parsed: AiCapabilities = serde_json::from_str(json).unwrap();
        assert!(parsed.features.cloud_ai_enabled);
        assert_eq!(parsed.workflow.input_modes[1].kind, "multipart-audio");
        assert_eq!(parsed.limits.max_audio_megabytes, Some(12.5));
        assert!(
            parsed.captions.is_none(),
            "older web deployments remain compatible during rollout"
        );
    }

    #[test]
    fn ai_capabilities_cohost_block_is_optional_and_parses_the_avatar_cap() {
        let without: AiCapabilities = serde_json::from_str(
            r#"{"entitlement":{"checkedAt":"2026-06-15T12:00:00.000Z","cloudAi":true,"expiresAt":"2026-06-15T12:05:00.000Z","isPremium":true,"subscriptionStatus":"active","tier":"premium"},"features":{"cloudAiEnabled":true,"gatewayConfigured":true,"modelTestingEnabled":true,"multipartAudioJobsEnabled":true,"objectBackedJobsEnabled":false,"transcriptJobsEnabled":true,"uploadTicketsEnabled":false},"generatedAt":"2026-06-15T12:30:00.000Z","limits":{"dailyJobs":25,"maxAudioBytes":null,"maxAudioMegabytes":null,"maxOutputTokens":null,"maxTranscriptCharacters":90000,"monthlyJobs":600},"models":{"allowedTextModelCount":2,"allowedTextModelsConfigured":true,"defaultTextModel":null,"fallbackTextModels":[]},"objectStorage":{"deleteConfigured":false,"downloadConfigured":false,"provider":null,"providerError":null,"proofConfigured":false,"proofTtlMs":null,"uploadConfigured":false},"readiness":{"access":{"cloudAiEntitled":true,"globallyDisabled":false},"gateway":{"configError":null,"configured":true},"objectStorage":{"deleteConfigError":null,"downloadConfigError":null,"proofConfigError":null,"providerError":null,"uploadConfigError":null},"transcription":{"configError":null,"configured":true}},"transcription":{"configured":true,"configError":null,"maxAudioBytes":null,"maxAudioMegabytes":null,"requestTimeoutMs":65000},"workflow":{"inputModes":[],"kind":"post-recording-publish-pack","outputs":[]}}"#,
        )
        .unwrap();
        assert!(
            without.cohost.is_none(),
            "older web deployments omit the block"
        );
        // Omitted on the way out too, never null (the renderer contract).
        assert!(
            serde_json::to_value(&without)
                .unwrap()
                .get("cohost")
                .is_none()
        );
        let mut value = serde_json::to_value(&without).unwrap();
        value["cohost"] = serde_json::json!({
            "tick": 4,
            "avatar": { "enabled": true, "remainingToday": 23, "dailyLimit": 24 }
        });
        let with: AiCapabilities = serde_json::from_value(value).unwrap();
        let cohost = with.cohost.unwrap();
        assert_eq!(cohost.tick, Some(4));
        assert_eq!(
            cohost.greet, None,
            "servers before plan 192 omit the greet route"
        );
        let avatar = cohost.avatar.unwrap();
        assert!(avatar.enabled);
        assert_eq!((avatar.remaining_today, avatar.daily_limit), (23, 24));
        assert!(
            cohost.pet.is_none(),
            "servers before plan 168 omit the pet block"
        );
        assert!(
            cohost.buddy_library.is_none(),
            "servers before plan 170 omit the library block"
        );
    }

    #[test]
    fn ai_capabilities_cohost_pet_block_parses_and_round_trips() {
        let without: AiCapabilities = serde_json::from_str(
            r#"{"entitlement":{"checkedAt":"2026-06-15T12:00:00.000Z","cloudAi":true,"expiresAt":"2026-06-15T12:05:00.000Z","isPremium":true,"subscriptionStatus":"active","tier":"premium"},"features":{"cloudAiEnabled":true,"gatewayConfigured":true,"modelTestingEnabled":true,"multipartAudioJobsEnabled":true,"objectBackedJobsEnabled":false,"transcriptJobsEnabled":true,"uploadTicketsEnabled":false},"generatedAt":"2026-06-15T12:30:00.000Z","limits":{"dailyJobs":25,"maxAudioBytes":null,"maxAudioMegabytes":null,"maxOutputTokens":null,"maxTranscriptCharacters":90000,"monthlyJobs":600},"models":{"allowedTextModelCount":2,"allowedTextModelsConfigured":true,"defaultTextModel":null,"fallbackTextModels":[]},"objectStorage":{"deleteConfigured":false,"downloadConfigured":false,"provider":null,"providerError":null,"proofConfigured":false,"proofTtlMs":null,"uploadConfigured":false},"readiness":{"access":{"cloudAiEntitled":true,"globallyDisabled":false},"gateway":{"configError":null,"configured":true},"objectStorage":{"deleteConfigError":null,"downloadConfigError":null,"proofConfigError":null,"providerError":null,"uploadConfigError":null},"transcription":{"configError":null,"configured":true}},"transcription":{"configured":true,"configError":null,"maxAudioBytes":null,"maxAudioMegabytes":null,"requestTimeoutMs":65000},"workflow":{"inputModes":[],"kind":"post-recording-publish-pack","outputs":[]}}"#,
        )
        .unwrap();
        let mut value = serde_json::to_value(&without).unwrap();
        value["cohost"] = serde_json::json!({
            "tick": 4,
            "pet": { "enabled": true, "creationsRemainingThisMonth": 2, "monthlyLimit": 3 }
        });
        let with: AiCapabilities = serde_json::from_value(value.clone()).unwrap();
        let pet = with.cohost.clone().unwrap().pet.unwrap();
        assert!(pet.enabled);
        assert_eq!(
            (pet.creations_remaining_this_month, pet.monthly_limit),
            (2, 3)
        );
        // The proxy hands the renderer the same block, field for field.
        assert_eq!(
            serde_json::to_value(&with).unwrap()["cohost"]["pet"],
            value["cohost"]["pet"]
        );
        // Plan 170 D9: the library block rides the same proxy, field for field
        // (plan 172 D8 adds `alive`).
        value["cohost"]["buddyLibrary"] =
            serde_json::json!({ "enabled": true, "count": 3, "limit": 30, "alive": true });
        let with: AiCapabilities = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            with.cohost.as_ref().unwrap().buddy_library,
            Some(crate::protocol::AiCapabilitiesBuddyLibrary {
                enabled: true,
                count: 3,
                limit: 30,
                alive: true
            })
        );
        assert_eq!(
            serde_json::to_value(&with).unwrap()["cohost"]["buddyLibrary"],
            value["cohost"]["buddyLibrary"]
        );
        // Basic: the block is present and off.
        value["cohost"]["pet"] = serde_json::json!({ "enabled": false, "creationsRemainingThisMonth": 0, "monthlyLimit": 0 });
        // Plan 192 D4: the greet route rides as a number like `tick`, and the
        // proxy hands it on.
        value["cohost"]["greet"] = serde_json::json!(1);
        let basic: AiCapabilities = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            basic.cohost.as_ref().unwrap().pet,
            Some(crate::protocol::AiCapabilitiesPet::default())
        );
        assert_eq!(basic.cohost.as_ref().unwrap().greet, Some(1));
        assert_eq!(serde_json::to_value(&basic).unwrap()["cohost"]["greet"], 1);
        value["cohost"]["greet"] = serde_json::json!(0);
        let off: AiCapabilities = serde_json::from_value(value).unwrap();
        assert_eq!(off.cohost.unwrap().greet, Some(0));
    }

    /// Plan 225 D10: the memory request matches the route's zod shape
    /// (`persona` and `streamTitle` null, never absent; optionals absent,
    /// never null) and the response tolerates a bad person and unknown keys.
    #[test]
    fn cohost_memory_wire_shapes_match_the_route_and_tolerate_bad_items() {
        let request = CohostMemoryRequest {
            prompt_version: COHOST_MEMORY_PROMPT_VERSION,
            client_version: "videorc-desktop/0.21.0".to_string(),
            session_client_id: "s1".to_string(),
            consent_to_process_chat: true,
            persona: None,
            stream_title: None,
            counts: CohostMemoryCounts {
                regulars_back: 2,
                first_timers: 1,
                first_timers_stayed: 0,
                comebacks: 1,
            },
            people: vec![CohostMemoryPerson {
                r#ref: "p1".to_string(),
                name: "Bo".to_string(),
                platforms: vec![StreamPlatform::Twitch, StreamPlatform::Kick],
                regular: true,
                streams: 9,
                messages: vec![CohostMemoryMessage {
                    at: "2026-11-08T18:00:00.000Z".to_string(),
                    platform: StreamPlatform::Kick,
                    text: "hi".to_string(),
                }],
                memories: Some(vec![CohostMemoryKnown {
                    id: "m1".to_string(),
                    text: "Learning Rust".to_string(),
                }]),
                note: None,
            }],
        };
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            serde_json::json!({
                "promptVersion": 1,
                "clientVersion": "videorc-desktop/0.21.0",
                "sessionClientId": "s1",
                "consentToProcessChat": true,
                "persona": null,
                "streamTitle": null,
                "counts": { "regularsBack": 2, "firstTimers": 1, "firstTimersStayed": 0, "comebacks": 1 },
                "people": [{
                    "ref": "p1",
                    "name": "Bo",
                    "platforms": ["twitch", "kick"],
                    "regular": true,
                    "streams": 9,
                    "messages": [{ "at": "2026-11-08T18:00:00.000Z", "platform": "kick", "text": "hi" }],
                    "memories": [{ "id": "m1", "text": "Learning Rust" }]
                }]
            })
        );
        let response: CohostMemoryResponse = serde_json::from_value(serde_json::json!({
            "people": [
                { "ref": "p1", "add": [{ "text": "Plays on Kick at night", "platform": "kick" }], "remove": ["m1"] },
                { "ref": 7 },
                "junk"
            ],
            "summary": "Two came back.",
            "model": "fake",
            "extra": true
        }))
        .unwrap();
        assert_eq!(
            response.people.len(),
            1,
            "a bad person is dropped on its own"
        );
        assert_eq!(response.people[0].add[0].platform, StreamPlatform::Kick);
        assert_eq!(response.people[0].update, Vec::new());
        assert_eq!(response.people[0].remove, vec!["m1".to_string()]);
        assert_eq!(response.summary.as_deref(), Some("Two came back."));
        assert_eq!(COHOST_MEMORY_PATH, "/api/ai/cohost/memory");
    }

    /// Plan 192: the greet request matches the route's zod shape (camelCase,
    /// absent optionals, `persona` nullable) and the response tolerates a
    /// bad line, a missing mood and unknown keys.
    #[test]
    fn cohost_greet_wire_shapes_match_the_route_and_tolerate_bad_items() {
        let request = CohostGreetRequest {
            client_version: "videorc-desktop/0.9.151".to_string(),
            consent_to_process_chat: true,
            session_client_id: "session-1".to_string(),
            seq: 3,
            tone: CohostTone::Short,
            persona: Some(CohostTickPersona {
                name: "Golmar".to_string(),
                personality: "Loud and loyal.".to_string(),
            }),
            introduce: true,
            items: vec![
                CohostGreetItem {
                    id: "g-3".to_string(),
                    kind: "first-time".to_string(),
                    platform: StreamPlatform::Twitch,
                    names: vec!["Ana".to_string(), "Bo".to_string()],
                    others: 4,
                    months: None,
                    streak: None,
                    count: None,
                    amount: None,
                    reward: None,
                    first_message_text: Some("hey!".to_string()),
                    arrival: None,
                    memories: None,
                    fallback_line: "Hi Ana and Bo and 4 others, welcome to the stream!".to_string(),
                },
                CohostGreetItem {
                    id: "g-4".to_string(),
                    kind: "redemption".to_string(),
                    platform: StreamPlatform::Twitch,
                    names: vec!["Cy".to_string()],
                    others: 0,
                    months: Some(12),
                    streak: Some(5),
                    count: Some(500),
                    amount: Some("500 Diamonds".to_string()),
                    reward: Some("Hydrate".to_string()),
                    first_message_text: None,
                    arrival: None,
                    memories: None,
                    fallback_line: "Thanks for redeeming, Cy!".to_string(),
                },
            ],
        };
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "clientVersion": "videorc-desktop/0.9.151",
                "consentToProcessChat": true,
                "sessionClientId": "session-1",
                "seq": 3,
                "tone": "short",
                "persona": { "name": "Golmar", "personality": "Loud and loyal." },
                "introduce": true,
                "items": [
                    {
                        "id": "g-3",
                        "kind": "first-time",
                        "platform": "twitch",
                        "names": ["Ana", "Bo"],
                        "others": 4,
                        "firstMessageText": "hey!",
                        "fallbackLine": "Hi Ana and Bo and 4 others, welcome to the stream!"
                    },
                    {
                        "id": "g-4",
                        "kind": "redemption",
                        "platform": "twitch",
                        "names": ["Cy"],
                        "others": 0,
                        "months": 12,
                        "streak": 5,
                        "count": 500,
                        "amount": "500 Diamonds",
                        "reward": "Hydrate",
                        "fallbackLine": "Thanks for redeeming, Cy!"
                    }
                ]
            })
        );
        let round_trip: CohostGreetRequest = serde_json::from_value(json).unwrap();
        assert_eq!(round_trip, request);
        let no_persona = CohostGreetRequest {
            persona: None,
            ..request
        };
        assert_eq!(
            serde_json::to_value(&no_persona).unwrap()["persona"],
            serde_json::Value::Null,
            "the route takes null, never an absent persona"
        );

        let response: CohostGreetResponse = serde_json::from_value(serde_json::json!({
            "lines": [
                { "id": "g-3", "text": "Ana, Bo and the rest of you: welcome in!", "mood": "amused" },
                { "id": "g-4", "text": "Hydrate, Cy. The horde salutes you." },
                { "id": "g-5", "text": "x", "mood": "ecstatic" },
                { "text": "no id" },
                null
            ],
            "model": "jev",
            "future": 1
        }))
        .unwrap();
        assert_eq!(response.lines.len(), 3);
        assert_eq!(response.lines[0].mood, Some(CohostTickMood::Amused));
        assert_eq!(response.lines[1].mood, None);
        assert_eq!(
            response.lines[2].mood,
            Some(CohostTickMood::Unknown),
            "an unknown mood reads as unknown, never fails the line"
        );
        assert_eq!(response.model, "jev");
        let empty: CohostGreetResponse = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(empty, CohostGreetResponse::default());
        assert_eq!(
            COHOST_GREET_TIMEOUT,
            std::time::Duration::from_millis(3_500)
        );
        assert_eq!(COHOST_GREET_PATH, "/api/ai/cohost/greet");
        assert_eq!(COHOST_GREET_ITEMS_MAX, 6);
    }

    #[test]
    fn ai_capabilities_captions_readiness_survives_proxy_round_trip() {
        let input = serde_json::json!({
            "captions": {
                "available": true,
                "chunked": {
                    "available": true,
                    "configured": true,
                    "model": "xai/grok-stt"
                },
                "monthlySecondsLimit": 180000,
                "preferredTransport": "realtime",
                "realtime": {
                    "available": true,
                    "configured": true,
                    "disabled": false,
                    "model": "xai/grok-voice-think-fast-1.0"
                },
                "remainingSeconds": 179940,
                "reasonCode": "ready-realtime"
            },
            "entitlement": {
                "checkedAt": "2026-07-11T12:00:00.000Z",
                "cloudAi": true,
                "expiresAt": "2026-07-11T12:05:00.000Z",
                "isPremium": true,
                "subscriptionStatus": "active",
                "tier": "premium"
            },
            "features": {
                "cloudAiEnabled": true,
                "gatewayConfigured": true,
                "modelTestingEnabled": true,
                "multipartAudioJobsEnabled": true,
                "objectBackedJobsEnabled": false,
                "transcriptJobsEnabled": true,
                "uploadTicketsEnabled": false
            },
            "generatedAt": "2026-07-11T12:00:00.000Z",
            "limits": {
                "dailyJobs": 25,
                "maxAudioBytes": 13107200,
                "maxAudioMegabytes": 12.5,
                "maxOutputTokens": 1900,
                "maxTranscriptCharacters": 90000,
                "monthlyJobs": 600
            },
            "models": {
                "allowedTextModelCount": 2,
                "allowedTextModelsConfigured": true,
                "defaultTextModel": "openai/gpt-5.5",
                "fallbackTextModels": ["google/gemini"]
            },
            "objectStorage": {
                "deleteConfigured": false,
                "downloadConfigured": false,
                "provider": null,
                "providerError": null,
                "proofConfigured": false,
                "proofTtlMs": null,
                "uploadConfigured": false
            },
            "readiness": {
                "access": { "cloudAiEntitled": true, "globallyDisabled": false },
                "gateway": { "configError": null, "configured": true },
                "objectStorage": {
                    "deleteConfigError": null,
                    "downloadConfigError": null,
                    "proofConfigError": null,
                    "providerError": null,
                    "uploadConfigError": null
                },
                "transcription": { "configError": null, "configured": true }
            },
            "transcription": {
                "configured": true,
                "configError": null,
                "maxAudioBytes": 13107200,
                "maxAudioMegabytes": 12.5,
                "requestTimeoutMs": 65000
            },
            "workflow": {
                "inputModes": [{ "enabled": true, "kind": "multipart-audio" }],
                "kind": "post-recording-publish-pack",
                "outputs": ["summary"]
            }
        });

        let parsed: AiCapabilities = serde_json::from_value(input.clone()).unwrap();
        let proxied = serde_json::to_value(parsed).unwrap();

        assert_eq!(
            proxied["captions"], input["captions"],
            "the Rust proxy must preserve the complete readiness contract"
        );
    }

    #[test]
    fn ai_quota_response_parses_blocked_access() {
        let json = r#"{
            "access":{"allowed":false,"code":"ai-daily-quota-exhausted","message":"Daily AI quota exhausted.","status":429},
            "entitlement":{"cancelAtPeriodEnd":false,"checkedAt":"2026-06-15T12:00:00.000Z","cloudAi":true,"currentPeriodEnd":"2026-07-15T00:00:00.000Z","expiresAt":"2026-06-15T12:05:00.000Z","isPremium":true,"subscriptionStatus":"active","tier":"premium"},
            "generatedAt":"2026-06-15T23:30:00.000Z",
            "monthly":{"limit":50,"remaining":38,"resetAt":"2026-07-01T00:00:00.000Z","used":12},
            "today":{"limit":2,"remaining":0,"resetAt":"2026-06-16T00:00:00.000Z","used":2}
        }"#;
        let parsed: AiQuotaStatus = serde_json::from_str(json).unwrap();
        assert!(!parsed.access.allowed);
        assert_eq!(
            parsed.access.code.as_deref(),
            Some("ai-daily-quota-exhausted")
        );
        assert_eq!(parsed.today.remaining, 0);
    }

    #[test]
    fn missing_chunk_transcription_config_is_terminal_not_an_infinite_retry() {
        let failure = classify_caption_failure(
            503,
            "ai-transcription-not-configured".to_string(),
            "Live captions are not configured.".to_string(),
        );
        assert!(matches!(
            failure,
            CaptionChunkFailure::Terminal { code, .. }
                if code == "ai-transcription-not-configured"
        ));
    }

    #[test]
    fn realtime_unavailable_remains_eligible_for_chunk_fallback() {
        let failure = classify_caption_failure(
            503,
            "captions-realtime-unavailable".to_string(),
            "Streaming captions are unavailable.".to_string(),
        );
        assert!(matches!(
            failure,
            CaptionChunkFailure::Transient { code: Some(code), .. }
                if code == "captions-realtime-unavailable"
        ));
    }

    #[test]
    fn realtime_kill_switch_remains_eligible_for_chunk_fallback() {
        let failure = classify_caption_failure(
            503,
            "captions-realtime-disabled".to_string(),
            "Streaming captions are temporarily disabled; chunked captions remain available."
                .to_string(),
        );
        assert!(matches!(
            failure,
            CaptionChunkFailure::Transient { code: Some(code), .. }
                if code == "captions-realtime-disabled"
        ));
    }

    #[test]
    fn streaming_token_parses_the_transcription_contract() {
        let token: CaptionRealtimeToken = serde_json::from_value(serde_json::json!({
            "token": "vcst_test",
            "url": "wss://gateway.test/v4/ai/transcription-model?ai-model-id=spacexai%2Fgrok-stt",
            "model": "spacexai/grok-stt",
            "expiresAt": null,
            "quotaEnforced": true,
            "remainingSeconds": 1200,
            "transport": "transcription",
            "subprotocols": ["ai-gateway-transcription.v1", "ai-gateway-auth.vcst_test"],
            "inputAudioFormat": { "type": "audio/pcm", "rate": 24000 },
            "providerOptions": { "openai": { "streaming": { "delay": "low" } } },
            "leaseId": "lease-1",
            "leaseSeconds": 600
        }))
        .expect("streaming token");
        assert!(token.speaks_streaming_transcription());
        assert_eq!(token.input_rate(), 24_000);
        assert!(token.input_is_pcm());
        assert_eq!(token.subprotocols.len(), 2);
        assert_eq!(token.lease_id.as_deref(), Some("lease-1"));
        assert_eq!(token.lease_seconds, Some(600));
        assert_eq!(
            token.provider_options.as_ref().unwrap()["openai"]["streaming"]["delay"],
            "low"
        );
    }

    #[test]
    fn voice_dialect_token_is_not_a_streaming_transcription_token() {
        let token: CaptionRealtimeToken = serde_json::from_value(serde_json::json!({
            "token": "secret",
            "url": "wss://gateway.test/v4/ai/realtime-model?ai-model-id=x",
            "model": "xai/grok-voice-think-fast-1.0",
            "expiresAt": 1
        }))
        .expect("legacy token");
        assert!(!token.speaks_streaming_transcription());
        assert_eq!(token.input_rate(), 16_000);
        assert!(token.input_is_pcm());
        let mulaw: CaptionRealtimeToken = serde_json::from_value(serde_json::json!({
            "token": "t", "url": "u", "model": "m", "transport": "transcription",
            "inputAudioFormat": { "type": "audio/pcmu", "rate": 8000 }
        }))
        .unwrap();
        assert!(!mulaw.input_is_pcm());
        assert!(token.lease_id.is_none());
    }

    #[test]
    fn lease_settlement_rounds_up_and_never_goes_negative() {
        let body = caption_lease_settlement_body("session-12345678", "lease-1", 12.2);
        assert_eq!(body["durationSeconds"], 13);
        assert_eq!(body["leaseId"], "lease-1");
        assert_eq!(body["sessionClientId"], "session-12345678");
        assert_eq!(
            caption_lease_settlement_body("s", "l", -4.0)["durationSeconds"],
            0
        );
        assert_eq!(
            caption_lease_settlement_body("s", "l", f64::NAN)["durationSeconds"],
            0
        );
    }

    #[test]
    fn listen_allowance_failures_are_terminal_and_listen_scoped() {
        for (status, code) in [
            (429, "listen-monthly-quota-exhausted"),
            (503, "listen-disabled"),
        ] {
            let failure = classify_caption_failure(status, code.to_string(), "no".to_string());
            assert!(
                matches!(&failure, CaptionChunkFailure::Terminal { code: got, .. } if got == code),
                "{code} must end the listen intent instead of retrying forever"
            );
            assert!(is_listen_block_code(code));
        }
        assert!(!is_listen_block_code("captions-monthly-quota-exhausted"));
        assert!(!is_listen_block_code("cloud-ai-premium-required"));
        assert_eq!(CaptionChunkPurpose::Captions.as_str(), "captions");
        assert_eq!(CaptionChunkPurpose::Listen.as_str(), "listen");
    }

    #[test]
    fn cohost_failures_classify_by_envelope_code_then_status() {
        use CohostApiErrorKind as Kind;
        let cases: Vec<(u16, &str, Option<&str>, Kind, CohostReason)> = vec![
            (
                401,
                "unauthorized",
                None,
                Kind::Unauthorized,
                CohostReason::SessionExpired,
            ),
            (
                403,
                "premium-required",
                None,
                Kind::PremiumRequired,
                CohostReason::PremiumRequired,
            ),
            (
                400,
                "consent-required",
                None,
                Kind::ConsentRequired,
                CohostReason::ConsentRequired,
            ),
            (
                400,
                "prompt-version-unsupported",
                None,
                Kind::PromptVersionUnsupported,
                CohostReason::ServerUnconfigured,
            ),
            (
                400,
                "invalid-request",
                None,
                Kind::InvalidRequest,
                CohostReason::GatewayError,
            ),
            (
                429,
                "quota-exhausted",
                Some("120"),
                Kind::QuotaExhausted {
                    retry_after: Some(std::time::Duration::from_secs(120)),
                },
                CohostReason::QuotaExhausted,
            ),
            (
                429,
                "unknown",
                Some("Wed, 21 Oct 2026 07:28:00 GMT"),
                Kind::QuotaExhausted { retry_after: None },
                CohostReason::QuotaExhausted,
            ),
            (
                503,
                "ai-gateway-not-configured",
                None,
                Kind::ServerUnconfigured,
                CohostReason::ServerUnconfigured,
            ),
            (
                503,
                "cohost-disabled",
                None,
                Kind::ServerUnconfigured,
                CohostReason::ServerUnconfigured,
            ),
            (
                502,
                "ai-gateway-error",
                None,
                Kind::GatewayError,
                CohostReason::GatewayError,
            ),
            (
                500,
                "unknown",
                None,
                Kind::GatewayError,
                CohostReason::GatewayError,
            ),
            // Ops blocklist: any unknown 403 code is the premium-required class.
            (
                403,
                "ai-user-disabled",
                None,
                Kind::PremiumRequired,
                CohostReason::PremiumRequired,
            ),
            // Status-only fallbacks when the envelope carries no known code.
            (
                401,
                "unknown",
                None,
                Kind::Unauthorized,
                CohostReason::SessionExpired,
            ),
            (
                403,
                "unknown",
                None,
                Kind::PremiumRequired,
                CohostReason::PremiumRequired,
            ),
        ];
        for (status, code, retry_after, kind, reason) in cases {
            let actual = classify_cohost_failure(status, code, "m".to_string(), retry_after);
            assert_eq!(actual.kind, kind, "{status} {code}");
            assert_eq!(actual.reason(), reason, "{status} {code}");
            // The server's own words survive classification verbatim: the
            // raw envelope code (even when the class came from the status),
            // the message, and the HTTP status.
            assert_eq!(
                actual.detail,
                CohostErrorDetail {
                    code: code.to_string(),
                    message: "m".to_string(),
                    status: Some(status),
                },
                "{status} {code}"
            );
            assert_eq!(actual.message(), "m");
        }
        assert_eq!(
            parse_retry_after_seconds(Some(" 42 ")),
            Some(std::time::Duration::from_secs(42))
        );
        assert_eq!(parse_retry_after_seconds(Some("soon")), None);
        assert_eq!(parse_retry_after_seconds(None), None);
    }

    #[test]
    fn cohost_error_envelope_parse_keeps_code_and_message_with_honest_fallbacks() {
        // The 2026-08-23 incident shape: web mis-parsed the gateway reply and
        // answered 502 with this envelope; the desktop must carry both parts.
        assert_eq!(
            parse_error_envelope(
                r#"{"error":{"code":"ai-gateway-error","message":"The Sidekick tick failed on every configured model."}}"#
            ),
            (
                "ai-gateway-error".to_string(),
                "The Sidekick tick failed on every configured model.".to_string()
            )
        );
        assert_eq!(
            parse_error_envelope(
                r#"{"error":{"code":"quota-exhausted","message":"  Try later. "}}"#
            ),
            ("quota-exhausted".to_string(), "Try later.".to_string())
        );
        // Missing or blank parts fall back one at a time.
        assert_eq!(
            parse_error_envelope(r#"{"error":{"code":"ai-gateway-error"}}"#),
            ("ai-gateway-error".to_string(), "request failed".to_string())
        );
        assert_eq!(
            parse_error_envelope(r#"{"error":{"code":"  ","message":"Upstream exploded."}}"#),
            ("unknown".to_string(), "Upstream exploded.".to_string())
        );
        assert_eq!(
            parse_error_envelope(r#"{"error":{"message":""}}"#),
            ("unknown".to_string(), "request failed".to_string())
        );
        // Not the envelope at all: a proxy HTML page, an empty body, other JSON.
        for body in ["<html>502 Bad Gateway</html>", "", r#"{"ok":false}"#, "[]"] {
            assert_eq!(
                parse_error_envelope(body),
                ("unknown".to_string(), "request failed".to_string()),
                "{body:?}"
            );
        }
    }

    #[test]
    fn cohost_desktop_side_failures_carry_their_own_detail_codes() {
        let network = CohostApiError::network("Could not reach Sidekick: dns");
        assert_eq!(network.kind, CohostApiErrorKind::Network);
        assert_eq!(network.reason(), CohostReason::Network);
        assert_eq!(network.detail.code, COHOST_DETAIL_CODE_NETWORK);
        assert_eq!(network.detail.status, None);

        let timeout = CohostApiError::timeout("Sidekick did not answer within 12 s.");
        assert_eq!(timeout.kind, CohostApiErrorKind::Network);
        assert_eq!(timeout.reason(), CohostReason::Network);
        assert_eq!(timeout.detail.code, COHOST_DETAIL_CODE_TIMEOUT);
        assert_eq!(timeout.detail.status, None);
        assert_eq!(timeout.message(), "Sidekick did not answer within 12 s.");

        let malformed =
            CohostApiError::malformed_response(200, "Could not read Sidekick's response: EOF");
        assert_eq!(malformed.kind, CohostApiErrorKind::MalformedResponse);
        assert_eq!(malformed.reason(), CohostReason::GatewayError);
        assert_eq!(malformed.detail.code, COHOST_DETAIL_CODE_MALFORMED_RESPONSE);
        assert_eq!(malformed.detail.status, Some(200));
    }

    #[test]
    fn cohost_spotlight_wire_shapes_match_the_route_and_tolerate_bad_items() {
        // Request: camelCase keys, optional candidate extras absent (never
        // null) so the zod schema on the server accepts the body verbatim.
        let request = CohostSpotlightRequest {
            client_version: "videorc-desktop/0.9.108".to_string(),
            session_client_id: "session-1".to_string(),
            consent_to_process_chat: true,
            transcript: "so about the keyboard".to_string(),
            seq: 3,
            candidates: vec![
                CohostSpotlightCandidate {
                    id: "m-1".to_string(),
                    text: "what keyboard is that".to_string(),
                    author: "Viewer".to_string(),
                    roles: Some(vec!["mod".to_string()]),
                    at: "2026-08-22T10:00:00Z".to_string(),
                    question_id: Some("q-1".to_string()),
                    question_text: Some("What keyboard is that?".to_string()),
                },
                CohostSpotlightCandidate {
                    id: "m-2".to_string(),
                    text: "lol".to_string(),
                    author: "Other".to_string(),
                    roles: None,
                    at: "2026-08-22T10:00:01Z".to_string(),
                    question_id: None,
                    question_text: None,
                },
            ],
        };
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "clientVersion": "videorc-desktop/0.9.108",
                "sessionClientId": "session-1",
                "consentToProcessChat": true,
                "transcript": "so about the keyboard",
                "seq": 3,
                "candidates": [
                    {
                        "id": "m-1",
                        "text": "what keyboard is that",
                        "author": "Viewer",
                        "roles": ["mod"],
                        "at": "2026-08-22T10:00:00Z",
                        "questionId": "q-1",
                        "questionText": "What keyboard is that?"
                    },
                    {
                        "id": "m-2",
                        "text": "lol",
                        "author": "Other",
                        "at": "2026-08-22T10:00:01Z"
                    }
                ]
            })
        );
        let round_trip: CohostSpotlightRequest = serde_json::from_value(json).unwrap();
        assert_eq!(round_trip, request);

        // Response: raw probabilities, `answered`/`questionId` optional, an
        // unreadable item skipped, unknown keys ignored, `matches` missing
        // reads as empty.
        let response: CohostSpotlightResponse = serde_json::from_value(serde_json::json!({
            "seq": 3,
            "matches": [
                { "messageId": "m-1", "questionId": "q-1", "about": 0.9, "answered": 0.85 },
                { "messageId": "m-2", "about": 0.1, "extra": true },
                { "about": 0.5 },
                null
            ],
            "usage": { "inputTokens": 120, "outputTokens": 4, "model": "jev" },
            "future": 1
        }))
        .unwrap();
        assert_eq!(response.seq, 3);
        assert_eq!(response.matches.len(), 2);
        assert_eq!(response.matches[0].question_id.as_deref(), Some("q-1"));
        assert_eq!(response.matches[0].answered, Some(0.85));
        assert_eq!(response.matches[1].answered, None);
        assert_eq!(
            response.usage.as_ref().map(|usage| usage.model.as_str()),
            Some("jev")
        );
        let empty: CohostSpotlightResponse = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(empty, CohostSpotlightResponse::default());
        assert_eq!(COHOST_SPOTLIGHT_TIMEOUT, std::time::Duration::from_secs(3));
        assert_eq!(COHOST_SPOTLIGHT_PATH, "/api/ai/cohost/spotlight");
        assert_eq!(COHOST_SPOTLIGHT_MAX_BODY_BYTES, 32 * 1024);
        // The route's own codes classify by status when the code is new to
        // the tick's table: the lane reads the code itself for its breaker.
        let disabled = classify_cohost_failure(503, "spotlight-disabled", "off".to_string(), None);
        assert_eq!(disabled.kind, CohostApiErrorKind::ServerUnconfigured);
        assert_eq!(disabled.detail.code, "spotlight-disabled");
        let timeout = classify_cohost_failure(504, "judge-timeout", "slow".to_string(), None);
        assert_eq!(timeout.kind, CohostApiErrorKind::GatewayError);
        assert_eq!(timeout.detail.status, Some(504));
    }

    #[test]
    fn cohost_tick_response_tolerates_missing_optional_fields() {
        let response: CohostTickResponse = serde_json::from_str(
            r#"{"promptVersion":1,"questions":[{"id":"q_1","text":"What keyboard?"}],"mood":"calm"}"#,
        )
        .unwrap();
        assert_eq!(response.questions.len(), 1);
        assert_eq!(response.questions[0].priority, CohostPriority::Normal);
        assert!(response.questions[0].message_ids.is_empty());
        assert_eq!(response.mood, Some(CohostMood::Calm));
        assert!(response.resolved.is_empty());
        assert!(response.flags.is_empty());
        assert!(response.usage.is_none());
    }

    // --- Buddy command parser (plan 140 S8) ---

    fn command_candidate(id: &str, author: &str, text: &str) -> CohostCommandCandidate {
        CohostCommandCandidate {
            id: id.to_string(),
            author: author.to_string(),
            text: text.to_string(),
            at: "2026-10-04T12:00:00Z".to_string(),
        }
    }

    #[test]
    fn cohost_command_requests_are_shaped_to_the_route_limits() {
        let long_author = "a".repeat(130);
        let long_text = format!("  {}  ", "t".repeat(600));
        let mut candidates = vec![
            command_candidate(" m-1 ", &long_author, &long_text),
            command_candidate("m-2", "   ", "hello"),
            command_candidate("m-3", "ada", "   "),
            CohostCommandCandidate {
                at: "yesterday".to_string(),
                ..command_candidate("m-4", "ada", "hi")
            },
            command_candidate(&"x".repeat(201), "ada", "hi"),
            command_candidate("m-1", "dupe", "again"),
        ];
        for index in 5..30 {
            candidates.push(command_candidate(
                &format!("m-{index}"),
                "viewer",
                "comment",
            ));
        }
        let request = CohostCommandRequest::shaped(
            "videorc-desktop/0.9.130",
            "session-1",
            12,
            &format!("  buddy {}", "u".repeat(400)),
            Some("m-29"),
            candidates,
        )
        .expect("a request");
        assert_eq!(request.utterance.encode_utf16().count(), 300);
        assert!(request.utterance.starts_with("buddy "));
        assert!(request.consent_to_process_chat);
        assert_eq!(request.seq, 12);
        assert_eq!(request.candidates.len(), 20);
        assert_eq!(request.candidates[0].id, "m-1");
        assert_eq!(request.candidates[0].author.len(), 120);
        assert_eq!(request.candidates[0].text, "t".repeat(500));
        assert_eq!(request.candidates[1].author, "Viewer");
        // Empty text, an unreadable time, an overlong id and a repeat are gone.
        assert!(
            request
                .candidates
                .iter()
                .all(|candidate| !["m-3", "m-4"].contains(&candidate.id.as_str())
                    && candidate.id.len() <= 200)
        );
        assert_eq!(
            request
                .candidates
                .iter()
                .filter(|candidate| candidate.id == "m-1")
                .count(),
            1
        );
        // The focus fell outside the newest 20: it takes the last place.
        assert_eq!(request.focus_message_id.as_deref(), Some("m-29"));
        assert_eq!(request.candidates[19].id, "m-29");
        assert_eq!(request.candidates[18].id, "m-21");
        assert_eq!(request.validate(), Ok(()));

        // Wire shape: camelCase, no focus key when there is none.
        let plain = CohostCommandRequest::shaped(
            "videorc-desktop/0.9.130",
            "session-1",
            3,
            "buddy show that",
            Some("not-a-candidate"),
            vec![command_candidate("m-1", "ada", "hi")],
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(&plain).unwrap(),
            serde_json::json!({
                "clientVersion": "videorc-desktop/0.9.130",
                "sessionClientId": "session-1",
                "consentToProcessChat": true,
                "seq": 3,
                "utterance": "buddy show that",
                "candidates": [
                    { "id": "m-1", "author": "ada", "text": "hi", "at": "2026-10-04T12:00:00Z" }
                ]
            })
        );

        // Nothing worth sending.
        assert_eq!(
            CohostCommandRequest::shaped(
                "v",
                "s",
                1,
                "   ",
                None,
                vec![command_candidate("m-1", "ada", "hi")]
            ),
            None
        );
        assert_eq!(
            CohostCommandRequest::shaped(
                "v",
                "s",
                1,
                "buddy",
                None,
                vec![command_candidate("m-1", "ada", " ")]
            ),
            None
        );

        // Wide text: the oldest non-focus candidates go until the body fits.
        let wide = "€".repeat(500);
        let mut many: Vec<CohostCommandCandidate> = (0..20)
            .map(|index| command_candidate(&format!("w-{index}"), "viewer", &wide))
            .collect();
        many[19].id = "focus".to_string();
        let fitted = CohostCommandRequest::shaped("v", "s", 1, "buddy", Some("focus"), many)
            .expect("a request");
        assert!(serde_json::to_vec(&fitted).unwrap().len() <= COHOST_COMMAND_MAX_BODY_BYTES);
        assert!(fitted.candidates.len() < 20);
        assert_eq!(fitted.candidates[0].id, "w-0");
        assert_eq!(fitted.candidates.last().unwrap().id, "focus");
        assert_eq!(fitted.validate(), Ok(()));

        // The client's own check refuses anything out of shape.
        let mut broken = plain.clone();
        broken.candidates[0].text = "t".repeat(501);
        assert!(broken.validate().is_err());
        let mut broken = plain.clone();
        broken.focus_message_id = Some("elsewhere".to_string());
        assert!(broken.validate().is_err());
        let mut broken = plain;
        broken
            .candidates
            .push(command_candidate("m-1", "ada", "again"));
        assert!(broken.validate().is_err());
        assert_eq!(
            COHOST_COMMAND_TIMEOUT,
            std::time::Duration::from_millis(2_500)
        );
        assert_eq!(COHOST_COMMAND_PATH, "/api/ai/cohost/command");
    }

    #[test]
    fn cohost_command_responses_read_open() {
        let response: CohostCommandResponse = serde_json::from_value(serde_json::json!({
            "seq": 12,
            "intent": {
                "choice": "highlight",
                "probabilities": { "highlight": 0.91, "remove": 0.02, "clear": 0.01, "none": 0.06 },
                "rationale": "newer field"
            },
            "targets": [
                { "messageId": "m1", "probability": 0.88, "extra": true },
                { "probability": 0.5 },
                null,
                { "messageId": "m2", "probability": 0.1 }
            ],
            "usage": { "inputTokens": 310, "model": "jev", "outputTokens": 6, "cost": 0.001 },
            "future": { "anything": 1 }
        }))
        .unwrap();
        assert_eq!(response.seq, 12);
        assert_eq!(response.intent.choice, "highlight");
        assert_eq!(response.intent.probabilities.of("highlight"), 0.91);
        assert_eq!(response.intent.probabilities.of("none"), 0.06);
        assert_eq!(response.intent.probabilities.of("dance"), 0.0);
        assert_eq!(
            response.targets,
            vec![
                CohostCommandTarget {
                    message_id: "m1".to_string(),
                    probability: 0.88
                },
                CohostCommandTarget {
                    message_id: "m2".to_string(),
                    probability: 0.1
                },
            ]
        );
        // A newer choice and missing keys never fail the body.
        let odd: CohostCommandResponse = serde_json::from_value(serde_json::json!({
            "seq": 1,
            "intent": { "choice": "mute" }
        }))
        .unwrap();
        assert_eq!(odd.intent.choice, "mute");
        assert!(odd.targets.is_empty());
        let empty: CohostCommandResponse = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(empty, CohostCommandResponse::default());
    }

    /// A fake web for one show's fenced routes: every request is noted with
    /// the epoch it carried; a write with no epoch is refused as the web
    /// refuses it (`cloud-controller-required`).
    type SeenFenced = std::sync::Arc<std::sync::Mutex<Vec<(String, Option<String>)>>>;

    async fn spawn_fenced_web(seen: SeenFenced) -> VideorcApiClient {
        async fn answer(
            seen: SeenFenced,
            method: axum::http::Method,
            uri: axum::http::Uri,
            headers: axum::http::HeaderMap,
        ) -> axum::response::Response {
            use axum::response::IntoResponse;
            let epoch = headers
                .get(crate::cloud_controller::CONTROLLER_EPOCH_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            seen.lock()
                .unwrap()
                .push((uri.path().to_string(), epoch.clone()));
            // Reads are open, as the show's state is to the launch check.
            match epoch.or((method == axum::http::Method::GET).then(String::new)) {
                Some(_) => axum::Json(serde_json::json!({ "claimed": true })).into_response(),
                None => (
                    axum::http::StatusCode::CONFLICT,
                    axum::Json(serde_json::json!({
                        "error": { "code": "cloud-controller-required", "message": "No controller." }
                    })),
                )
                    .into_response(),
            }
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = axum::Router::new()
            .fallback(move |method, uri, headers| answer(seen.clone(), method, uri, headers));
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        VideorcApiClient::for_base_url(format!("http://{address}"))
    }

    const FENCED_SHOW: &str = "sh_fenced";
    const FENCED_EFFECTS: &str = "/api/cloud/shows/sh_fenced/effects";

    fn effects_request(client: &VideorcApiClient) -> reqwest::RequestBuilder {
        client
            .http
            .post(client.endpoint(FENCED_EFFECTS))
            .json(&serde_json::json!({ "intervalId": "iv_1", "effect": "discord-announce" }))
    }

    /// The epoch a restarted process holds: none until its claim answers.
    fn held_epoch() -> (
        std::sync::Arc<std::sync::atomic::AtomicU64>,
        impl Fn(&str) -> Option<u64> + Send + Sync + 'static,
    ) {
        let held = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let read = held.clone();
        (held, move |_: &str| {
            Some(read.load(std::sync::atomic::Ordering::SeqCst)).filter(|epoch| *epoch > 0)
        })
    }

    #[tokio::test]
    async fn after_a_restart_no_fenced_write_goes_out_before_the_kept_epoch_is_renewed() {
        let seen = SeenFenced::default();
        let client = spawn_fenced_web(seen.clone()).await;
        let gate = std::sync::Arc::new(crate::cloud_controller::RenewalGate::new());
        let (held, epoch_for) = held_epoch();
        // A restarted process: a kept record, nothing held yet.
        gate.expect(FENCED_SHOW);
        let sent = tokio::spawn({
            let (gate, request) = (gate.clone(), effects_request(&client));
            async move {
                cloud_send_fenced(
                    request,
                    FENCED_EFFECTS,
                    std::time::Duration::from_secs(5),
                    &gate,
                    &epoch_for,
                )
                .await
                .map(|response| response.status().as_u16())
                .map_err(|(error, _)| error.to_string())
            }
        });
        // A read of the same show is not held back: the launch check reads
        // the show's state before it claims.
        let read = cloud_send_fenced(
            client
                .http
                .get(client.endpoint("/api/cloud/shows/sh_fenced/state")),
            "/api/cloud/shows/sh_fenced/state",
            std::time::Duration::from_secs(5),
            &gate,
            &|_: &str| None,
        )
        .await;
        assert!(
            read.is_ok(),
            "a read is answered while the claim is awaited"
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(
            *seen.lock().unwrap(),
            vec![("/api/cloud/shows/sh_fenced/state".to_string(), None)],
            "the write is still waiting for the renewal"
        );
        assert!(!sent.is_finished());
        // The renewal answers: the epoch is held, then the claim settles.
        held.store(1, std::sync::atomic::Ordering::SeqCst);
        gate.settle(FENCED_SHOW);
        assert_eq!(sent.await.unwrap(), Ok(200));
        assert_eq!(
            seen.lock().unwrap().last().cloned(),
            Some((FENCED_EFFECTS.to_string(), Some("1".to_string()))),
            "sent once, with the renewed epoch"
        );
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_request_refused_for_its_missing_epoch_is_sent_once_more_after_the_renewal() {
        let seen = SeenFenced::default();
        let client = spawn_fenced_web(seen.clone()).await;
        let gate = crate::cloud_controller::RenewalGate::new();
        // The request goes out with no epoch (no claim was awaited yet) and
        // the renewal lands while it is in the air.
        let calls = std::sync::atomic::AtomicU64::new(0);
        let epoch_for =
            |_: &str| (calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0).then_some(4);
        let response = cloud_send_fenced(
            effects_request(&client),
            FENCED_EFFECTS,
            std::time::Duration::from_secs(5),
            &gate,
            &epoch_for,
        )
        .await
        .map_err(|(error, _)| error.to_string())
        .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                (FENCED_EFFECTS.to_string(), None),
                (FENCED_EFFECTS.to_string(), Some("4".to_string())),
            ]
        );
    }

    #[tokio::test]
    async fn a_refusal_is_final_when_the_renewal_failed_and_is_never_sent_a_third_time() {
        let seen = SeenFenced::default();
        let client = spawn_fenced_web(seen.clone()).await;
        let gate = crate::cloud_controller::RenewalGate::new();
        // The claim failed: nothing is ever held. One request, one refusal.
        let refused = cloud_send_fenced(
            effects_request(&client),
            FENCED_EFFECTS,
            std::time::Duration::from_secs(5),
            &gate,
            &|_: &str| None,
        )
        .await
        .map(|response| response.status().as_u16())
        .map_err(|(error, _)| crate::cloud_controller::status_of(&error));
        assert_eq!(refused, Err(409));
        assert_eq!(seen.lock().unwrap().len(), 1);

        // A claim that settles with nothing held (refused, signed out, the
        // web down) lets the waiting write go: it is refused, not stuck.
        gate.expect(FENCED_SHOW);
        let gate = std::sync::Arc::new(gate);
        let sent = tokio::spawn({
            let (gate, request) = (gate.clone(), effects_request(&client));
            async move {
                cloud_send_fenced(
                    request,
                    FENCED_EFFECTS,
                    std::time::Duration::from_secs(5),
                    &gate,
                    &|_: &str| None,
                )
                .await
                .map(|response| response.status().as_u16())
                .map_err(|(error, _)| crate::cloud_controller::status_of(&error))
            }
        });
        gate.settle(FENCED_SHOW);
        assert_eq!(sent.await.unwrap(), Err(409));
        assert_eq!(seen.lock().unwrap().len(), 2, "never sent a third time");
    }

    #[allow(clippy::type_complexity)]
    async fn spawn_command_server(
        status: axum::http::StatusCode,
        headers: Vec<(&'static str, &'static str)>,
        body: serde_json::Value,
        delay: std::time::Duration,
        seen: SeenCommands,
    ) -> VideorcApiClient {
        use axum::response::IntoResponse;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = axum::Router::new().route(
            COHOST_COMMAND_PATH,
            axum::routing::post(
                move |request_headers: axum::http::HeaderMap,
                      axum::Json(request): axum::Json<serde_json::Value>| {
                    let headers = headers.clone();
                    let body = body.clone();
                    let seen = seen.clone();
                    async move {
                        seen.lock().unwrap().push((
                            request_headers
                                .get(axum::http::header::AUTHORIZATION)
                                .and_then(|value| value.to_str().ok())
                                .map(str::to_string),
                            request,
                        ));
                        tokio::time::sleep(delay).await;
                        let mut response = (status, axum::Json(body)).into_response();
                        for (name, value) in headers {
                            response
                                .headers_mut()
                                .insert(name, axum::http::HeaderValue::from_static(value));
                        }
                        response
                    }
                },
            ),
        );
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        VideorcApiClient {
            base_url: format!("http://{address}"),
            http: reqwest::Client::new(),
        }
    }

    fn command_request() -> CohostCommandRequest {
        CohostCommandRequest::shaped(
            "videorc-desktop/0.9.130",
            "session-1",
            12,
            "buddy show what coders x asked",
            Some("m1"),
            vec![command_candidate(
                "m1",
                "coders_x",
                "how do lifetimes work?",
            )],
        )
        .unwrap()
    }

    #[tokio::test]
    async fn cohost_command_client_sends_bearer_json_and_reads_the_answer() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let client = spawn_command_server(
            axum::http::StatusCode::OK,
            Vec::new(),
            serde_json::json!({
                "seq": 12,
                "intent": { "choice": "highlight", "probabilities": { "highlight": 0.9, "remove": 0.0, "clear": 0.0, "none": 0.1 } },
                "targets": [{ "messageId": "m1", "probability": 0.8 }],
                "usage": { "inputTokens": 1, "model": "jev", "outputTokens": 1 }
            }),
            std::time::Duration::ZERO,
            seen.clone(),
        )
        .await;
        let request = command_request();
        let response = client
            .post_cohost_command("token-1", &request)
            .await
            .unwrap();
        assert_eq!(response.seq, 12);
        assert_eq!(response.targets[0].message_id, "m1");
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0.as_deref(), Some("Bearer token-1"));
        assert_eq!(seen[0].1, serde_json::to_value(&request).unwrap());
        assert_eq!(seen[0].1["focusMessageId"], "m1");
    }

    #[tokio::test]
    async fn cohost_command_client_maps_429_timeouts_and_refuses_bad_requests_unsent() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let quota = spawn_command_server(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            vec![("retry-after", "120")],
            serde_json::json!({ "error": { "code": "quota-exhausted", "message": "Daily limit reached." } }),
            std::time::Duration::ZERO,
            seen.clone(),
        )
        .await;
        let error = quota
            .post_cohost_command("token", &command_request())
            .await
            .unwrap_err();
        assert_eq!(
            error.kind,
            CohostApiErrorKind::QuotaExhausted {
                retry_after: Some(std::time::Duration::from_secs(120))
            }
        );
        assert_eq!(error.detail.status, Some(429));

        let disabled = spawn_command_server(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            Vec::new(),
            serde_json::json!({ "error": { "code": "command-disabled", "message": "Off." } }),
            std::time::Duration::ZERO,
            seen.clone(),
        )
        .await;
        let error = disabled
            .post_cohost_command("token", &command_request())
            .await
            .unwrap_err();
        assert_eq!(error.kind, CohostApiErrorKind::ServerUnconfigured);
        assert_eq!(error.detail.code, "command-disabled");

        let slow = spawn_command_server(
            axum::http::StatusCode::OK,
            Vec::new(),
            serde_json::json!({}),
            std::time::Duration::from_secs(5),
            seen.clone(),
        )
        .await;
        let error = slow
            .post_cohost_command_within(
                "token",
                &command_request(),
                std::time::Duration::from_millis(200),
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind, CohostApiErrorKind::Network);
        assert_eq!(error.detail.code, COHOST_DETAIL_CODE_TIMEOUT);

        let before = seen.lock().unwrap().len();
        let mut bad = command_request();
        bad.utterance = String::new();
        let error = quota.post_cohost_command("token", &bad).await.unwrap_err();
        assert_eq!(error.kind, CohostApiErrorKind::InvalidRequest);
        assert_eq!(seen.lock().unwrap().len(), before, "nothing was sent");
    }

    /// Plan 191: every `new()` shares one `reqwest::Client`, so a Buddy tick
    /// rides the connection the previous request opened instead of paying a
    /// fresh TCP + TLS handshake. It is the only test in this module that
    /// calls `new()`, so no sibling test races it to the first build.
    #[tokio::test]
    async fn new_clients_share_one_http_client_and_its_connections() {
        use std::sync::atomic::Ordering;

        // Other tests in this binary may have built the shared client first,
        // so this counts builds across these calls rather than expecting 1.
        let mut first = VideorcApiClient::new().expect("first client");
        let builds = SHARED_HTTP_BUILDS.load(Ordering::SeqCst);
        assert!(builds >= 1, "new() built or reused the shared client");
        let mut second = VideorcApiClient::new().expect("second client");
        for _ in 0..32 {
            VideorcApiClient::new().expect("another client");
        }
        assert_eq!(
            SHARED_HTTP_BUILDS.load(Ordering::SeqCst),
            builds,
            "new() must reuse the shared HTTP client, not build another"
        );

        // One pool: the second client's request reuses the first's connection.
        let peers = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = peers.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = axum::Router::new().route(
            "/ping",
            axum::routing::get(
                move |axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<
                    std::net::SocketAddr,
                >| {
                    let seen = seen.clone();
                    async move {
                        seen.lock().unwrap().push(peer);
                        "ok"
                    }
                },
            ),
        );
        tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        });
        first.base_url = format!("http://{address}");
        second.base_url = first.base_url.clone();
        for client in [&first, &second] {
            let body = client
                .http
                .get(client.endpoint("/ping"))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            assert_eq!(body, "ok");
            // Give the finished connection a moment to return to the pool.
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let peers = peers.lock().unwrap();
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0], peers[1], "both requests used one TCP connection");
    }
}
