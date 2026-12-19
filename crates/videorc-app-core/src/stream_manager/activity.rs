//! The Stream Manager's Activity pane projection (`lib/stream-activity.ts`):
//! structured chat events and destination events as rows, never chat text.

use std::sync::Arc;

use serde_json::Value;

use crate::chat::model::LiveChatMessage;
use crate::chat::view::notice_viewer_words;

use super::dashboard::{AudienceSnapshot, DestinationEvent, PlatformAudience};
use super::format::{group_thousands, plural};

/// `ActivityKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityKind {
    Follow,
    Subscription,
    Membership,
    Cheer,
    Kicks,
    SuperChat,
    SuperSticker,
    Raid,
    WatchStreak,
    Announcement,
    PowerUp,
    Redemption,
    DestinationFailed,
    DestinationRecovered,
}

/// `ActivityFilter` chip id, or none (announcements under All only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityFilter {
    Follows,
    Support,
    Tips,
    Rewards,
    Raids,
    Streaks,
    Destinations,
}

/// One Activity row (`ActivityItem`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityItem {
    pub id: String,
    pub kind: ActivityKind,
    pub filter: Option<ActivityFilter>,
    pub platform: String,
    pub name: String,
    /// Login/handle when distinct from `name` (for `@mention` in Thank in chat).
    pub handle: Option<String>,
    /// Watch-streak length in streams ("Thank in chat" says it).
    pub streak: Option<u64>,
    pub line: String,
    pub short: String,
    pub message: Option<String>,
    pub at: String,
    pub message_id: Option<String>,
    pub gift: bool,
    pub unnamed: bool,
    /// New followers this row stands for: 1 for a named follow, the read's
    /// count for followers a platform never named, 0 for anything else. The
    /// stats bar's "+N" is the sum of these, so it always matches Activity.
    pub follows: u64,
}

const TIER_LABELS: &[(&str, &str)] = &[("1000", "Tier 1"), ("2000", "Tier 2"), ("3000", "Tier 3")];

fn tier_label(tier: Option<&str>, is_prime: bool) -> &'static str {
    if is_prime {
        return "Prime";
    }
    tier.and_then(|t| TIER_LABELS.iter().find(|(id, _)| *id == t).map(|(_, l)| *l))
        .unwrap_or("a sub")
}

fn str_field<'a>(details: &'a Value, key: &str) -> Option<&'a str> {
    details.get(key).and_then(Value::as_str)
}

fn u64_field(details: &Value, key: &str) -> Option<u64> {
    details
        .get(key)
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|n| n as u64)))
}

fn bool_field(details: &Value, key: &str) -> bool {
    details.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn activity_words(message: &LiveChatMessage) -> Option<String> {
    let words: String = message
        .fragments
        .iter()
        .map(|fragment| fragment.text.as_str())
        .collect();
    let words = words.trim();
    (!words.is_empty()).then(|| words.to_string())
}

fn subscription_line(details: &Value) -> String {
    let kind = str_field(details, "subscription").unwrap_or("sub");
    let is_prime = bool_field(details, "isPrime");
    let tier = str_field(details, "tier");
    let tiered = is_prime || tier.is_some();
    let label = tier_label(tier, is_prime);
    let gift_sub = if tiered {
        format!("a {label} sub")
    } else {
        "a sub".into()
    };
    match kind {
        "sub" => {
            if is_prime {
                "Subscribed with Prime".into()
            } else if tiered {
                format!("Subscribed at {label}")
            } else {
                "Subscribed".into()
            }
        }
        "resub" => {
            let months = u64_field(details, "months")
                .map(|n| format!(" for {}", plural(n as i64, "month", "months")))
                .unwrap_or_default();
            let at = if is_prime {
                " with Prime".to_string()
            } else if tiered {
                format!(" at {label}")
            } else {
                String::new()
            };
            format!("Resubscribed{months}{at}")
        }
        "sub-gift" => match str_field(details, "recipientName") {
            Some(name) => format!("Gifted {gift_sub} to {name}"),
            None => format!("Gifted {gift_sub}"),
        },
        "community-sub-gift" => {
            let count = u64_field(details, "giftCount").unwrap_or(1);
            format!("Gifted {}", plural(count as i64, "sub", "subs"))
        }
        "gift-paid-upgrade" => "Continued their gifted sub".into(),
        "prime-paid-upgrade" => format!("Upgraded from Prime to {label}"),
        "pay-it-forward" => "Paid a gifted sub forward".into(),
        _ => "Subscribed".into(),
    }
}

fn subscription_short(details: &Value) -> String {
    let kind = str_field(details, "subscription").unwrap_or("sub");
    let is_prime = bool_field(details, "isPrime");
    let tier = str_field(details, "tier");
    let notable = if is_prime {
        Some("Prime")
    } else {
        tier.filter(|t| *t != "1000")
            .and_then(|t| TIER_LABELS.iter().find(|(id, _)| *id == t).map(|(_, l)| *l))
    };
    let suffix = notable.map(|t| format!(" · {t}")).unwrap_or_default();
    match kind {
        "sub" => {
            if is_prime {
                "Prime sub".into()
            } else {
                format!("New sub{suffix}")
            }
        }
        "resub" => {
            let months = u64_field(details, "months")
                .map(|n| format!(" · {}", plural(n as i64, "month", "months")))
                .unwrap_or_default();
            format!("Resub{months}{suffix}")
        }
        "sub-gift" => match str_field(details, "recipientName") {
            Some(name) => format!("Gift sub → {name}"),
            None => "Gift sub".into(),
        },
        "community-sub-gift" => {
            let count = u64_field(details, "giftCount").unwrap_or(1);
            format!("Gifted {}", plural(count as i64, "sub", "subs"))
        }
        "gift-paid-upgrade" => "Kept a gift sub".into(),
        "prime-paid-upgrade" => format!("Prime → {}", tier_label(tier, false)),
        "pay-it-forward" => "Paid it forward".into(),
        _ => format!("Sub{suffix}"),
    }
}

fn membership_line(details: &Value) -> String {
    let kind = str_field(details, "membership").unwrap_or("new");
    let level = str_field(details, "levelName")
        .map(|name| format!(" {name}"))
        .unwrap_or_default();
    match kind {
        "new" => {
            if level.is_empty() {
                "Became a member".into()
            } else {
                format!("Joined as{level}")
            }
        }
        "upgrade" => {
            if level.is_empty() {
                "Upgraded their membership".into()
            } else {
                format!("Upgraded to{level}")
            }
        }
        "milestone" => match u64_field(details, "months") {
            Some(n) => format!("Member for {}", plural(n as i64, "month", "months")),
            None => "Membership milestone".into(),
        },
        "gift" => {
            let count = u64_field(details, "giftCount").unwrap_or(1);
            format!(
                "Gifted {}",
                plural(count as i64, "membership", "memberships")
            )
        }
        "gift-received" => "Received a gifted membership".into(),
        _ => "Became a member".into(),
    }
}

fn membership_short(details: &Value) -> String {
    let kind = str_field(details, "membership").unwrap_or("new");
    match kind {
        "new" => match str_field(details, "levelName") {
            Some(level) => format!("Member · {level}"),
            None => "New member".into(),
        },
        "upgrade" => match str_field(details, "levelName") {
            Some(level) => format!("Upgraded · {level}"),
            None => "Upgraded".into(),
        },
        "milestone" => match u64_field(details, "months") {
            Some(n) => format!("Member · {}", plural(n as i64, "month", "months")),
            None => "Member milestone".into(),
        },
        "gift" => {
            let count = u64_field(details, "giftCount").unwrap_or(1);
            format!(
                "Gifted {}",
                plural(count as i64, "membership", "memberships")
            )
        }
        "gift-received" => "Gift membership".into(),
        _ => "Member".into(),
    }
}

fn power_up_name(details: &Value) -> String {
    match str_field(details, "powerUp").unwrap_or("custom") {
        "celebration" => "Celebration".into(),
        "gigantify-an-emote" => match str_field(details, "emoteName") {
            Some(name) => format!("Gigantified {name}"),
            None => "Gigantified an emote".into(),
        },
        "message-effect" => "Message effect".into(),
        _ => str_field(details, "title")
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or("Power-up")
            .to_string(),
    }
}

fn power_up_line(details: &Value) -> String {
    let bits = plural(
        u64_field(details, "bits").unwrap_or(0) as i64,
        "bit",
        "bits",
    );
    match str_field(details, "powerUp").unwrap_or("custom") {
        "celebration" => format!("Used a Celebration · {bits}"),
        "gigantify-an-emote" => format!("{} · {bits}", power_up_name(details)),
        "message-effect" => format!("Sent a message effect · {bits}"),
        _ => match str_field(details, "title")
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            Some(title) => format!("Used {title} · {bits}"),
            None => format!("Used a Power-up · {bits}"),
        },
    }
}

fn redemption_name(details: &Value) -> String {
    match str_field(details, "reward").unwrap_or("other") {
        "custom" => str_field(details, "title")
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or("a reward")
            .to_string(),
        "highlighted-message" => "Highlighted message".into(),
        "sub-only-message" => "Message in sub-only mode".into(),
        "random-emote-unlock" | "chosen-emote-unlock" | "modified-emote-unlock" => {
            match str_field(details, "emoteName") {
                Some(name) => format!("Unlocked {name}"),
                None => "Unlocked an emote".into(),
            }
        }
        _ => "a reward".into(),
    }
}

fn redemption_points(details: &Value) -> Option<String> {
    let points = u64_field(details, "channelPoints").unwrap_or(0);
    if points == 0 {
        return None;
    }
    match str_field(details, "pointsName")
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        Some(currency) => Some(format!("{} {currency}", group_thousands(points as i64))),
        None => Some(plural(points as i64, "point", "points")),
    }
}

fn redemption_line(details: &Value) -> String {
    let name = redemption_name(details);
    let action = if name.starts_with("Unlocked") {
        name.clone()
    } else {
        format!("Redeemed {name}")
    };
    match redemption_points(details) {
        Some(points) => format!("{action} · {points}"),
        None => action,
    }
}

fn redemption_short(details: &Value) -> String {
    match redemption_points(details) {
        Some(points) => format!("{} · {points}", redemption_name(details)),
        None => redemption_name(details),
    }
}

fn item_from_message(message: &LiveChatMessage) -> Option<ActivityItem> {
    let details = message.details.as_ref()?;
    if message.is_deleted {
        return None;
    }
    let kind = str_field(details, "kind")?;
    let viewer_words = if message.event_type == "paid" || kind == "membership" {
        let words = message.message_text.trim();
        (!words.is_empty()).then(|| words.to_string())
    } else if kind == "subscription" || kind == "watch-streak" {
        notice_viewer_words(message)
    } else {
        None
    };
    let handle = str_field(details, "handle")
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(str::to_string);
    let base = |activity_kind: ActivityKind,
                filter: Option<ActivityFilter>,
                line: String,
                short: String| {
        ActivityItem {
            id: message.id.clone(),
            kind: activity_kind,
            filter,
            platform: message.platform.clone(),
            name: message.author_name.clone(),
            handle: handle.clone(),
            streak: None,
            line,
            short,
            message: viewer_words.clone(),
            at: message.received_at.clone(),
            message_id: Some(message.id.clone()),
            gift: false,
            unnamed: false,
            follows: 0,
        }
    };
    Some(match kind {
        "follow" => {
            let mut item = base(
                ActivityKind::Follow,
                Some(ActivityFilter::Follows),
                "Followed".into(),
                "Follow".into(),
            );
            item.follows = 1;
            item
        }
        "subscription" => {
            let gift = matches!(
                str_field(details, "subscription"),
                Some("sub-gift" | "community-sub-gift")
            );
            let mut item = base(
                ActivityKind::Subscription,
                Some(ActivityFilter::Support),
                subscription_line(details),
                subscription_short(details),
            );
            item.gift = gift;
            item
        }
        "membership" => {
            let gift = str_field(details, "membership") == Some("gift");
            let mut item = base(
                ActivityKind::Membership,
                Some(ActivityFilter::Support),
                membership_line(details),
                membership_short(details),
            );
            item.gift = gift;
            item
        }
        "kicks" => {
            let amount = u64_field(details, "amount").unwrap_or(0);
            let gift = str_field(details, "giftName")
                .map(|name| format!(" · {name}"))
                .unwrap_or_default();
            let mut item = base(
                ActivityKind::Kicks,
                Some(ActivityFilter::Tips),
                format!("Sent {}{gift}", plural(amount as i64, "KICK", "KICKs")),
                plural(amount as i64, "KICK", "KICKs"),
            );
            if item.message.is_none() {
                item.message = viewer_words;
            }
            item
        }
        "cheer" => {
            let bits = u64_field(details, "bits").unwrap_or(0);
            let words = message
                .message_text
                .split_whitespace()
                .filter(|word| !word.to_ascii_lowercase().starts_with("cheer"))
                .collect::<Vec<_>>()
                .join(" ");
            let mut item = base(
                ActivityKind::Cheer,
                Some(ActivityFilter::Tips),
                format!("Cheered {}", plural(bits as i64, "bit", "bits")),
                plural(bits as i64, "bit", "bits"),
            );
            let trimmed = words.trim();
            if !trimmed.is_empty() {
                item.message = Some(trimmed.to_string());
            }
            item
        }
        "super-chat" => {
            let amount = str_field(details, "amountDisplay").unwrap_or("Super Chat");
            base(
                ActivityKind::SuperChat,
                Some(ActivityFilter::Tips),
                format!("Super Chat · {amount}"),
                format!("{amount} Super Chat"),
            )
        }
        "super-sticker" => {
            let amount = str_field(details, "amountDisplay").unwrap_or("Super Sticker");
            let mut item = base(
                ActivityKind::SuperSticker,
                Some(ActivityFilter::Tips),
                format!("Super Sticker · {amount}"),
                format!("{amount} Super Sticker"),
            );
            if let Some(alt) = str_field(details, "altText")
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                item.message = Some(alt.to_string());
            }
            item
        }
        "raid" => {
            let viewers = u64_field(details, "viewerCount").unwrap_or(0);
            base(
                ActivityKind::Raid,
                Some(ActivityFilter::Raids),
                format!(
                    "Raided with {}",
                    plural(viewers as i64, "viewer", "viewers")
                ),
                format!("Raid · {}", plural(viewers as i64, "viewer", "viewers")),
            )
        }
        "watch-streak" => {
            let streak = u64_field(details, "streakCount").unwrap_or(0);
            let mut item = base(
                ActivityKind::WatchStreak,
                Some(ActivityFilter::Streaks),
                format!(
                    "Reached a {}-stream watch streak",
                    group_thousands(streak as i64)
                ),
                format!("Streak · {}", plural(streak as i64, "stream", "streams")),
            );
            item.streak = Some(streak);
            item
        }
        "announcement" => {
            let mut item = base(
                ActivityKind::Announcement,
                None,
                "Announcement".into(),
                "Announcement".into(),
            );
            let words = message.message_text.trim();
            if !words.is_empty() {
                item.message = Some(words.to_string());
            }
            item
        }
        "power-up" => {
            let bits = u64_field(details, "bits").unwrap_or(0);
            let mut item = base(
                ActivityKind::PowerUp,
                Some(ActivityFilter::Tips),
                power_up_line(details),
                format!(
                    "{} · {}",
                    power_up_name(details),
                    plural(bits as i64, "bit", "bits")
                ),
            );
            item.message = activity_words(message);
            item
        }
        "redemption" => {
            let mut item = base(
                ActivityKind::Redemption,
                Some(ActivityFilter::Rewards),
                redemption_line(details),
                redemption_short(details),
            );
            item.message = activity_words(message);
            item
        }
        _ => return None,
    })
}

fn item_from_destination(event: &DestinationEvent) -> ActivityItem {
    let failed = event.kind == "failed";
    ActivityItem {
        id: format!("destination:{}", event.id),
        kind: if failed {
            ActivityKind::DestinationFailed
        } else {
            ActivityKind::DestinationRecovered
        },
        filter: Some(ActivityFilter::Destinations),
        platform: event.platform.clone(),
        name: event.label.clone(),
        handle: None,
        streak: None,
        line: if failed {
            "Destination failed".into()
        } else {
            "Back on air".into()
        },
        short: if failed {
            "Failed".into()
        } else {
            "Back on air".into()
        },
        message: if failed { event.message.clone() } else { None },
        at: event.at.clone(),
        message_id: None,
        gift: false,
        unnamed: false,
        follows: 0,
    }
}

fn gain_is_named(at: &str, since: Option<&str>, until: Option<&str>) -> bool {
    let Some(since) = since else {
        return false;
    };
    let Ok(read) = chrono::DateTime::parse_from_rfc3339(at) else {
        return false;
    };
    let Ok(since_at) = chrono::DateTime::parse_from_rfc3339(since) else {
        return false;
    };
    if read < since_at {
        return false;
    }
    match until {
        Some(until) => chrono::DateTime::parse_from_rfc3339(until)
            .map(|until_at| read < until_at)
            .unwrap_or(true),
        None => true,
    }
}

/// A live, named follow row (`details.kind == "follow"`).
fn is_follow_row(message: &LiveChatMessage) -> bool {
    !message.is_deleted
        && message
            .details
            .as_ref()
            .is_some_and(|details| str_field(details, "kind") == Some("follow"))
}

/// How many of each read's new followers no follow row named.
///
/// A gain read while a follow subscription names followers (plan 071) is
/// meant to arrive as named rows. When some never come (X's follow events
/// are not guaranteed, and a Twitch notification can be lost), the counter
/// would read "+4" over an Activity that shows none, so whatever the named
/// rows don't cover is still listed as a count. Each named follow covers
/// one follower of the first read at or after it, whatever window that read
/// fell in: the backend keeps only the latest named window, so a
/// subscription that closed and reopened (an X refresh that failed then
/// worked, a sign-in pause, a Twitch reconnect) leaves earlier reads outside
/// it although a named row already showed their follower. One that arrived
/// after every read (named after the counter saw it) covers the latest read
/// still uncovered, in any window too. Nobody is counted twice: a named row
/// never leaves a read uncovered while one is left. The cost is a brief
/// count one too low when a late named row is a different follower than the
/// read it covers, until the next read.
fn unnamed_gain_counts(entry: &PlatformAudience, messages: &[Arc<LiveChatMessage>]) -> Vec<u64> {
    let gains = &entry.follower_gains;
    let mut uncovered: Vec<u64> = gains.iter().map(|gain| gain.count).collect();
    let mut follows: Vec<i64> = messages
        .iter()
        .filter(|message| message.platform == entry.platform && is_follow_row(message))
        .map(|message| parse_at(&message.received_at))
        .collect();
    if follows.is_empty() || gains.is_empty() {
        return uncovered;
    }
    let read_at: Vec<i64> = gains.iter().map(|gain| parse_at(&gain.at)).collect();
    follows.sort_unstable();
    let mut late = 0u64;
    let mut index = 0;
    for follow in follows {
        while index < gains.len() && (read_at[index] < follow || uncovered[index] == 0) {
            index += 1;
        }
        if index < gains.len() {
            uncovered[index] -= 1;
        } else {
            late += 1;
        }
    }
    for index in (0..gains.len()).rev() {
        if late == 0 {
            break;
        }
        let covered = uncovered[index].min(late);
        uncovered[index] -= covered;
        late -= covered;
    }
    uncovered
}

fn items_from_follower_gains(
    audience: Option<&AudienceSnapshot>,
    messages: &[Arc<LiveChatMessage>],
) -> Vec<ActivityItem> {
    let Some(audience) = audience else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in &audience.platforms {
        // Kick sends named follow rows and never a total, so it has no gains.
        if entry.platform == "kick" || entry.metric != "followers" {
            continue;
        }
        let uncovered = unnamed_gain_counts(entry, messages);
        for (gain, count) in entry.follower_gains.iter().zip(uncovered) {
            if count == 0 {
                continue;
            }
            let named_window = gain_is_named(
                &gain.at,
                entry.named_follows_since.as_deref(),
                entry.named_follows_until.as_deref(),
            );
            let name = if count == 1 {
                "New follower".into()
            } else {
                format!("{} new followers", group_thousands(count as i64))
            };
            let why = match (entry.platform.as_str(), named_window) {
                ("twitch", false) => "Reconnect Twitch to name them from now on.",
                ("twitch", true) => "Twitch didn't say who followed.",
                _ => "X didn't say who followed.",
            };
            items.push(ActivityItem {
                id: format!("follower-gain:{}:{}", entry.platform, gain.at),
                kind: ActivityKind::Follow,
                filter: Some(ActivityFilter::Follows),
                platform: entry.platform.clone(),
                name,
                handle: None,
                streak: None,
                line: format!(
                    "{}. {why}",
                    plural(count as i64, "new follower", "new followers")
                ),
                short: String::new(),
                message: None,
                at: gain.at.clone(),
                message_id: None,
                gift: false,
                unnamed: true,
                follows: count,
            });
        }
    }
    items
}

fn parse_at(at: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(at)
        .map(|at| at.timestamp_millis())
        .unwrap_or(0)
}

/// Followers gained this stream, as Activity lists them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamFollows {
    pub total: u64,
    /// Per platform, in the order Activity first shows them.
    pub by_platform: Vec<(String, u64)>,
}

impl StreamFollows {
    pub fn for_platform(&self, platform: &str) -> u64 {
        self.by_platform
            .iter()
            .find(|(held, _)| held == platform)
            .map_or(0, |(_, count)| *count)
    }
}

/// The stats bar's "+N": the follows Activity lists from the stream's start
/// (`started_at`), so "+4" is always the follow rows the streamer can read.
/// Without a readable start every follow row counts.
pub fn follows_this_stream(items: &[ActivityItem], started_at: Option<&str>) -> StreamFollows {
    let since = started_at
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.timestamp_millis());
    let mut follows = StreamFollows::default();
    for item in items {
        if item.kind != ActivityKind::Follow || item.follows == 0 {
            continue;
        }
        if let (Some(since), Ok(at)) = (since, chrono::DateTime::parse_from_rfc3339(&item.at))
            && at.timestamp_millis() < since
        {
            continue;
        }
        follows.total += item.follows;
        match follows
            .by_platform
            .iter_mut()
            .find(|(held, _)| *held == item.platform)
        {
            Some((_, count)) => *count += item.follows,
            None => follows
                .by_platform
                .push((item.platform.clone(), item.follows)),
        }
    }
    follows
}

/// How far back the stats bar's chat pace looks.
pub const CHAT_PACE_WINDOW_MS: i64 = 60_000;

/// `chatActivity`'s pace: the viewers' messages (chat and paid, never
/// notices, follows, moderation or removed rows) received in the last
/// minute up to `now_ms`, the stats bar's "22 msg/min" (audit U2). A
/// message whose time doesn't read never counts.
pub fn chat_per_minute<M: std::ops::Deref<Target = LiveChatMessage>>(
    messages: &[M],
    now_ms: i64,
) -> u64 {
    let since = now_ms - CHAT_PACE_WINDOW_MS;
    messages
        .iter()
        .filter(|message| {
            matches!(message.event_type.as_str(), "message" | "paid") && !message.is_deleted
        })
        .filter_map(|message| chrono::DateTime::parse_from_rfc3339(&message.received_at).ok())
        .map(|at| at.timestamp_millis())
        .filter(|at| *at > since && *at <= now_ms)
        .count() as u64
}

/// `withLiveFollows`: the polled follower totals with the named follows
/// that arrived after each platform's read, so the total moves with the
/// follow row instead of on the next poll. The next read already includes
/// them and wins. Kick has no total; its follows reach the snapshot as a
/// delta.
pub fn with_live_follows(
    audience: &AudienceSnapshot,
    messages: &[Arc<LiveChatMessage>],
) -> AudienceSnapshot {
    let mut counted = std::collections::HashSet::new();
    let mut pending: Vec<(String, i64)> = Vec::new();
    for message in messages {
        if !is_follow_row(message) || !counted.insert(message.id.as_str()) {
            continue;
        }
        let Some(entry) = audience
            .platforms
            .iter()
            .find(|entry| entry.platform == message.platform)
        else {
            continue;
        };
        if entry.metric != "followers" || entry.capability != "available" || entry.total.is_none() {
            continue;
        }
        let (Some(read), Ok(received)) = (
            entry
                .at
                .as_deref()
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok()),
            chrono::DateTime::parse_from_rfc3339(&message.received_at),
        ) else {
            continue;
        };
        if received <= read {
            continue;
        }
        match pending
            .iter_mut()
            .find(|(platform, _)| *platform == message.platform)
        {
            Some((_, count)) => *count += 1,
            None => pending.push((message.platform.clone(), 1)),
        }
    }
    let mut next = audience.clone();
    for entry in &mut next.platforms {
        let Some((_, follows)) = pending
            .iter()
            .find(|(platform, _)| *platform == entry.platform)
        else {
            continue;
        };
        if let Some(total) = entry.total.as_mut() {
            *total += *follows as u64;
            entry.delta = Some(entry.delta.unwrap_or(0) + follows);
        }
    }
    next
}

/// Activity rows, newest first (`activityItems`).
pub fn activity_items(
    messages: &[Arc<LiveChatMessage>],
    destination_events: &[DestinationEvent],
    audience: Option<&AudienceSnapshot>,
) -> Vec<ActivityItem> {
    let mut community_gifts = std::collections::HashSet::new();
    for message in messages {
        let Some(details) = message.details.as_ref() else {
            continue;
        };
        if str_field(details, "kind") == Some("subscription")
            && str_field(details, "subscription") == Some("community-sub-gift")
            && let Some(id) = str_field(details, "communityGiftId")
        {
            community_gifts.insert(id.to_string());
        }
    }
    let mut items = Vec::new();
    for message in messages {
        if let Some(details) = message.details.as_ref()
            && str_field(details, "kind") == Some("subscription")
            && str_field(details, "subscription") == Some("sub-gift")
            && let Some(id) = str_field(details, "communityGiftId")
            && community_gifts.contains(id)
        {
            continue;
        }
        if let Some(item) = item_from_message(message) {
            items.push(item);
        }
    }
    for event in destination_events {
        items.push(item_from_destination(event));
    }
    items.extend(items_from_follower_gains(audience, messages));
    // Newest first; of two rows at the same moment, the one that came later.
    items.reverse();
    items.sort_by_key(|item| std::cmp::Reverse(parse_at(&item.at)));
    items
}

/// The action text "Thank in chat" prefills for an activity row (`thankYouDraft`).
pub fn thank_you_draft(item: &ActivityItem) -> String {
    if item.unnamed {
        return "Thanks for the follows, and welcome in!".into();
    }
    let mention = item.handle.as_deref().unwrap_or(item.name.as_str());
    let name = if mention.starts_with('@') {
        mention.to_string()
    } else {
        format!("@{mention}")
    };
    match item.kind {
        ActivityKind::Follow => format!("Thanks for the follow, {name}!"),
        ActivityKind::Subscription | ActivityKind::Membership => {
            format!("Thank you for the support, {name}!")
        }
        ActivityKind::Cheer
        | ActivityKind::Kicks
        | ActivityKind::SuperChat
        | ActivityKind::SuperSticker
        | ActivityKind::PowerUp => format!("Thank you so much, {name}!"),
        ActivityKind::Redemption => format!("Thanks for redeeming, {name}!"),
        ActivityKind::Raid => format!("Thanks for the raid, {name}! Welcome in, everyone!"),
        ActivityKind::WatchStreak => format!(
            "Thanks for watching {} in a row, {name}!",
            plural(item.streak.unwrap_or(0) as i64, "stream", "streams")
        ),
        ActivityKind::Announcement
        | ActivityKind::DestinationFailed
        | ActivityKind::DestinationRecovered => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream_manager::dashboard::FollowerGain;

    fn message(id: &str, kind: &str, extras: Value) -> Arc<LiveChatMessage> {
        let mut details = extras;
        if let Value::Object(map) = &mut details {
            map.insert("kind".into(), Value::String(kind.into()));
        }
        Arc::new(LiveChatMessage {
            id: id.into(),
            session_id: "s".into(),
            platform: "twitch".into(),
            author_name: "Ada".into(),
            received_at: format!("2026-11-10T10:00:{id}Z"),
            message_text: String::new(),
            event_type: "membership".into(),
            details: Some(details),
            ..LiveChatMessage::default()
        })
    }

    /// Audit U2: the pace is the last minute's viewer messages, not the
    /// session's total.
    #[test]
    fn chat_pace_counts_the_last_minute_of_viewer_messages() {
        let at = |event_type: &str, received_at: &str, deleted: bool| {
            Arc::new(LiveChatMessage {
                event_type: event_type.into(),
                received_at: received_at.into(),
                is_deleted: deleted,
                ..LiveChatMessage::default()
            })
        };
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-10T10:01:00Z")
            .unwrap()
            .timestamp_millis();
        let messages = [
            // A minute and more ago: outside the window.
            at("message", "2026-11-10T09:59:30Z", false),
            at("message", "2026-11-10T10:00:00Z", false),
            // Inside it.
            at("message", "2026-11-10T10:00:00.001Z", false),
            at("paid", "2026-11-10T10:00:30Z", false),
            at("message", "2026-11-10T10:01:00Z", false),
            // Never counted: removed, not chat, unreadable, from the future.
            at("message", "2026-11-10T10:00:40Z", true),
            at("follow", "2026-11-10T10:00:40Z", false),
            at("system", "2026-11-10T10:00:40Z", false),
            at("message", "", false),
            at("message", "2026-11-10T10:01:01Z", false),
        ];
        assert_eq!(chat_per_minute(&messages, now), 3);
        // A minute later the window has moved past all of them.
        assert_eq!(chat_per_minute(&messages, now + CHAT_PACE_WINDOW_MS), 1);
        assert_eq!(chat_per_minute::<Arc<LiveChatMessage>>(&[], now), 0);
    }

    #[test]
    fn follows_subs_and_destinations_become_rows() {
        let follow = message("01", "follow", serde_json::json!({}));
        let sub = message(
            "02",
            "subscription",
            serde_json::json!({"subscription": "sub", "tier": "1000"}),
        );
        let failed = DestinationEvent {
            id: "d1".into(),
            kind: "failed",
            target_id: "t".into(),
            platform: "youtube".into(),
            label: "Main".into(),
            message: Some("timeout".into()),
            at: "2026-11-10T10:00:03Z".into(),
        };
        let items = activity_items(&[follow, sub], &[failed], None);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].line, "Destination failed");
        assert_eq!(items[1].short, "New sub");
        assert_eq!(items[2].line, "Followed");
    }

    #[test]
    fn unnamed_follower_gains_join_the_list() {
        let audience = AudienceSnapshot {
            session_id: "s".into(),
            updated_at: "2026-11-10T10:00:00Z".into(),
            platforms: vec![crate::stream_manager::dashboard::PlatformAudience {
                platform: "x".into(),
                metric: "followers".into(),
                total: Some(10),
                delta: Some(1),
                follower_gains: vec![FollowerGain {
                    at: "2026-11-10T09:59:00Z".into(),
                    count: 2,
                }],
                ..Default::default()
            }],
        };
        let items = activity_items(&[], &[], Some(&audience));
        assert_eq!(items.len(), 1);
        assert!(items[0].unnamed);
        assert!(items[0].line.contains("2 new followers"));
        assert_eq!(
            thank_you_draft(&items[0]),
            "Thanks for the follows, and welcome in!"
        );
    }

    fn on(platform: &str, message: Arc<LiveChatMessage>, at: &str) -> Arc<LiveChatMessage> {
        let mut message = (*message).clone();
        message.platform = platform.into();
        message.received_at = at.into();
        Arc::new(message)
    }

    fn x_audience(gains: &[(&str, u64)], since: Option<&str>) -> AudienceSnapshot {
        AudienceSnapshot {
            session_id: "s".into(),
            updated_at: "2026-12-17T10:30:00Z".into(),
            platforms: vec![crate::stream_manager::dashboard::PlatformAudience {
                platform: "x".into(),
                metric: "followers".into(),
                capability: "available".into(),
                total: Some(1_204),
                delta: Some(gains.iter().map(|(_, count)| *count as i64).sum()),
                at: Some("2026-12-17T10:30:00Z".into()),
                follower_gains: gains
                    .iter()
                    .map(|(at, count)| FollowerGain {
                        at: (*at).into(),
                        count: *count,
                    })
                    .collect(),
                named_follows_since: since.map(str::to_string),
                ..Default::default()
            }],
        }
    }

    /// Every kind of audience event Electron lists becomes a row of its own
    /// kind and filter (`itemFromMessage`).
    #[test]
    fn every_audience_event_kind_maps_to_its_row() {
        let cases: Vec<(&str, Value, ActivityKind, Option<ActivityFilter>)> = vec![
            (
                "follow",
                serde_json::json!({}),
                ActivityKind::Follow,
                Some(ActivityFilter::Follows),
            ),
            (
                "subscription",
                serde_json::json!({"subscription": "community-sub-gift", "giftCount": 5}),
                ActivityKind::Subscription,
                Some(ActivityFilter::Support),
            ),
            (
                "membership",
                serde_json::json!({"membership": "new", "levelName": "Orc"}),
                ActivityKind::Membership,
                Some(ActivityFilter::Support),
            ),
            (
                "kicks",
                serde_json::json!({"amount": 100}),
                ActivityKind::Kicks,
                Some(ActivityFilter::Tips),
            ),
            (
                "cheer",
                serde_json::json!({"bits": 100}),
                ActivityKind::Cheer,
                Some(ActivityFilter::Tips),
            ),
            (
                "super-chat",
                serde_json::json!({"amountDisplay": "$5.00"}),
                ActivityKind::SuperChat,
                Some(ActivityFilter::Tips),
            ),
            (
                "super-sticker",
                serde_json::json!({"amountDisplay": "$2.00"}),
                ActivityKind::SuperSticker,
                Some(ActivityFilter::Tips),
            ),
            (
                "raid",
                serde_json::json!({"viewerCount": 12}),
                ActivityKind::Raid,
                Some(ActivityFilter::Raids),
            ),
            (
                "watch-streak",
                serde_json::json!({"streakCount": 3}),
                ActivityKind::WatchStreak,
                Some(ActivityFilter::Streaks),
            ),
            (
                "announcement",
                serde_json::json!({}),
                ActivityKind::Announcement,
                None,
            ),
            (
                "power-up",
                serde_json::json!({"powerUp": "celebration", "bits": 50}),
                ActivityKind::PowerUp,
                Some(ActivityFilter::Tips),
            ),
            (
                "redemption",
                serde_json::json!({"reward": "custom", "title": "Hydrate the Orc", "channelPoints": 500, "pointsName": "Orc Gold"}),
                ActivityKind::Redemption,
                Some(ActivityFilter::Rewards),
            ),
        ];
        for (index, (kind, details, want_kind, want_filter)) in cases.into_iter().enumerate() {
            let row = message(&format!("{:02}", index + 10), kind, details);
            let items = activity_items(&[row], &[], None);
            assert_eq!(items.len(), 1, "{kind} becomes one row");
            assert_eq!(items[0].kind, want_kind, "{kind}");
            assert_eq!(items[0].filter, want_filter, "{kind}");
            assert_eq!(items[0].follows, u64::from(kind == "follow"), "{kind}");
        }
        let redeem = message(
            "30",
            "redemption",
            serde_json::json!({"reward": "custom", "title": "Hydrate the Orc", "channelPoints": 500, "pointsName": "Orc Gold"}),
        );
        let items = activity_items(&[redeem], &[], None);
        assert_eq!(items[0].short, "Hydrate the Orc · 500 Orc Gold");
        assert_eq!(items[0].line, "Redeemed Hydrate the Orc · 500 Orc Gold");
    }

    /// The owner's 17 Dec stream: the counter read "+4" new X followers while
    /// X's follow subscription was live, no named follow arrived, and
    /// Activity showed nothing. The followers no row named are listed.
    #[test]
    fn follows_the_counter_read_but_no_row_named_are_still_listed() {
        let audience = x_audience(
            &[("2026-12-17T10:05:00Z", 3), ("2026-12-17T10:20:00Z", 1)],
            Some("2026-12-17T10:00:00Z"),
        );
        let items = activity_items(&[], &[], Some(&audience));
        let counts: Vec<u64> = items.iter().map(|item| item.follows).collect();
        assert_eq!(counts, vec![1, 3], "newest first");
        assert!(items.iter().all(|item| item.unnamed));
        assert_eq!(items[1].name, "3 new followers");
        assert_eq!(items[1].line, "3 new followers. X didn't say who followed.");
        let follows = follows_this_stream(&items, Some("2026-12-17T10:00:00Z"));
        assert_eq!(follows.total, 4);
        assert_eq!(follows.for_platform("x"), 4);
    }

    #[test]
    fn named_follows_cover_their_reads_and_nobody_is_counted_twice() {
        let audience = x_audience(
            &[("2026-12-17T10:05:00Z", 3), ("2026-12-17T10:20:00Z", 1)],
            Some("2026-12-17T10:00:00Z"),
        );
        let follow = |id: &str, at: &str| on("x", message(id, "follow", serde_json::json!({})), at);
        // Two named before the first read, and one that arrived just after
        // the second read: only one of the first read's three stays unnamed.
        let messages = vec![
            follow("01", "2026-12-17T10:02:00Z"),
            follow("02", "2026-12-17T10:04:00Z"),
            follow("03", "2026-12-17T10:20:05Z"),
        ];
        let items = activity_items(&messages, &[], Some(&audience));
        let unnamed: Vec<(String, u64)> = items
            .iter()
            .filter(|item| item.unnamed)
            .map(|item| (item.at.clone(), item.follows))
            .collect();
        assert_eq!(unnamed, vec![("2026-12-17T10:05:00Z".to_string(), 1)]);
        let follows = follows_this_stream(&items, Some("2026-12-17T10:00:00Z"));
        assert_eq!(follows.total, 4, "three named rows and one count");

        // More named rows than the reads saw (a read not taken yet): every
        // row counts, and no count row is added.
        let more = vec![
            follow("01", "2026-12-17T10:02:00Z"),
            follow("02", "2026-12-17T10:04:00Z"),
            follow("04", "2026-12-17T10:04:30Z"),
            follow("05", "2026-12-17T10:10:00Z"),
            follow("06", "2026-12-17T10:25:00Z"),
        ];
        let items = activity_items(&more, &[], Some(&audience));
        assert!(items.iter().all(|item| !item.unnamed));
        assert_eq!(follows_this_stream(&items, None).total, 5);

        // A read outside the current window is still covered by a named row
        // before it (that window may have closed since), and with no named
        // row before it the read stays whole.
        let outside = x_audience(&[("2026-12-17T09:55:00Z", 2)], Some("2026-12-17T10:00:00Z"));
        let items = activity_items(&[follow("07", "2026-12-17T09:54:00Z")], &[], Some(&outside));
        assert_eq!(follows_this_stream(&items, None).total, 2);
        let unnamed: Vec<u64> = items
            .iter()
            .filter(|item| item.unnamed)
            .map(|item| item.follows)
            .collect();
        assert_eq!(unnamed, vec![1]);
        let items = activity_items(&[], &[], Some(&outside));
        assert_eq!(follows_this_stream(&items, None).total, 2);
    }

    /// Review of PR #3180: the subscription named a follow at 10:05, the
    /// counter read it at 10:06, then the subscription closed at 10:10 (an X
    /// refresh failed) and reopened at 10:12. The backend keeps only the
    /// latest window, so the 10:06 read now falls outside it; the named row
    /// still covers it, and the follower shows once.
    #[test]
    fn a_reopened_subscription_never_shows_a_named_follower_twice() {
        let mut audience = x_audience(&[("2026-12-17T10:06:00Z", 1)], Some("2026-12-17T10:12:00Z"));
        let named = on(
            "x",
            message("01", "follow", serde_json::json!({})),
            "2026-12-17T10:05:00Z",
        );
        let items = activity_items(&[named], &[], Some(&audience));
        let follows: Vec<(bool, u64)> = items
            .iter()
            .filter(|item| item.kind == ActivityKind::Follow)
            .map(|item| (item.unnamed, item.follows))
            .collect();
        assert_eq!(follows, vec![(false, 1)], "one row, the named one");
        let plus = follows_this_stream(&items, Some("2026-12-17T10:00:00Z"));
        assert_eq!(plus.total, 1);
        assert_eq!(plus.for_platform("x"), 1);

        // The same with Twitch, closed by a reconnect.
        audience.platforms[0].platform = "twitch".into();
        let named = on(
            "twitch",
            message("02", "follow", serde_json::json!({})),
            "2026-12-17T10:05:00Z",
        );
        let items = activity_items(&[named], &[], Some(&audience));
        assert_eq!(follows_this_stream(&items, None).total, 1);
        assert!(items.iter().all(|item| !item.unnamed));
    }

    /// Delta review of PR #3180: the counter read the follow at 10:06, its
    /// named row came late at 10:08, then the subscription closed at 10:10
    /// and reopened at 12:12. The late row still covers the 10:06 read,
    /// though that read is outside the window now, and the follower shows once.
    #[test]
    fn a_late_named_row_covers_its_read_after_a_reopen() {
        let audience = x_audience(&[("2026-12-17T10:06:00Z", 1)], Some("2026-12-17T12:12:00Z"));
        let named = on(
            "x",
            message("01", "follow", serde_json::json!({})),
            "2026-12-17T10:08:00Z",
        );
        let items = activity_items(&[named], &[], Some(&audience));
        let follows: Vec<(bool, u64)> = items
            .iter()
            .filter(|item| item.kind == ActivityKind::Follow)
            .map(|item| (item.unnamed, item.follows))
            .collect();
        assert_eq!(follows, vec![(false, 1)], "one row, the named one");
        let plus = follows_this_stream(&items, Some("2026-12-17T10:00:00Z"));
        assert_eq!(plus.total, 1);
        assert_eq!(plus.for_platform("x"), 1);

        // Two late rows over one read: both rows stay, no count row is added.
        let two = vec![
            on(
                "x",
                message("01", "follow", serde_json::json!({})),
                "2026-12-17T10:08:00Z",
            ),
            on(
                "x",
                message("02", "follow", serde_json::json!({})),
                "2026-12-17T10:09:00Z",
            ),
        ];
        let items = activity_items(&two, &[], Some(&audience));
        assert!(items.iter().all(|item| !item.unnamed));
        assert_eq!(follows_this_stream(&items, None).total, 2);
    }

    #[test]
    fn plus_n_counts_only_this_streams_follows_per_platform() {
        let twitch = on(
            "twitch",
            message("01", "follow", serde_json::json!({})),
            "2026-12-17T09:59:00Z",
        );
        let kick = on(
            "kick",
            message("02", "follow", serde_json::json!({})),
            "2026-12-17T10:01:00Z",
        );
        let raid = on(
            "twitch",
            message("03", "raid", serde_json::json!({"viewerCount": 9})),
            "2026-12-17T10:02:00Z",
        );
        let audience = x_audience(&[("2026-12-17T10:03:00Z", 2)], None);
        let items = activity_items(&[twitch, kick, raid], &[], Some(&audience));
        let follows = follows_this_stream(&items, Some("2026-12-17T10:00:00Z"));
        assert_eq!(
            follows.total, 3,
            "the follow before the stream started is left out"
        );
        assert_eq!(follows.for_platform("x"), 2);
        assert_eq!(follows.for_platform("kick"), 1);
        assert_eq!(follows.for_platform("twitch"), 0);
        assert_eq!(follows_this_stream(&items, None).total, 4);
    }

    #[test]
    fn rows_are_newest_first_and_a_tie_puts_the_later_row_first() {
        let first = on(
            "twitch",
            message("01", "follow", serde_json::json!({})),
            "2026-12-17T10:00:00Z",
        );
        let second = on(
            "twitch",
            message("02", "raid", serde_json::json!({"viewerCount": 3})),
            "2026-12-17T10:00:00Z",
        );
        let newest = on(
            "twitch",
            message("03", "cheer", serde_json::json!({"bits": 5})),
            "2026-12-17T10:05:00Z",
        );
        let items = activity_items(&[first, second, newest], &[], None);
        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["03", "02", "01"]);
    }

    #[test]
    fn named_follows_newer_than_the_read_move_the_total() {
        let audience = x_audience(&[], Some("2026-12-17T10:00:00Z"));
        let follow = |id: &str, at: &str| on("x", message(id, "follow", serde_json::json!({})), at);
        let messages = vec![
            follow("01", "2026-12-17T10:29:00Z"),
            follow("02", "2026-12-17T10:31:00Z"),
            follow("02", "2026-12-17T10:31:00Z"),
            follow("03", "2026-12-17T10:32:00Z"),
        ];
        let live = with_live_follows(&audience, &messages);
        assert_eq!(live.platforms[0].total, Some(1_206));
        assert_eq!(live.platforms[0].delta, Some(2));
        assert_eq!(with_live_follows(&audience, &[]), audience);
    }

    #[test]
    fn thank_you_draft_matches_electron_wording_and_prefers_handle() {
        let follow = message("01", "follow", serde_json::json!({ "handle": "cool_user" }));
        let raid = message("02", "raid", serde_json::json!({ "viewerCount": 42 }));
        let streak = message(
            "03",
            "watch-streak",
            serde_json::json!({ "streakCount": 5 }),
        );
        let tip = message("04", "cheer", serde_json::json!({ "bits": 500 }));
        let redeem = message(
            "05",
            "redemption",
            serde_json::json!({ "reward": "custom", "title": "Hydrate" }),
        );
        let failed = DestinationEvent {
            id: "d1".into(),
            kind: "failed",
            target_id: "t".into(),
            platform: "youtube".into(),
            label: "Main".into(),
            message: None,
            at: "2026-11-10T10:00:06Z".into(),
        };
        let items = activity_items(&[follow, raid, streak, tip, redeem], &[failed], None);
        let by_kind = |kind: ActivityKind| items.iter().find(|i| i.kind == kind).unwrap();
        assert_eq!(
            thank_you_draft(by_kind(ActivityKind::Follow)),
            "Thanks for the follow, @cool_user!"
        );
        assert_eq!(
            thank_you_draft(by_kind(ActivityKind::Raid)),
            "Thanks for the raid, @Ada! Welcome in, everyone!"
        );
        assert_eq!(
            thank_you_draft(by_kind(ActivityKind::WatchStreak)),
            "Thanks for watching 5 streams in a row, @Ada!"
        );
        assert_eq!(
            thank_you_draft(by_kind(ActivityKind::Cheer)),
            "Thank you so much, @Ada!"
        );
        assert_eq!(
            thank_you_draft(by_kind(ActivityKind::Redemption)),
            "Thanks for redeeming, @Ada!"
        );
        assert_eq!(
            thank_you_draft(by_kind(ActivityKind::DestinationFailed)),
            ""
        );
    }
}
