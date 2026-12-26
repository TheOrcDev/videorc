//! Follower and subscriber counts for the Stream Manager (plan 055, S3).
//!
//! While a stream session runs, one task per live platform reads the
//! channel's audience total every ~2 minutes: Twitch followers, X followers,
//! and YouTube subscribers (only where YouTube OAuth is enabled). The first
//! reading is the session baseline, so the window can say "+12 this stream".
//! Each reading updates [`AudienceHub`], which emits `stream.audience` with
//! every platform, the same one-total discipline as `viewer_stats` (B1).
//!
//! Failure discipline, as for viewers: a failed read is a missing datum.
//! Errors back off to 10 minutes and never touch chat or the stream. A count
//! is never invented: a platform that cannot report says why instead
//! (`capability`), and the UI hides the number.
//!
//! YouTube reads cost quota (plan 094): while the shared quota breaker is set
//! the YouTube task parks without a request and resumes when it clears, and a
//! `quotaExceeded` answer is a pause, never "Reconnect YouTube".

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::sleep;

use crate::protocol::HealthLevel;
use crate::state::AppState;
use crate::streaming::StreamPlatform;

pub const YOUTUBE_AUDIENCE_POLL_INTERVAL: Duration = Duration::from_secs(300);
pub const AUDIENCE_POLL_INTERVAL: Duration = Duration::from_secs(120);
/// First retry after a failed read; doubles up to [`AUDIENCE_MAX_BACKOFF`].
pub const AUDIENCE_FIRST_BACKOFF: Duration = Duration::from_secs(240);
pub const AUDIENCE_MAX_BACKOFF: Duration = Duration::from_secs(600);
pub const AUDIENCE_LOG_CODE: &str = "stream-audience";

const TWITCH_API_BASE: &str = "https://api.twitch.tv/helix";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AudienceMetric {
    Followers,
    Subscribers,
}

impl AudienceMetric {
    pub fn for_platform(platform: StreamPlatform) -> Self {
        if platform == StreamPlatform::Youtube {
            Self::Subscribers
        } else {
            Self::Followers
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AudienceCapability {
    /// Registered, not read yet.
    Pending,
    Available,
    /// The channel hides its count (YouTube `hiddenSubscriberCount`).
    Hidden,
    /// The platform refused the token even after a refresh.
    NeedsReconnect,
    /// This build or account cannot read it; `message` says why.
    Unavailable,
    /// No total exists; `delta` counts follow events since the session
    /// started (Kick, plan 063 S6).
    DeltaOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformAudience {
    pub platform: StreamPlatform,
    pub metric: AudienceMetric,
    pub capability: AudienceCapability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// The first reading this session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<u64>,
    /// `total - baseline`; negative when people unfollowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<i64>,
    /// When `total` was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Twitch only, with the opt-in `channel:read:subscriptions` (S6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscribers: Option<u64>,
    /// Twitch sub points (a Tier 1 sub is 1, Tier 2 is 2, Tier 3 is 6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscriber_points: Option<u64>,
    /// Twitch only: whether the account granted the opt-in scopes for
    /// follow alerts and the sub count (S6). The window offers the
    /// reconnect when this is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience_scopes: Option<bool>,
    /// Twitch only: whether the account granted the opt-in scopes for
    /// Power-ups and channel point redemptions in Activity (plan 162). The
    /// window offers the reconnect when this is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bits_points_scopes: Option<bool>,
    /// Followers gained this stream, one entry per read that rose above the
    /// session's highest total, oldest first. Only the Electron app's
    /// Activity reads them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follower_gains: Vec<FollowerGain>,
    /// Since when a follow event subscription has been naming each new
    /// follower this session (Twitch `channel.follow`, X `follow.follow`;
    /// plan 071). Absent while no follow subscription is live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named_follows_since: Option<String>,
    /// When that subscription stopped (the connector failed or lost it):
    /// gains read from then on are unnamed again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named_follows_until: Option<String>,
}

/// New followers seen by one read (`at` is the read time).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowerGain {
    pub at: String,
    pub count: u64,
}

/// Gains kept per platform; the oldest drop first.
pub const MAX_FOLLOWER_GAINS: usize = 100;

/// Twitch `Get Broadcaster Subscriptions` totals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubscriberCount {
    pub total: u64,
    pub points: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudienceSnapshot {
    pub session_id: String,
    pub platforms: Vec<PlatformAudience>,
    pub updated_at: String,
}

/// One read's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudienceReading {
    Count(u64),
    Hidden,
    NeedsReconnect(String),
    Unavailable(String),
    /// The platform has no total; follow events feed `delta` instead.
    DeltaOnly,
    /// Transient: keep the last total and retry with backoff.
    Failed(String),
    /// The shared YouTube quota is used up (plan 094): the task parks until
    /// the breaker clears. Not a reconnect, not a transient failure.
    QuotaPaused(String),
}

impl AudienceReading {
    fn next_delay_for(
        &self,
        platform: StreamPlatform,
        previous_backoff: Option<Duration>,
    ) -> Duration {
        if platform == StreamPlatform::Youtube && matches!(self, Self::Count(_)) {
            YOUTUBE_AUDIENCE_POLL_INTERVAL
        } else {
            self.next_delay(previous_backoff)
        }
    }

    /// How long until the next read of this platform.
    pub fn next_delay(&self, previous_backoff: Option<Duration>) -> Duration {
        match self {
            Self::Count(_) => AUDIENCE_POLL_INTERVAL,
            Self::Failed(_) => previous_backoff
                .map(|backoff| (backoff * 2).min(AUDIENCE_MAX_BACKOFF))
                .unwrap_or(AUDIENCE_FIRST_BACKOFF),
            // Retried slowly in case the user reconnects or unhides mid-stream.
            Self::Hidden | Self::NeedsReconnect(_) | Self::Unavailable(_) | Self::DeltaOnly => {
                AUDIENCE_MAX_BACKOFF
            }
            // The task parks on the breaker instead; this is the ceiling in
            // case it is ever slept on.
            Self::QuotaPaused(_) => AUDIENCE_MAX_BACKOFF,
        }
    }
}

/// The session's audience per platform.
#[derive(Debug, Default)]
pub struct AudienceHub {
    snapshot: Option<AudienceSnapshot>,
    /// Highest follower total per platform this session: a gain counts only
    /// above it, so an unfollow and a refollow never read as a new follower.
    peaks: Vec<(StreamPlatform, u64)>,
    /// Named-follow reports that arrived before `begin` registered their
    /// platform: chat connectors start before the audience does.
    pending_named_follows: Vec<(String, StreamPlatform, Option<String>)>,
}

impl AudienceHub {
    /// Registers `platforms` for `session_id` as pending, discarding another
    /// session's state. Returns the snapshot to emit.
    pub fn begin(
        &mut self,
        session_id: &str,
        platforms: &[StreamPlatform],
        now: &str,
    ) -> AudienceSnapshot {
        let snapshot = match self.snapshot.as_mut() {
            Some(snapshot) if snapshot.session_id == session_id => snapshot,
            _ => {
                self.peaks.clear();
                self.pending_named_follows
                    .retain(|(pending, _, _)| pending == session_id);
                self.snapshot.insert(AudienceSnapshot {
                    session_id: session_id.to_string(),
                    platforms: Vec::new(),
                    updated_at: now.to_string(),
                })
            }
        };
        for platform in platforms {
            if snapshot
                .platforms
                .iter()
                .all(|entry| entry.platform != *platform)
            {
                snapshot.platforms.push(PlatformAudience {
                    platform: *platform,
                    metric: AudienceMetric::for_platform(*platform),
                    capability: AudienceCapability::Pending,
                    total: None,
                    baseline: None,
                    delta: None,
                    at: None,
                    message: None,
                    subscribers: None,
                    subscriber_points: None,
                    audience_scopes: None,
                    bits_points_scopes: None,
                    follower_gains: Vec::new(),
                    named_follows_since: self
                        .pending_named_follows
                        .iter()
                        .find(|(pending, held, _)| pending == session_id && held == platform)
                        .and_then(|(_, _, since)| since.clone()),
                    named_follows_until: None,
                });
            }
        }
        self.pending_named_follows
            .retain(|(pending, held, _)| pending != session_id || !platforms.contains(held));
        snapshot.platforms.sort_by_key(|entry| entry.platform as u8);
        snapshot.updated_at = now.to_string();
        snapshot.clone()
    }

    /// Applies one read. Returns the snapshot to emit when anything visible
    /// changed, or `None` for another session or an unchanged state.
    pub fn apply(
        &mut self,
        session_id: &str,
        platform: StreamPlatform,
        reading: &AudienceReading,
        now: &str,
    ) -> Option<AudienceSnapshot> {
        let snapshot = self
            .snapshot
            .as_mut()
            .filter(|snapshot| snapshot.session_id == session_id)?;
        let entry = snapshot
            .platforms
            .iter_mut()
            .find(|entry| entry.platform == platform)?;
        let before = entry.clone();
        match reading {
            AudienceReading::Count(total) => {
                let baseline = *entry.baseline.get_or_insert(*total);
                if entry.metric == AudienceMetric::Followers {
                    let peak = match self.peaks.iter_mut().find(|(held, _)| *held == platform) {
                        Some((_, peak)) => peak,
                        None => {
                            self.peaks.push((platform, baseline));
                            &mut self.peaks.last_mut().expect("just pushed").1
                        }
                    };
                    if *total > *peak {
                        entry.follower_gains.push(FollowerGain {
                            at: now.to_string(),
                            count: *total - *peak,
                        });
                        let excess = entry
                            .follower_gains
                            .len()
                            .saturating_sub(MAX_FOLLOWER_GAINS);
                        entry.follower_gains.drain(..excess);
                        *peak = *total;
                    }
                }
                entry.capability = AudienceCapability::Available;
                entry.total = Some(*total);
                entry.delta = Some(signed_difference(*total, baseline));
                entry.at = Some(now.to_string());
                entry.message = None;
            }
            AudienceReading::Hidden => {
                entry.capability = AudienceCapability::Hidden;
                entry.total = None;
                entry.delta = None;
                entry.message = None;
            }
            AudienceReading::NeedsReconnect(message) => {
                entry.capability = AudienceCapability::NeedsReconnect;
                entry.total = None;
                entry.delta = None;
                entry.message = Some(message.clone());
            }
            AudienceReading::Unavailable(message) => {
                entry.capability = AudienceCapability::Unavailable;
                entry.total = None;
                entry.delta = None;
                entry.message = Some(message.clone());
            }
            AudienceReading::DeltaOnly => {
                entry.capability = AudienceCapability::DeltaOnly;
                entry.total = None;
                entry.delta = Some(entry.delta.unwrap_or(0));
                entry.message = None;
            }
            // A transient failure keeps the last total; a first read that
            // fails stays pending rather than claiming a capability.
            AudienceReading::Failed(_) => {}
            // Paused on quota: keep the last total and say why; the task
            // resumes by itself when the breaker clears.
            AudienceReading::QuotaPaused(message) => {
                entry.capability = AudienceCapability::Unavailable;
                entry.message = Some(message.clone());
            }
        }
        if *entry == before {
            return None;
        }
        snapshot.updated_at = now.to_string();
        Some(snapshot.clone())
    }

    /// Records whether a platform's account holds the opt-in audience
    /// scopes, and the Power-up and channel point scopes (plan 162). Returns
    /// the snapshot to emit when either changed.
    pub fn apply_audience_scopes(
        &mut self,
        session_id: &str,
        platform: StreamPlatform,
        granted: TwitchActivityScopes,
        now: &str,
    ) -> Option<AudienceSnapshot> {
        let snapshot = self
            .snapshot
            .as_mut()
            .filter(|snapshot| snapshot.session_id == session_id)?;
        let entry = snapshot
            .platforms
            .iter_mut()
            .find(|entry| entry.platform == platform)?;
        if entry.audience_scopes == Some(granted.audience)
            && entry.bits_points_scopes == Some(granted.bits_points)
        {
            return None;
        }
        entry.audience_scopes = Some(granted.audience);
        entry.bits_points_scopes = Some(granted.bits_points);
        snapshot.updated_at = now.to_string();
        Some(snapshot.clone())
    }

    /// Twitch subscriber totals read alongside followers. Returns the
    /// snapshot to emit when they changed.
    pub fn apply_subscribers(
        &mut self,
        session_id: &str,
        platform: StreamPlatform,
        count: SubscriberCount,
        now: &str,
    ) -> Option<AudienceSnapshot> {
        let snapshot = self
            .snapshot
            .as_mut()
            .filter(|snapshot| snapshot.session_id == session_id)?;
        let entry = snapshot
            .platforms
            .iter_mut()
            .find(|entry| entry.platform == platform)?;
        if entry.subscribers == Some(count.total) && entry.subscriber_points == Some(count.points) {
            return None;
        }
        entry.subscribers = Some(count.total);
        entry.subscriber_points = Some(count.points);
        snapshot.updated_at = now.to_string();
        Some(snapshot.clone())
    }

    /// Whether a follow event subscription names each new follower on this
    /// platform (plan 071). `live` opens the window in which gains are
    /// skipped and `false` closes it, so gains read before or after it still
    /// show as counts. Returns the snapshot to emit when that changed.
    pub fn set_named_follows(
        &mut self,
        session_id: &str,
        platform: StreamPlatform,
        live: bool,
        now: &str,
    ) -> Option<AudienceSnapshot> {
        let registered = self
            .snapshot
            .as_ref()
            .filter(|snapshot| snapshot.session_id == session_id)
            .is_some_and(|snapshot| {
                snapshot
                    .platforms
                    .iter()
                    .any(|entry| entry.platform == platform)
            });
        if !registered {
            let since = live.then(|| now.to_string());
            match self
                .pending_named_follows
                .iter_mut()
                .find(|(pending, held, _)| pending == session_id && *held == platform)
            {
                Some((_, _, pending_since)) => {
                    if !live || pending_since.is_none() {
                        *pending_since = since;
                    }
                }
                None => self
                    .pending_named_follows
                    .push((session_id.to_string(), platform, since)),
            }
            return None;
        }
        let snapshot = self.snapshot.as_mut()?;
        let entry = snapshot
            .platforms
            .iter_mut()
            .find(|entry| entry.platform == platform)?;
        let open = entry.named_follows_since.is_some() && entry.named_follows_until.is_none();
        match (live, open) {
            (true, false) => {
                entry.named_follows_since = Some(now.to_string());
                entry.named_follows_until = None;
            }
            (false, true) => entry.named_follows_until = Some(now.to_string()),
            _ => return None,
        }
        snapshot.updated_at = now.to_string();
        Some(snapshot.clone())
    }

    /// One follow event from a platform that reports no total (Kick). The
    /// follow row itself is in chat, so no gain entry is added here.
    pub fn record_follow(
        &mut self,
        session_id: &str,
        platform: StreamPlatform,
        now: &str,
    ) -> Option<AudienceSnapshot> {
        let snapshot = self
            .snapshot
            .as_mut()
            .filter(|snapshot| snapshot.session_id == session_id)?;
        let entry = snapshot
            .platforms
            .iter_mut()
            .find(|entry| entry.platform == platform)?;
        if matches!(
            entry.capability,
            AudienceCapability::Pending | AudienceCapability::DeltaOnly
        ) {
            entry.capability = AudienceCapability::DeltaOnly;
            entry.message = None;
        }
        entry.delta = Some(entry.delta.unwrap_or(0).saturating_add(1));
        entry.at = Some(now.to_string());
        snapshot.updated_at = now.to_string();
        Some(snapshot.clone())
    }

    pub fn snapshot(&self) -> Option<AudienceSnapshot> {
        self.snapshot.clone()
    }
}

fn signed_difference(total: u64, baseline: u64) -> i64 {
    let difference = i128::from(total) - i128::from(baseline);
    i64::try_from(difference).unwrap_or(if difference < 0 { i64::MIN } else { i64::MAX })
}

/// A platform to read for this session, resolved from its stored account on
/// every read so a refreshed token is always used. Built only by the backend
/// from the session's destinations, never from RPC params.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudienceSource {
    pub platform: StreamPlatform,
    /// `PlatformAccount.id` or the provider account id; `None` takes the
    /// first connected account of the platform.
    pub account_id: Option<String>,
}

/// Canned readings for smokes: no network, no credentials.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FakeAudienceConfig {
    pub platform: StreamPlatform,
    /// One total per read; the last one repeats.
    #[serde(default)]
    pub totals: Vec<u64>,
    /// Report this capability instead of totals.
    #[serde(default)]
    pub capability: Option<AudienceCapability>,
    #[serde(default = "default_fake_audience_interval_ms")]
    pub interval_ms: u64,
}

fn default_fake_audience_interval_ms() -> u64 {
    500
}

impl FakeAudienceConfig {
    fn reading(&self, read_index: usize) -> AudienceReading {
        match self.capability {
            Some(AudienceCapability::Hidden) => AudienceReading::Hidden,
            Some(AudienceCapability::NeedsReconnect) => {
                AudienceReading::NeedsReconnect(reconnect_message(self.platform).to_string())
            }
            Some(AudienceCapability::Unavailable) => {
                AudienceReading::Unavailable("Fake audience source is unavailable.".to_string())
            }
            Some(AudienceCapability::DeltaOnly) => AudienceReading::DeltaOnly,
            Some(AudienceCapability::Pending) | Some(AudienceCapability::Available) | None => self
                .totals
                .get(read_index)
                .or_else(|| self.totals.last())
                .map(|total| AudienceReading::Count(*total))
                .unwrap_or_else(|| AudienceReading::Failed("No fake totals.".to_string())),
        }
    }
}

fn reconnect_message(platform: StreamPlatform) -> &'static str {
    match platform {
        StreamPlatform::Twitch => "Reconnect Twitch to show followers.",
        StreamPlatform::Youtube => "Reconnect YouTube to show subscribers.",
        StreamPlatform::X => "Reconnect X to show followers.",
        StreamPlatform::Kick => "Reconnect Kick to show new follows.",
        _ => "Reconnect this account to show its audience.",
    }
}

// --- Provider reads -------------------------------------------------------

/// Helix `Get Channel Followers` → `total`. Without `moderator:read:followers`
/// Twitch still returns the total, with an empty `data` list (S0 facts).
pub fn parse_twitch_follower_total(body: &Value) -> Option<u64> {
    body.get("total")?.as_u64()
}

/// `channels.list part=statistics` → `subscriberCount` (a string), or
/// `Hidden` when the channel hides it.
pub fn parse_youtube_subscribers(body: &Value) -> Option<AudienceReading> {
    let statistics = body.get("items")?.as_array()?.first()?.get("statistics")?;
    if statistics
        .get("hiddenSubscriberCount")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Some(AudienceReading::Hidden);
    }
    let count = statistics.get("subscriberCount")?;
    count
        .as_u64()
        .or_else(|| count.as_str()?.parse().ok())
        .map(AudienceReading::Count)
}

/// Helix `Get Broadcaster Subscriptions` → `total` and `points`.
pub fn parse_twitch_subscriptions(body: &Value) -> Option<SubscriberCount> {
    Some(SubscriberCount {
        total: body.get("total")?.as_u64()?,
        points: body.get("points")?.as_u64()?,
    })
}

/// Needs `channel:read:subscriptions`; any failure is simply no number.
pub async fn fetch_twitch_subscriptions(
    client: &reqwest::Client,
    api_base: &str,
    access_token: &str,
    client_id: &str,
    broadcaster_id: &str,
) -> Option<SubscriberCount> {
    let url = format!("{}/subscriptions", api_base.trim_end_matches('/'));
    let response = client
        .get(url)
        .query(&[("broadcaster_id", broadcaster_id), ("first", "1")])
        .bearer_auth(access_token)
        .header("Client-Id", client_id)
        .send()
        .await
        .ok()
        .filter(|response| response.status().is_success())?;
    parse_twitch_subscriptions(&response.json::<Value>().await.ok()?)
}

/// `GET /2/users/me?user.fields=public_metrics` → `followers_count`.
pub fn parse_x_followers(body: &Value) -> Option<u64> {
    body.get("data")?
        .get("public_metrics")?
        .get("followers_count")?
        .as_u64()
}

/// Maps one HTTP response to a reading. 401 and 403 mean the token or its
/// grant was refused; anything else unsuccessful is transient.
async fn reading_from_response(
    platform: StreamPlatform,
    response: reqwest::Result<reqwest::Response>,
    parse: impl FnOnce(&Value) -> Option<AudienceReading>,
) -> AudienceReading {
    let response = match response {
        Ok(response) => response,
        Err(error) => return AudienceReading::Failed(format!("Request failed: {error}")),
    };
    let status = response.status();
    if platform == StreamPlatform::Youtube && status == reqwest::StatusCode::FORBIDDEN {
        // Plan 094: tell the shared quota apart from a refused grant. The
        // caller (`read_source`) sets the breaker on `QuotaPaused`.
        let body = response.text().await.unwrap_or_default();
        let (reason, domain) = crate::youtube_quota::error_reason_and_domain_from_text(&body);
        return match crate::youtube_quota::classify_youtube_api_error(
            403,
            reason.as_deref(),
            domain.as_deref(),
        ) {
            crate::youtube_quota::YouTubeApiErrorClass::QuotaExhausted => {
                AudienceReading::QuotaPaused(
                    crate::youtube_quota::SUBSCRIBERS_PAUSED_MESSAGE.to_string(),
                )
            }
            crate::youtube_quota::YouTubeApiErrorClass::RateLimited => {
                AudienceReading::Failed("HTTP 403 rateLimitExceeded".to_string())
            }
            _ => AudienceReading::NeedsReconnect(reconnect_message(platform).to_string()),
        };
    }
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return AudienceReading::NeedsReconnect(reconnect_message(platform).to_string());
    }
    if !status.is_success() {
        return AudienceReading::Failed(format!("HTTP {status}"));
    }
    match response.json::<Value>().await {
        Ok(body) => parse(&body)
            .unwrap_or_else(|| AudienceReading::Failed("Unexpected response shape.".to_string())),
        Err(error) => AudienceReading::Failed(format!("Unreadable response: {error}")),
    }
}

pub async fn fetch_twitch_followers(
    client: &reqwest::Client,
    api_base: &str,
    access_token: &str,
    client_id: &str,
    broadcaster_id: &str,
) -> AudienceReading {
    let url = format!("{}/channels/followers", api_base.trim_end_matches('/'));
    let response = client
        .get(url)
        .query(&[("broadcaster_id", broadcaster_id), ("first", "1")])
        .bearer_auth(access_token)
        .header("Client-Id", client_id)
        .send()
        .await;
    reading_from_response(StreamPlatform::Twitch, response, |body| {
        parse_twitch_follower_total(body).map(AudienceReading::Count)
    })
    .await
}

pub async fn fetch_youtube_subscribers(
    state: &AppState,
    client: &reqwest::Client,
    api_base: &str,
    access_token: &str,
) -> AudienceReading {
    let url = format!(
        "{}/channels?part=statistics&mine=true",
        api_base.trim_end_matches('/')
    );
    let response = match crate::youtube_quota::send_attempt(
        state,
        crate::youtube_quota::YouTubeEndpoint::ChannelsList,
        crate::youtube_quota::BudgetCall::Subscribers,
        client,
        client.get(url).bearer_auth(access_token),
    )
    .await
    {
        Ok(response) => response,
        Err(error) => {
            return match error.downcast_ref::<crate::youtube_quota::YouTubeNotAttempted>() {
                Some(crate::youtube_quota::YouTubeNotAttempted::Paused) => {
                    AudienceReading::QuotaPaused(
                        crate::youtube_quota::SUBSCRIBERS_PAUSED_MESSAGE.into(),
                    )
                }
                Some(crate::youtube_quota::YouTubeNotAttempted::Budget) => {
                    AudienceReading::Unavailable(
                        crate::youtube_quota::SUBSCRIBERS_SHED_MESSAGE.into(),
                    )
                }
                _ => AudienceReading::Failed("Could not read YouTube subscribers.".into()),
            };
        }
    };
    reading_from_response(
        StreamPlatform::Youtube,
        Ok(response),
        parse_youtube_subscribers,
    )
    .await
}

pub async fn fetch_x_followers_oauth2(
    client: &reqwest::Client,
    api_base: &str,
    access_token: &str,
) -> AudienceReading {
    let url = format!(
        "{}/2/users/me?user.fields=public_metrics",
        api_base.trim_end_matches('/')
    );
    let response = client.get(url).bearer_auth(access_token).send().await;
    reading_from_response(StreamPlatform::X, response, |body| {
        parse_x_followers(body).map(AudienceReading::Count)
    })
    .await
}

pub async fn fetch_x_followers_oauth1(
    client: &reqwest::Client,
    api_base: &str,
    credentials: &crate::x_live::XLivestreamCredentials,
) -> AudienceReading {
    let url = format!(
        "{}/2/users/me?user.fields=public_metrics",
        api_base.trim_end_matches('/')
    );
    let authorization = match crate::x_live::oauth1_authorization_header(
        "GET",
        &url,
        credentials,
        &crate::x_live::oauth_nonce(),
        crate::x_live::oauth_timestamp(),
    ) {
        Ok(authorization) => authorization,
        Err(error) => return AudienceReading::Failed(format!("Could not sign: {error}")),
    };
    let response = client
        .get(url)
        .header("Authorization", authorization)
        .send()
        .await;
    reading_from_response(StreamPlatform::X, response, |body| {
        parse_x_followers(body).map(AudienceReading::Count)
    })
    .await
}

// --- Reading a real account ------------------------------------------------

/// One read of a source: the audience total and, for Twitch with the opt-in
/// scope, the subscriber totals.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceRead {
    reading: AudienceReading,
    subscribers: Option<SubscriberCount>,
    /// Twitch: which opt-in Activity scopes are granted.
    audience_scopes: Option<TwitchActivityScopes>,
}

/// Which of a Twitch account's opt-in Activity scopes are granted: follow
/// alerts and the sub count, and Power-ups and channel points (plan 162).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TwitchActivityScopes {
    pub audience: bool,
    pub bits_points: bool,
}

impl From<AudienceReading> for SourceRead {
    fn from(reading: AudienceReading) -> Self {
        Self {
            reading,
            subscribers: None,
            audience_scopes: None,
        }
    }
}

/// Reads one real source. A refused token is refreshed once and the read
/// retried before the platform is marked `needs-reconnect` (B2).
async fn read_source(
    state: &AppState,
    client: &reqwest::Client,
    source: &AudienceSource,
) -> SourceRead {
    let account_id = source.account_id.as_deref();
    let credential = crate::platform_account_credential(state, source.platform, account_id).ok();
    // X: the "Authorize X Live" OAuth 1.0a token signed this broadcast, so it
    // is the streaming account and it never expires. The X OAuth 2.0 account
    // (comments) is only the fallback: its token can lapse unseen, which hid
    // X followers behind "Reconnect X" on a live stream (2026-09-25).
    if source.platform == StreamPlatform::X
        && let Ok(Some(credentials)) = crate::x_live::x_livestream_credentials()
    {
        let reading =
            fetch_x_followers_oauth1(client, crate::x_live::DEFAULT_API_BASE_URL, &credentials)
                .await;
        if credential.is_none() || matches!(reading, AudienceReading::Count(_)) {
            return reading.into();
        }
    }
    // Kick has no follower total; follow events from the chat relay feed a
    // delta, which needs the events scope (plan 063, S6).
    if source.platform == StreamPlatform::Kick {
        return match credential {
            None => AudienceReading::Unavailable("Connect Kick to show new follows.".to_string()),
            Some(credential)
                if credential.account.status
                    == crate::streaming::PlatformAccountStatus::Connected
                    && credential
                        .account
                        .scopes
                        .iter()
                        .any(|scope| scope == crate::kick_chat::KICK_EVENTS_SCOPE) =>
            {
                AudienceReading::DeltaOnly
            }
            Some(_) => {
                AudienceReading::NeedsReconnect(reconnect_message(StreamPlatform::Kick).to_string())
            }
        }
        .into();
    }
    let Some(credential) = credential else {
        return AudienceReading::Unavailable(format!(
            "Connect {} to show its audience.",
            crate::streaming::stream_platform_label(source.platform)
        ))
        .into();
    };
    // Plan 094: no YouTube read while the shared quota breaker is set.
    if source.platform == StreamPlatform::Youtube
        && crate::youtube_quota::paused_until(state).is_some()
    {
        return AudienceReading::QuotaPaused(
            crate::youtube_quota::SUBSCRIBERS_PAUSED_MESSAGE.to_string(),
        )
        .into();
    }
    // Plan 094 (S6): subscribers are the first call the daily budget sheds.
    // Unavailable is re-read slowly, so the number comes back once the
    // Pacific day rolls over.
    if source.platform == StreamPlatform::Youtube
        && crate::youtube_quota::budget_refuses(
            state,
            crate::youtube_quota::BudgetCall::Subscribers,
        )
        .is_some()
    {
        return AudienceReading::Unavailable(
            crate::youtube_quota::SUBSCRIBERS_SHED_MESSAGE.to_string(),
        )
        .into();
    }
    let token = match crate::session_platform_access_token(
        state,
        source.platform,
        account_id,
        client,
        None,
    )
    .await
    {
        Ok(token) => token,
        Err(error) => return token_error_reading(source.platform, &error).into(),
    };
    let mut reading = read_with_token(state, client, source.platform, &credential, &token).await;
    if matches!(reading, AudienceReading::QuotaPaused(_)) {
        crate::youtube_quota::record_quota_exhausted(state, "subscriber count");
        return reading.into();
    }
    let mut token = token;
    if matches!(reading, AudienceReading::NeedsReconnect(_)) {
        match crate::session_platform_access_token(
            state,
            source.platform,
            account_id,
            client,
            Some(&token),
        )
        .await
        {
            Ok(refreshed) => {
                reading =
                    read_with_token(state, client, source.platform, &credential, &refreshed).await;
                if matches!(reading, AudienceReading::QuotaPaused(_)) {
                    crate::youtube_quota::record_quota_exhausted(state, "subscriber retry");
                }
                token = refreshed;
            }
            Err(error) => return token_error_reading(source.platform, &error).into(),
        }
    }
    let audience_scopes =
        (source.platform == StreamPlatform::Twitch).then(|| TwitchActivityScopes {
            audience: twitch_audience_scopes_granted(&credential.account.scopes),
            bits_points: twitch_scopes_granted(
                crate::oauth::TWITCH_BITS_POINTS_SCOPES,
                &credential.account.scopes,
            ),
        });
    SourceRead {
        subscribers: read_twitch_subscribers(client, source.platform, &credential, &token).await,
        reading,
        audience_scopes,
    }
}

/// Whether a Twitch account allows follow alerts and the sub count: the two
/// audience scopes, never every optional scope. Plan 140 made the moderation
/// scope optional too, and an account without it must still name followers.
fn twitch_audience_scopes_granted(scopes: &[String]) -> bool {
    twitch_scopes_granted(crate::oauth::TWITCH_AUDIENCE_SCOPES, scopes)
}

fn twitch_scopes_granted(wanted: &[&str], scopes: &[String]) -> bool {
    wanted
        .iter()
        .all(|scope| scopes.iter().any(|held| held == scope))
}

/// The Twitch sub total, only when the account opted into the scope (S6).
async fn read_twitch_subscribers(
    client: &reqwest::Client,
    platform: StreamPlatform,
    credential: &crate::storage::PlatformAccountCredentials,
    token: &str,
) -> Option<SubscriberCount> {
    let granted = credential
        .account
        .scopes
        .iter()
        .any(|scope| scope == crate::oauth::TWITCH_SUBSCRIPTIONS_SCOPE);
    if platform != StreamPlatform::Twitch || !granted {
        return None;
    }
    let client_id = crate::oauth::provider_client_id(StreamPlatform::Twitch).ok()?;
    fetch_twitch_subscriptions(
        client,
        TWITCH_API_BASE,
        token,
        &client_id,
        &credential.account.account_id,
    )
    .await
}

fn token_error_reading(platform: StreamPlatform, error: &anyhow::Error) -> AudienceReading {
    if crate::is_temporary_provider_validation_error(&error.to_string()) {
        AudienceReading::Failed(error.to_string())
    } else {
        AudienceReading::NeedsReconnect(reconnect_message(platform).to_string())
    }
}

async fn read_with_token(
    state: &AppState,
    client: &reqwest::Client,
    platform: StreamPlatform,
    credential: &crate::storage::PlatformAccountCredentials,
    token: &str,
) -> AudienceReading {
    match platform {
        StreamPlatform::Twitch => {
            let client_id = match crate::oauth::provider_client_id(StreamPlatform::Twitch) {
                Ok(client_id) => client_id,
                Err(error) => return AudienceReading::Unavailable(error.to_string()),
            };
            fetch_twitch_followers(
                client,
                TWITCH_API_BASE,
                token,
                &client_id,
                &credential.account.account_id,
            )
            .await
        }
        StreamPlatform::Youtube => {
            let api_base = format!(
                "{}/youtube/v3",
                crate::youtube_quota::youtube_api_base_url(None)
            );
            fetch_youtube_subscribers(state, client, &api_base, token).await
        }
        StreamPlatform::X => {
            fetch_x_followers_oauth2(client, crate::x_live::DEFAULT_API_BASE_URL, token).await
        }
        _ => AudienceReading::Unavailable("This platform has no audience API.".to_string()),
    }
}

// --- Session lifecycle ------------------------------------------------------

fn publish(state: &AppState, snapshot: AudienceSnapshot, persist: bool) {
    if persist && let Ok(json) = serde_json::to_string(&snapshot) {
        let _ = state.database.add_session_log(
            &snapshot.session_id,
            HealthLevel::Info,
            AUDIENCE_LOG_CODE,
            &json,
            None,
        );
    }
    state.emit_event("stream.audience", snapshot);
}

fn apply_reading(
    state: &AppState,
    session_id: &str,
    platform: StreamPlatform,
    reading: &AudienceReading,
) {
    let now = chrono::Utc::now().to_rfc3339();
    let snapshot = state
        .audience
        .lock()
        .ok()
        .and_then(|mut hub| hub.apply(session_id, platform, reading, &now));
    if let Some(snapshot) = snapshot {
        publish(state, snapshot, true);
    }
}

/// A chat connector's follow event subscription went live or stopped
/// (plan 071): Activity names this platform's follows from now on.
pub fn set_named_follows(state: &AppState, session_id: &str, platform: StreamPlatform, live: bool) {
    let now = chrono::Utc::now().to_rfc3339();
    let snapshot = state
        .audience
        .lock()
        .ok()
        .and_then(|mut hub| hub.set_named_follows(session_id, platform, live, &now));
    if let Some(snapshot) = snapshot {
        publish(state, snapshot, true);
    }
}

/// A follow event arrived from a platform without a follower total.
pub fn record_follow(state: &AppState, session_id: &str, platform: StreamPlatform) {
    let now = chrono::Utc::now().to_rfc3339();
    let snapshot = state
        .audience
        .lock()
        .ok()
        .and_then(|mut hub| hub.record_follow(session_id, platform, &now));
    if let Some(snapshot) = snapshot {
        publish(state, snapshot, true);
    }
}

fn apply_subscribers(
    state: &AppState,
    session_id: &str,
    platform: StreamPlatform,
    count: SubscriberCount,
) {
    let now = chrono::Utc::now().to_rfc3339();
    let snapshot = state
        .audience
        .lock()
        .ok()
        .and_then(|mut hub| hub.apply_subscribers(session_id, platform, count, &now));
    if let Some(snapshot) = snapshot {
        publish(state, snapshot, true);
    }
}

/// Registers the session's platforms and emits the pending snapshot. Returns
/// one task per source for the caller to attach to the session lifecycle.
pub fn start_audience(
    state: &AppState,
    session_id: &str,
    sources: Vec<AudienceSource>,
    fakes: Vec<FakeAudienceConfig>,
) -> Vec<tokio::task::JoinHandle<()>> {
    let platforms: Vec<StreamPlatform> = sources
        .iter()
        .map(|source| source.platform)
        .chain(fakes.iter().map(|fake| fake.platform))
        .collect();
    if platforms.is_empty() {
        return Vec::new();
    }
    let now = chrono::Utc::now().to_rfc3339();
    if let Ok(mut hub) = state.audience.lock() {
        let snapshot = hub.begin(session_id, &platforms, &now);
        publish(state, snapshot, false);
    }
    let mut handles = Vec::new();
    for source in sources {
        handles.push(tokio::spawn(run_source(
            state.clone(),
            session_id.to_string(),
            source,
        )));
    }
    for fake in fakes {
        handles.push(tokio::spawn(run_fake(
            state.clone(),
            session_id.to_string(),
            fake,
        )));
    }
    handles
}

async fn run_source(state: AppState, session_id: String, source: AudienceSource) {
    let client = reqwest::Client::new();
    run_source_loop(&state, &session_id, &source, || {
        read_source(&state, &client, &source)
    })
    .await;
}

async fn run_source_loop<F, Fut>(
    state: &AppState,
    session_id: &str,
    source: &AudienceSource,
    mut read: F,
) where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = SourceRead>,
{
    // Deterministic jitter per session and platform keeps concurrent reads
    // from aligning, without a RNG.
    let jitter_ms = (session_id.bytes().map(u64::from).sum::<u64>() + source.platform as u64 * 997)
        % 15_000
        + 1_000;
    sleep(Duration::from_millis(jitter_ms)).await;
    let mut backoff = None;
    loop {
        let SourceRead {
            reading,
            subscribers,
            audience_scopes,
        } = read().await;
        apply_reading(state, session_id, source.platform, &reading);
        if let Some(count) = subscribers {
            apply_subscribers(state, session_id, source.platform, count);
        }
        if let Some(granted) = audience_scopes {
            let now = chrono::Utc::now().to_rfc3339();
            let snapshot = state.audience.lock().ok().and_then(|mut hub| {
                hub.apply_audience_scopes(session_id, source.platform, granted, &now)
            });
            if let Some(snapshot) = snapshot {
                publish(state, snapshot, false);
            }
        }
        if matches!(reading, AudienceReading::QuotaPaused(_)) {
            // Park on the breaker (plan 094): no request until it clears, then
            // read again at once so the number comes back without a click.
            crate::youtube_quota::wait_until_resumed(state).await;
            backoff = None;
            continue;
        }
        let delay = reading.next_delay_for(source.platform, backoff);
        backoff = matches!(reading, AudienceReading::Failed(_)).then_some(delay);
        sleep(delay).await;
    }
}

async fn run_fake(state: AppState, session_id: String, fake: FakeAudienceConfig) {
    let interval = Duration::from_millis(fake.interval_ms.max(50));
    let mut read_index = 0;
    loop {
        sleep(interval).await;
        let reading = fake.reading(read_index);
        apply_reading(&state, &session_id, fake.platform, &reading);
        read_index = read_index.saturating_add(1);
    }
}

/// `sessions.audience.get` params.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionAudienceParams {
    pub session_id: String,
}

/// The last audience snapshot saved for a finished session, for History.
pub fn session_audience(
    database: &crate::storage::Database,
    session_id: &str,
) -> anyhow::Result<Option<AudienceSnapshot>> {
    Ok(database
        .list_session_log_messages(session_id, AUDIENCE_LOG_CODE, 1)?
        .last()
        .and_then(|message| serde_json::from_str(message).ok()))
}

/// YouTube returns a subscriber total exactly below this and rounds it down to
/// three significant figures from here up, for the channel's owner too. The
/// API never says which it did.
const YOUTUBE_ROUNDS_FROM: u64 = 1_000;

/// How one platform's audience changed over a whole session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudienceChange {
    pub platform: StreamPlatform,
    pub metric: AudienceMetric,
    /// The last reading minus the first. For a platform without a total, its
    /// counted follows.
    pub change: i64,
    /// Whether the platform gave both of those readings unrounded.
    pub exact: bool,
}

/// Reads every saved snapshot of a session, not only the last one: a restart
/// starts a new first reading, and a platform whose sign-in lapses before the
/// end loses its total.
pub fn session_audience_change(
    database: &crate::storage::Database,
    session_id: &str,
) -> anyhow::Result<Vec<AudienceChange>> {
    let snapshots: Vec<AudienceSnapshot> = database
        .list_session_log_messages(session_id, AUDIENCE_LOG_CODE, usize::MAX)?
        .iter()
        .filter_map(|message| serde_json::from_str(message).ok())
        .collect();
    Ok(audience_change(&snapshots))
}

/// [`session_audience_change`] over `snapshots`, oldest first.
pub fn audience_change(snapshots: &[AudienceSnapshot]) -> Vec<AudienceChange> {
    // Each platform with its first reading (0 for one without a total).
    let mut seen: Vec<(u64, AudienceChange)> = Vec::new();
    for entry in snapshots.iter().flat_map(|snapshot| &snapshot.platforms) {
        // A channel that hides its count hides its change, too.
        if entry.capability == AudienceCapability::Hidden {
            seen.retain(|(_, held)| held.platform != entry.platform);
            continue;
        }
        let counted = entry
            .delta
            .filter(|_| entry.capability == AudienceCapability::DeltaOnly);
        if entry.total.is_none() && counted.is_none() {
            continue;
        }
        let index = seen
            .iter()
            .position(|(_, held)| held.platform == entry.platform)
            .unwrap_or_else(|| {
                seen.push((
                    entry.baseline.or(entry.total).unwrap_or(0),
                    AudienceChange {
                        platform: entry.platform,
                        metric: entry.metric,
                        change: 0,
                        exact: true,
                    },
                ));
                seen.len() - 1
            });
        let (first, held) = &mut seen[index];
        held.change = match entry.total {
            Some(total) => {
                held.exact = entry.platform != StreamPlatform::Youtube
                    || (*first).max(total) < YOUTUBE_ROUNDS_FROM;
                signed_difference(total, *first)
            }
            None => held.change.max(counted.unwrap_or(0)),
        };
    }
    seen.into_iter().map(|(_, change)| change).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::State, http::StatusCode, response::IntoResponse, routing::get};
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    macro_rules! fixture {
        ($name:literal) => {
            serde_json::from_str::<Value>(include_str!(concat!(
                "../../../scripts/fixtures/stream-manager/",
                $name,
                ".json"
            )))
            .unwrap()
        };
    }

    #[derive(Clone)]
    struct Mock {
        responses: Arc<Vec<(StatusCode, Value)>>,
        hits: Arc<AtomicUsize>,
    }

    async fn respond(State(mock): State<Mock>) -> impl IntoResponse {
        let index = mock.hits.fetch_add(1, Ordering::SeqCst);
        let (status, body) = mock
            .responses
            .get(index)
            .or_else(|| mock.responses.last())
            .cloned()
            .unwrap();
        (status, axum::Json(body))
    }

    /// Serves `responses` in order on every provider path the poller uses.
    async fn spawn_provider(responses: Vec<(StatusCode, Value)>) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let app = Router::new()
            .route("/channels/followers", get(respond))
            .route("/subscriptions", get(respond))
            .route("/channels", get(respond))
            .route("/2/users/me", get(respond))
            .with_state(Mock {
                responses: Arc::new(responses),
                hits: hits.clone(),
            });
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{address}"), hits)
    }

    #[tokio::test]
    async fn reads_each_platforms_total_from_the_provider_fixtures() {
        let client = reqwest::Client::new();
        let (twitch, _) =
            spawn_provider(vec![(StatusCode::OK, fixture!("twitch-channel-followers"))]).await;
        assert_eq!(
            fetch_twitch_followers(&client, &twitch, "token", "client", "1234").await,
            AudienceReading::Count(61_930)
        );
        let (x, _) = spawn_provider(vec![(
            StatusCode::OK,
            fixture!("x-users-me-public-metrics"),
        )])
        .await;
        assert_eq!(
            fetch_x_followers_oauth2(&client, &x, "token").await,
            AudienceReading::Count(12_873)
        );
        let (youtube, _) = spawn_provider(vec![(
            StatusCode::OK,
            fixture!("youtube-channels-statistics"),
        )])
        .await;
        assert_eq!(
            fetch_youtube_subscribers(&test_state(), &client, &youtube, "token").await,
            AudienceReading::Count(48_200)
        );
    }

    #[tokio::test]
    async fn a_refused_token_needs_a_reconnect_and_other_errors_are_transient() {
        let client = reqwest::Client::new();
        let (base, _) = spawn_provider(vec![
            (StatusCode::UNAUTHORIZED, json!({ "status": 401 })),
            (StatusCode::FORBIDDEN, json!({ "status": 403 })),
            (StatusCode::SERVICE_UNAVAILABLE, json!({})),
            (StatusCode::OK, json!({ "data": [] })),
        ])
        .await;
        for _ in 0..2 {
            assert_eq!(
                fetch_twitch_followers(&client, &base, "token", "client", "1").await,
                AudienceReading::NeedsReconnect("Reconnect Twitch to show followers.".to_string())
            );
        }
        assert!(matches!(
            fetch_twitch_followers(&client, &base, "token", "client", "1").await,
            AudienceReading::Failed(_)
        ));
        // A 200 without `total` is a shape problem, never a zero.
        assert!(matches!(
            fetch_twitch_followers(&client, &base, "token", "client", "1").await,
            AudienceReading::Failed(_)
        ));
    }

    /// Plan 094: the owner's 2026-10-02 stream read "Reconnect YouTube to show
    /// subscribers" on a quota 403. Quota is a pause; only a real refusal is
    /// a reconnect.
    #[tokio::test]
    async fn a_youtube_quota_403_is_a_pause_not_a_reconnect() {
        let client = reqwest::Client::new();
        let (base, _) = spawn_provider(vec![
            (
                StatusCode::FORBIDDEN,
                json!({ "error": { "code": 403, "errors": [{
                    "reason": "quotaExceeded", "domain": "youtube.quota"
                }] } }),
            ),
            (
                StatusCode::FORBIDDEN,
                json!({ "error": { "code": 403, "errors": [{
                    "reason": "insufficientPermissions", "domain": "global"
                }] } }),
            ),
            (StatusCode::FORBIDDEN, json!({ "status": 403 })),
        ])
        .await;
        assert_eq!(
            fetch_youtube_subscribers(&test_state(), &client, &base, "token").await,
            AudienceReading::QuotaPaused(
                crate::youtube_quota::SUBSCRIBERS_PAUSED_MESSAGE.to_string()
            )
        );
        for _ in 0..2 {
            assert_eq!(
                fetch_youtube_subscribers(&test_state(), &client, &base, "token").await,
                AudienceReading::NeedsReconnect(
                    "Reconnect YouTube to show subscribers.".to_string()
                )
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn actual_source_loop_reads_24_times_in_two_hours_and_stop_cancels_it() {
        let state = test_state();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (observed, mut readings) = tokio::sync::mpsc::unbounded_channel();
        let count = calls.clone();
        let task = tokio::spawn(async move {
            let source = AudienceSource {
                platform: StreamPlatform::Youtube,
                account_id: None,
            };
            run_source_loop(&state, "test", &source, || {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                observed.send(tokio::time::Instant::now()).unwrap();
                std::future::ready(AudienceReading::Count(123).into())
            })
            .await;
        });
        let initial = readings.recv().await.unwrap();
        for index in 1..24 {
            let at = readings.recv().await.unwrap();
            assert_eq!(at - initial, Duration::from_secs(index * 300));
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 24);
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        tokio::time::advance(Duration::from_secs(3600)).await;
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 24);
        assert_eq!(
            AudienceReading::Count(1).next_delay_for(StreamPlatform::Twitch, None),
            AUDIENCE_POLL_INTERVAL
        );
        assert_eq!(
            AudienceReading::Count(1).next_delay_for(StreamPlatform::X, None),
            AUDIENCE_POLL_INTERVAL
        );
        assert_eq!(
            AudienceReading::Hidden.next_delay_for(StreamPlatform::Youtube, None),
            AUDIENCE_MAX_BACKOFF
        );
        assert_eq!(
            AudienceReading::Failed("test".into()).next_delay_for(StreamPlatform::Youtube, None),
            AUDIENCE_FIRST_BACKOFF
        );
    }

    #[test]
    fn a_quota_pause_keeps_the_last_total_and_says_why() {
        let mut hub = AudienceHub::default();
        hub.begin("s", &[StreamPlatform::Youtube], "t0");
        hub.apply(
            "s",
            StreamPlatform::Youtube,
            &AudienceReading::Count(100),
            "t1",
        );
        let snapshot = hub
            .apply(
                "s",
                StreamPlatform::Youtube,
                &AudienceReading::QuotaPaused("paused".to_string()),
                "t2",
            )
            .unwrap();
        let entry = &snapshot.platforms[0];
        assert_eq!(entry.capability, AudienceCapability::Unavailable);
        assert_eq!(entry.total, Some(100));
        assert_eq!(entry.message.as_deref(), Some("paused"));
        // Resuming restores the number.
        let resumed = hub
            .apply(
                "s",
                StreamPlatform::Youtube,
                &AudienceReading::Count(101),
                "t3",
            )
            .unwrap();
        assert_eq!(
            resumed.platforms[0].capability,
            AudienceCapability::Available
        );
        assert_eq!(resumed.platforms[0].message, None);
    }

    #[tokio::test]
    async fn a_hidden_subscriber_count_is_reported_as_hidden() {
        let client = reqwest::Client::new();
        let mut hidden = fixture!("youtube-channels-statistics");
        hidden["items"][0]["statistics"]["hiddenSubscriberCount"] = json!(true);
        let (base, _) = spawn_provider(vec![(StatusCode::OK, hidden)]).await;
        assert_eq!(
            fetch_youtube_subscribers(&test_state(), &client, &base, "token").await,
            AudienceReading::Hidden
        );
    }

    #[tokio::test]
    async fn twitch_subscriber_totals_ride_along_with_the_opt_in_scope() {
        let client = reqwest::Client::new();
        let (base, _) = spawn_provider(vec![(
            StatusCode::OK,
            json!({ "data": [], "total": 212, "points": 260, "pagination": {} }),
        )])
        .await;
        let count = fetch_twitch_subscriptions(&client, &base, "token", "client", "1")
            .await
            .unwrap();
        assert_eq!(
            count,
            SubscriberCount {
                total: 212,
                points: 260
            }
        );

        let mut hub = AudienceHub::default();
        hub.begin("s", &[StreamPlatform::Twitch], "t0");
        let snapshot = hub
            .apply_subscribers("s", StreamPlatform::Twitch, count, "t1")
            .unwrap();
        assert_eq!(snapshot.platforms[0].subscribers, Some(212));
        assert_eq!(snapshot.platforms[0].subscriber_points, Some(260));
        assert!(
            hub.apply_subscribers("s", StreamPlatform::Twitch, count, "t2")
                .is_none(),
            "an unchanged total emits nothing"
        );
    }

    #[test]
    fn failures_back_off_to_ten_minutes() {
        let failed = AudienceReading::Failed("HTTP 503".to_string());
        let first = failed.next_delay(None);
        assert_eq!(first, AUDIENCE_FIRST_BACKOFF);
        let second = failed.next_delay(Some(first));
        assert_eq!(second, Duration::from_secs(480));
        assert_eq!(failed.next_delay(Some(second)), AUDIENCE_MAX_BACKOFF);
        assert_eq!(
            failed.next_delay(Some(AUDIENCE_MAX_BACKOFF)),
            AUDIENCE_MAX_BACKOFF
        );
        assert_eq!(
            AudienceReading::Count(1).next_delay(Some(second)),
            AUDIENCE_POLL_INTERVAL
        );
        assert_eq!(
            AudienceReading::NeedsReconnect(String::new()).next_delay(None),
            AUDIENCE_MAX_BACKOFF
        );
    }

    #[test]
    fn the_first_reading_is_the_baseline_and_later_ones_are_deltas() {
        let mut hub = AudienceHub::default();
        let pending = hub.begin("s", &[StreamPlatform::X, StreamPlatform::Twitch], "t0");
        assert_eq!(
            pending
                .platforms
                .iter()
                .map(|entry| (entry.platform, entry.capability))
                .collect::<Vec<_>>(),
            vec![
                (StreamPlatform::Twitch, AudienceCapability::Pending),
                (StreamPlatform::X, AudienceCapability::Pending)
            ]
        );
        let first = hub
            .apply(
                "s",
                StreamPlatform::Twitch,
                &AudienceReading::Count(100),
                "t1",
            )
            .unwrap();
        let twitch = &first.platforms[0];
        assert_eq!(
            (twitch.total, twitch.baseline, twitch.delta),
            (Some(100), Some(100), Some(0))
        );
        let grown = hub
            .apply(
                "s",
                StreamPlatform::Twitch,
                &AudienceReading::Count(112),
                "t2",
            )
            .unwrap();
        assert_eq!(grown.platforms[0].delta, Some(12));
        let shrunk = hub
            .apply(
                "s",
                StreamPlatform::Twitch,
                &AudienceReading::Count(98),
                "t3",
            )
            .unwrap();
        assert_eq!(shrunk.platforms[0].delta, Some(-2));
        // A transient failure keeps the last total and emits nothing.
        assert!(
            hub.apply(
                "s",
                StreamPlatform::Twitch,
                &AudienceReading::Failed("x".to_string()),
                "t4"
            )
            .is_none()
        );
        // Another session's late read is ignored.
        assert!(
            hub.apply(
                "old",
                StreamPlatform::Twitch,
                &AudienceReading::Count(1),
                "t5"
            )
            .is_none()
        );
        let reconnect = hub
            .apply(
                "s",
                StreamPlatform::X,
                &AudienceReading::NeedsReconnect("Reconnect X to show followers.".to_string()),
                "t6",
            )
            .unwrap();
        let x = &reconnect.platforms[1];
        assert_eq!(x.capability, AudienceCapability::NeedsReconnect);
        assert_eq!(x.total, None);
        // Re-registering the same session keeps its baselines.
        let again = hub.begin("s", &[StreamPlatform::Twitch], "t7");
        assert_eq!(again.platforms[0].baseline, Some(100));
    }

    #[test]
    fn the_change_reads_every_snapshot_and_a_restart_never_counts_twice() {
        use StreamPlatform::{Kick, Twitch, X, Youtube};
        let count = AudienceReading::Count;
        let refused = AudienceReading::NeedsReconnect("Reconnect.".to_string());
        let mut saved = Vec::new();
        // Two backend runs of one session: the second starts over.
        for (run, reads) in [
            vec![
                (Twitch, count(85)),
                (X, count(11_378)),
                (Youtube, count(990)),
                (Twitch, count(88)),
                (X, count(11_380)),
                (X, count(11_378)),
                (X, refused),
            ],
            vec![
                (Twitch, count(87)),
                (Twitch, count(90)),
                (Youtube, count(987)),
            ],
        ]
        .into_iter()
        .enumerate()
        {
            let mut hub = AudienceHub::default();
            hub.begin("s", &[Twitch, X, Youtube, Kick], "t0");
            for (index, (platform, reading)) in reads.into_iter().enumerate() {
                saved.extend(hub.apply("s", platform, &reading, &format!("t{run}{index}")));
            }
            saved.extend(hub.record_follow("s", Kick, "t9"));
        }
        let changes = audience_change(&saved);
        let of = |platform| {
            let entry = changes.iter().find(|entry| entry.platform == platform);
            entry.map(|entry| entry.change)
        };
        assert_eq!(of(Twitch), Some(5), "from the first run's first reading");
        assert_eq!(of(X), Some(0), "up and down again, then the sign-in lapsed");
        assert_eq!(of(Youtube), Some(-3));
        assert_eq!(of(Kick), Some(1));
        assert!(changes.iter().all(|entry| entry.exact));

        let mut hub = AudienceHub::default();
        hub.begin("s", &[Youtube], "t0");
        let hidden = [count(10), count(12), AudienceReading::Hidden]
            .iter()
            .filter_map(|reading| hub.apply("s", Youtube, reading, "t1"))
            .collect::<Vec<_>>();
        assert!(audience_change(&hidden).is_empty());
    }

    #[test]
    fn a_youtube_change_is_exact_only_with_both_totals_below_1000() {
        let exact = |platform, totals: &[u64]| {
            let mut hub = AudienceHub::default();
            hub.begin("s", &[platform], "t0");
            let saved: Vec<_> = totals
                .iter()
                .filter_map(|total| hub.apply("s", platform, &AudienceReading::Count(*total), "t1"))
                .collect();
            audience_change(&saved)[0].exact
        };
        assert!(exact(StreamPlatform::Youtube, &[980, 990]));
        assert!(exact(StreamPlatform::Youtube, &[999]));
        assert!(!exact(StreamPlatform::Youtube, &[995, 1_010]));
        assert!(!exact(StreamPlatform::Youtube, &[1_010, 995]));
        assert!(!exact(StreamPlatform::Youtube, &[1_000]));
        // Up and back again: the first and the last reading decide.
        assert!(exact(StreamPlatform::Youtube, &[995, 1_000, 998]));
        assert!(exact(StreamPlatform::Twitch, &[11_378, 11_380]));
    }

    #[test]
    fn follower_gains_count_only_new_highs_and_never_youtube() {
        let mut hub = AudienceHub::default();
        hub.begin("s", &[StreamPlatform::Youtube, StreamPlatform::X], "t0");
        let read = |hub: &mut AudienceHub, platform, total, at: &str| {
            hub.apply("s", platform, &AudienceReading::Count(total), at)
        };
        let gains = |snapshot: &AudienceSnapshot, platform| {
            snapshot
                .platforms
                .iter()
                .find(|entry| entry.platform == platform)
                .unwrap()
                .follower_gains
                .iter()
                .map(|gain| (gain.at.clone(), gain.count))
                .collect::<Vec<_>>()
        };
        // The baseline read is not a gain.
        let first = read(&mut hub, StreamPlatform::X, 900, "t1").unwrap();
        assert!(gains(&first, StreamPlatform::X).is_empty());
        let rose = read(&mut hub, StreamPlatform::X, 903, "t2").unwrap();
        assert_eq!(gains(&rose, StreamPlatform::X), vec![("t2".to_string(), 3)]);
        // An unfollow and a refollow back to the old high is not new.
        read(&mut hub, StreamPlatform::X, 902, "t3").unwrap();
        assert!(read(&mut hub, StreamPlatform::X, 903, "t4").is_some());
        let later = read(&mut hub, StreamPlatform::X, 905, "t5").unwrap();
        assert_eq!(
            gains(&later, StreamPlatform::X),
            vec![("t2".to_string(), 3), ("t5".to_string(), 2)]
        );
        // YouTube subscriber counts are rounded, so they never list gains.
        read(&mut hub, StreamPlatform::Youtube, 1_000, "t6").unwrap();
        let youtube = read(&mut hub, StreamPlatform::Youtube, 1_100, "t7").unwrap();
        assert!(gains(&youtube, StreamPlatform::Youtube).is_empty());
        // A new session starts from its own baseline.
        hub.begin("next", &[StreamPlatform::X], "t8");
        hub.apply(
            "next",
            StreamPlatform::X,
            &AudienceReading::Count(905),
            "t9",
        );
        let next = hub
            .apply(
                "next",
                StreamPlatform::X,
                &AudienceReading::Count(906),
                "t10",
            )
            .unwrap();
        assert_eq!(
            gains(&next, StreamPlatform::X),
            vec![("t10".to_string(), 1)]
        );
        let wire = serde_json::to_value(&next).unwrap();
        assert_eq!(
            wire["platforms"][0]["followerGains"],
            json!([{ "at": "t10", "count": 1 }])
        );
    }

    // Plan 071: the window in which a platform's follows are named rows.
    #[test]
    fn named_follows_open_and_close_a_window_and_wait_for_registration() {
        let mut hub = AudienceHub::default();
        // A connector can report before the audience begins.
        assert!(
            hub.set_named_follows("s", StreamPlatform::Twitch, true, "t1")
                .is_none()
        );
        let begun = hub.begin("s", &[StreamPlatform::Twitch, StreamPlatform::X], "t2");
        let twitch = &begun.platforms[0];
        assert_eq!(twitch.named_follows_since.as_deref(), Some("t1"));
        assert_eq!(twitch.named_follows_until, None);
        assert_eq!(begun.platforms[1].named_follows_since, None);

        // A repeat report changes nothing.
        assert!(
            hub.set_named_follows("s", StreamPlatform::Twitch, true, "t3")
                .is_none()
        );
        // The subscription stops: the window closes.
        let closed = hub
            .set_named_follows("s", StreamPlatform::Twitch, false, "t4")
            .expect("closed");
        assert_eq!(
            closed.platforms[0].named_follows_since.as_deref(),
            Some("t1")
        );
        assert_eq!(
            closed.platforms[0].named_follows_until.as_deref(),
            Some("t4")
        );
        // And reopens from the new time.
        let reopened = hub
            .set_named_follows("s", StreamPlatform::Twitch, true, "t5")
            .expect("reopened");
        assert_eq!(
            reopened.platforms[0].named_follows_since.as_deref(),
            Some("t5")
        );
        assert_eq!(reopened.platforms[0].named_follows_until, None);

        // Another session's report never lands on this one.
        assert!(
            hub.set_named_follows("other", StreamPlatform::X, true, "t6")
                .is_none()
        );
        let next = hub.begin("next", &[StreamPlatform::X], "t7");
        assert_eq!(next.platforms[0].named_follows_since, None);
    }

    #[test]
    fn named_follows_never_serialize_when_absent() {
        let mut hub = AudienceHub::default();
        let snapshot = hub.begin("s", &[StreamPlatform::Twitch], "t0");
        let wire = serde_json::to_value(&snapshot).unwrap();
        assert!(wire["platforms"][0].get("namedFollowsSince").is_none());
        assert!(wire["platforms"][0].get("namedFollowsUntil").is_none());
    }

    #[test]
    fn kick_is_delta_only_and_counts_follow_events() {
        let mut hub = AudienceHub::default();
        hub.begin("s1", &[StreamPlatform::Kick], "t0");
        let snapshot = hub
            .apply(
                "s1",
                StreamPlatform::Kick,
                &AudienceReading::DeltaOnly,
                "t1",
            )
            .unwrap();
        let kick = &snapshot.platforms[0];
        assert_eq!(kick.capability, AudienceCapability::DeltaOnly);
        assert_eq!(kick.delta, Some(0));
        assert_eq!(kick.total, None);
        assert_eq!(
            serde_json::to_value(kick).unwrap()["capability"],
            serde_json::json!("delta-only")
        );

        hub.record_follow("s1", StreamPlatform::Kick, "t2");
        let snapshot = hub.record_follow("s1", StreamPlatform::Kick, "t3").unwrap();
        assert_eq!(snapshot.platforms[0].delta, Some(2));
        assert!(snapshot.platforms[0].follower_gains.is_empty());
        // A re-read keeps the running delta.
        let snapshot = hub.apply(
            "s1",
            StreamPlatform::Kick,
            &AudienceReading::DeltaOnly,
            "t4",
        );
        assert!(snapshot.is_none());
        assert_eq!(hub.snapshot().unwrap().platforms[0].delta, Some(2));
        // Another session is ignored.
        assert!(
            hub.record_follow("s2", StreamPlatform::Kick, "t5")
                .is_none()
        );
    }

    #[test]
    fn snapshots_serialize_without_nulls() {
        let mut hub = AudienceHub::default();
        let pending = hub.begin("s", &[StreamPlatform::Youtube], "t0");
        let wire = serde_json::to_value(&pending).unwrap();
        assert_eq!(
            wire,
            json!({
                "sessionId": "s",
                "platforms": [{ "platform": "youtube", "metric": "subscribers", "capability": "pending" }],
                "updatedAt": "t0"
            })
        );
    }

    #[test]
    fn follow_names_need_only_the_audience_scopes_not_moderation() {
        fn scopes(extra: &[&str]) -> Vec<String> {
            let mut held = vec!["user:read:chat".to_string(), "user:write:chat".to_string()];
            held.extend(extra.iter().map(|scope| scope.to_string()));
            held
        }
        let audience = [
            crate::oauth::TWITCH_FOLLOWERS_SCOPE,
            crate::oauth::TWITCH_SUBSCRIPTIONS_SCOPE,
        ];
        // Plan 140: an account without the moderation scope still names
        // followers, so Activity never asks it to allow follows again.
        assert!(twitch_audience_scopes_granted(&scopes(&audience)));
        assert!(twitch_audience_scopes_granted(&scopes(&[
            crate::oauth::TWITCH_FOLLOWERS_SCOPE,
            crate::oauth::TWITCH_SUBSCRIPTIONS_SCOPE,
            crate::oauth::TWITCH_MODERATION_SCOPE,
        ])));
        assert!(!twitch_audience_scopes_granted(&scopes(&[
            crate::oauth::TWITCH_MODERATION_SCOPE
        ])));
        assert!(!twitch_audience_scopes_granted(&scopes(&[
            crate::oauth::TWITCH_FOLLOWERS_SCOPE
        ])));
        assert!(!twitch_audience_scopes_granted(&scopes(&[])));
        assert!(
            !crate::oauth::TWITCH_AUDIENCE_SCOPES.contains(&crate::oauth::TWITCH_MODERATION_SCOPE)
        );
        // Plan 162: Power-ups and channel points are their own pair, apart
        // from the audience scopes.
        let bits_points = crate::oauth::TWITCH_BITS_POINTS_SCOPES;
        assert!(twitch_scopes_granted(bits_points, &scopes(bits_points)));
        assert!(!twitch_scopes_granted(
            bits_points,
            &scopes(&[crate::oauth::TWITCH_BITS_SCOPE])
        ));
        assert!(!twitch_scopes_granted(bits_points, &scopes(&audience)));
        assert!(twitch_audience_scopes_granted(&scopes(&audience)));
    }

    fn test_state() -> AppState {
        let (events, _) = tokio::sync::broadcast::channel(64);
        AppState::new(
            "test-token".to_string(),
            1234,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        )
    }

    #[tokio::test]
    async fn a_fake_session_emits_a_baseline_and_then_a_delta() {
        let state = test_state();
        let mut events = state.events.subscribe();
        let handles = start_audience(
            &state,
            "fake-session",
            Vec::new(),
            vec![FakeAudienceConfig {
                platform: StreamPlatform::Twitch,
                totals: vec![500, 512],
                capability: None,
                interval_ms: 50,
            }],
        );
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while seen.len() < 3 && tokio::time::Instant::now() < deadline {
            let Ok(Ok(event)) = tokio::time::timeout(Duration::from_secs(1), events.recv()).await
            else {
                continue;
            };
            if event.event != "stream.audience" {
                continue;
            }
            let snapshot: AudienceSnapshot = serde_json::from_value(event.payload).unwrap();
            seen.push(snapshot.platforms[0].clone());
        }
        for handle in handles {
            handle.abort();
        }
        assert_eq!(seen[0].capability, AudienceCapability::Pending);
        assert_eq!((seen[1].total, seen[1].delta), (Some(500), Some(0)));
        assert_eq!((seen[2].total, seen[2].delta), (Some(512), Some(12)));
        let saved = session_audience(&state.database, "fake-session");
        // The fake session has no sessions row, so the log insert is refused
        // by the foreign key; the in-memory hub still answers.
        assert!(saved.is_ok());
        assert_eq!(
            state.audience.lock().unwrap().snapshot().unwrap().platforms[0].total,
            Some(512)
        );
    }
}
