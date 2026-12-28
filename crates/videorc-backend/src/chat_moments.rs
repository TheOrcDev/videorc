//! When a stream's chat was busiest (the stream report email): times to jump
//! to in the recording, and how many messages came in one minute there.
//! Numbers only, never what anyone wrote or who wrote it.
//!
//! [`crate::moments`] ranks chat peaks for the recording's own report. This
//! one is judged against the stream's normal minute, groups a long rush into
//! one moment and leaves out what isn't a viewer talking.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use rusqlite::params;
use serde::Serialize;

use crate::storage::Database;

/// The most moments a report names.
pub const MAX_CHAT_MOMENTS: usize = 5;
const MINUTE_MS: i64 = 60_000;
/// A rush is looked for in this many milliseconds of its busiest minute.
const BURST_MS: i64 = 20_000;
/// Chat answers what just happened, so a moment starts this much earlier.
const LEAD_IN_MS: i64 = 20_000;
/// Busy minutes that start closer together than this are one moment.
const SAME_MOMENT_MS: i64 = 2 * MINUTE_MS;
/// Fewer messages in a minute than this is never a moment.
const MIN_MESSAGES: u64 = 10;
/// One person flooding chat is not a moment.
const MIN_PEOPLE: usize = 3;
/// A platform whose messages all seem to come this late (or early) has no
/// time that can be trusted, so its messages are left out.
const MAX_CLOCK_GAP_MS: i64 = 120_000;
/// Two messages delayed alike, within this, are a platform's ordinary delay.
const SAME_DELAY_MS: i64 = 5_000;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportChatMoments {
    /// In time order, at most [`MAX_CHAT_MOMENTS`].
    pub moments: Vec<ReportChatMoment>,
    /// The stream was recorded, and the recording began with it.
    pub recorded: bool,
    /// The stream's normal minute (the median).
    pub usual_per_minute: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportChatMoment {
    /// Seconds from the start of the stream.
    pub at_seconds: u64,
    /// The most messages in one minute there.
    pub messages: u64,
}

/// One viewer's message: when, by this computer's clock, and who.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatLine {
    pub at: DateTime<Utc>,
    pub author: String,
}

/// The busiest moments of `lines` between `started_at` and `ended_at`;
/// `None` when nothing stood out.
pub fn busiest_moments(
    lines: &[ChatLine],
    started_at: DateTime<Utc>,
    ended_at: DateTime<Utc>,
    recorded: bool,
) -> Option<ReportChatMoments> {
    let length_ms = (ended_at - started_at).num_milliseconds();
    let mut chat: Vec<(i64, &str)> = lines
        .iter()
        .map(|line| {
            (
                (line.at - started_at).num_milliseconds(),
                line.author.as_str(),
            )
        })
        .filter(|(at, _)| (0..=length_ms).contains(at))
        .collect();
    chat.sort_unstable();
    let usual = usual_per_minute(&chat, length_ms);
    // Clearly above the normal minute, by more than chat varies by chance.
    let least = MIN_MESSAGES
        .max(usual * 2)
        .max(usual + (5.0 * (usual as f64).sqrt()).ceil() as u64);

    // The minute that starts at each message: busy, and with enough people
    // in it, so one person's flood never stands in for the rush beside it.
    let mut busy: Vec<(usize, usize)> = Vec::new();
    let mut people: HashMap<&str, usize> = HashMap::new();
    let mut end = 0;
    for (start, (from, author)) in chat.iter().enumerate() {
        while end < chat.len() && chat[end].0 < from + MINUTE_MS {
            *people.entry(chat[end].1).or_default() += 1;
            end += 1;
        }
        if (end - start) as u64 >= least && people.len() >= MIN_PEOPLE {
            busy.push((start, end));
        }
        if let Some(count) = people.get_mut(author) {
            *count -= 1;
            if *count == 0 {
                people.remove(author);
            }
        }
    }
    let mut moments: Vec<ReportChatMoment> = busy
        .chunk_by(|(a, _), (b, _)| chat[*b].0 - chat[*a].0 < SAME_MOMENT_MS)
        .filter_map(|group| {
            // Of equally busy minutes the first, so a tie never moves.
            let (start, end) = *group.iter().rev().max_by_key(|(start, end)| end - start)?;
            let minute = &chat[start..end];
            Some(ReportChatMoment {
                at_seconds: ((rush_starts(minute) - LEAD_IN_MS).max(0) / 1_000) as u64,
                messages: minute.len() as u64,
            })
        })
        .collect();
    moments.sort_by_key(|moment| moment.at_seconds);
    // Two rushes at the very start can share 0:00:00: the busier one stays.
    moments.dedup_by(|later, kept| {
        let same = later.at_seconds == kept.at_seconds;
        if same {
            kept.messages = kept.messages.max(later.messages);
        }
        same
    });
    moments.sort_by_key(|moment| (std::cmp::Reverse(moment.messages), moment.at_seconds));
    moments.truncate(MAX_CHAT_MOMENTS);
    moments.sort_by_key(|moment| moment.at_seconds);
    (!moments.is_empty()).then_some(ReportChatMoments {
        moments,
        recorded,
        usual_per_minute: usual,
    })
}

/// The median of the stream's whole minutes, quiet ones included.
fn usual_per_minute(chat: &[(i64, &str)], length_ms: i64) -> u64 {
    let minutes = usize::try_from(length_ms / MINUTE_MS).unwrap_or(0);
    if minutes == 0 {
        return 0;
    }
    let mut counts = vec![0u64; minutes];
    for (at, _) in chat {
        if let Some(count) = counts.get_mut((at / MINUTE_MS) as usize) {
            *count += 1;
        }
    }
    counts.sort_unstable();
    counts[minutes / 2]
}

/// Where the densest [`BURST_MS`] of a busy minute begins.
fn rush_starts(minute: &[(i64, &str)]) -> i64 {
    minute
        .iter()
        .map(|(from, _)| {
            let count = minute
                .iter()
                .filter(|(at, _)| (*from..from + BURST_MS).contains(at))
                .count();
            (count, *from)
        })
        .max_by_key(|(count, from)| (*count, std::cmp::Reverse(*from)))
        .map_or(0, |(_, from)| from)
}

/// A saved chat row, with the times as the row has them.
struct SavedRow {
    platform: String,
    author: String,
    published_at: Option<DateTime<Utc>>,
    received_at: Option<DateTime<Utc>>,
}

/// The viewers' chat of `sessions`: no bots, no `!commands`, not the
/// streamer, nothing removed, each message once.
pub fn session_chat_lines(
    database: &Database,
    sessions: &[String],
) -> anyhow::Result<Vec<ChatLine>> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    let conn = database.lock()?;
    // The streamer's own bot marks (plan 225). A store that isn't there or
    // can't be read marks nobody.
    let marked_bots: HashSet<String> = conn
        .prepare(
            "SELECT accounts.account_key FROM community_accounts AS accounts
             JOIN community_people AS people ON people.id = accounts.person_id
             WHERE people.status = 'bot'",
        )
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()
        })
        .unwrap_or_default();
    let mut statement = conn.prepare(
        "SELECT platform, provider_message_id, COALESCE(author_id, ''), author_name,
                author_roles_json, published_at, received_at, message_text
         FROM live_chat_messages
         WHERE session_id = ?1 AND is_deleted = 0
           AND event_type IN ('\"message\"', '\"paid\"')",
    )?;
    for session_id in sessions {
        let mut found = statement.query(params![session_id])?;
        while let Some(row) = found.next()? {
            let platform: String = row.get(0)?;
            let message_id: String = row.get(1)?;
            let author_id: String = row.get(2)?;
            let author_name: String = row.get(3)?;
            let roles: Vec<String> =
                serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or_default();
            let text: String = row.get(7)?;
            let author = if author_id.is_empty() {
                format!("{platform}:{author_name}")
            } else {
                format!("{platform}:{author_id}")
            };
            if crate::chat_commands::has_streamer_role(&roles)
                || crate::cohost_greetings::is_known_bot(&author_name)
                || marked_bots.contains(&author)
                || crate::chat_commands::first_word_command(&text).is_some()
                || !seen.insert((platform.clone(), message_id))
            {
                continue;
            }
            rows.push(SavedRow {
                platform,
                author,
                published_at: parse_utc(&row.get::<_, String>(5)?),
                received_at: parse_utc(&row.get::<_, String>(6)?),
            });
        }
    }
    Ok(on_this_clock(rows))
}

fn parse_utc(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// Each message at the time it was sent, by this computer's clock.
///
/// After a reconnect a platform hands over old messages all at once, so the
/// time they arrived would look like a rush. The platform's own time is used
/// instead, moved by the shortest delay two messages there share: that is
/// the ordinary delay plus any difference between the two clocks. One message
/// with a wrong time shares its delay with nobody, and none is ever placed
/// after the moment it arrived.
fn on_this_clock(rows: Vec<SavedRow>) -> Vec<ChatLine> {
    let mut delays: HashMap<String, Vec<i64>> = HashMap::new();
    for row in &rows {
        if let (Some(published), Some(received)) = (row.published_at, row.received_at) {
            delays
                .entry(row.platform.clone())
                .or_default()
                .push((received - published).num_milliseconds());
        }
    }
    let ordinary: HashMap<String, i64> = delays
        .into_iter()
        .filter_map(|(platform, mut delays)| {
            delays.sort_unstable();
            let shared = delays
                .windows(2)
                .find(|pair| pair[1] - pair[0] <= SAME_DELAY_MS)?[0];
            (shared.abs() <= MAX_CLOCK_GAP_MS).then_some((platform, shared))
        })
        .collect();
    rows.into_iter()
        .filter_map(|row| {
            let delay = chrono::TimeDelta::milliseconds(*ordinary.get(&row.platform)?);
            let sent = row.published_at? + delay;
            Some(ChatLine {
                at: row.received_at.map_or(sent, |received| sent.min(received)),
                author: row.author,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: i64) -> DateTime<Utc> {
        parse_utc("2026-11-14T18:00:00Z").unwrap() + chrono::TimeDelta::seconds(seconds)
    }

    /// `count` messages from `from`, one every `every_ms`, by ten people.
    fn chat(from: i64, count: i64, every_ms: i64) -> Vec<ChatLine> {
        (0..count)
            .map(|index| ChatLine {
                at: at(from) + chrono::TimeDelta::milliseconds(index * every_ms),
                author: format!("twitch:{}", index % 10),
            })
            .collect()
    }

    fn found(lines: &[ChatLine], length: i64) -> Vec<(u64, u64)> {
        busiest_moments(lines, at(0), at(length), true)
            .map(|found| {
                let each = found.moments.iter();
                each.map(|moment| (moment.at_seconds, moment.messages))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_quiet_or_even_stream_has_no_moments() {
        assert_eq!(found(&[], 3_600), vec![]);
        // Three messages, then nine in a minute: still a quiet stream.
        assert_eq!(found(&chat(600, 3, 5_000), 3_600), vec![]);
        assert_eq!(found(&chat(600, 9, 2_000), 3_600), vec![]);
        // Busy all the time is this stream's normal.
        assert_eq!(found(&chat(0, 3_600, 1_000), 3_600), vec![]);
        // One person flooding chat.
        let mut flood = chat(600, 40, 500);
        flood.iter_mut().for_each(|line| line.author = "x:1".into());
        assert_eq!(found(&flood, 3_600), vec![]);
        assert_eq!(found(&chat(0, 40, 500), 0), vec![], "no length, no times");
        // A flood right after a rush never takes its place.
        let mut both = chat(600, 30, 500);
        both.extend(chat(690, 50, 500).into_iter().map(|line| ChatLine {
            author: "x:1".into(),
            ..line
        }));
        assert_eq!(found(&both, 3_600), vec![(580, 30)]);
    }

    #[test]
    fn one_rush_is_one_moment_a_little_before_it() {
        // Six a minute, and 40 messages in 20 s from 0:30:00.
        let mut lines = chat(0, 360, 10_000);
        lines.extend(chat(1_800, 40, 500));
        let report = busiest_moments(&lines, at(0), at(3_600), false).unwrap();
        assert_eq!(report.usual_per_minute, 6);
        assert!(!report.recorded);
        assert_eq!(report.moments.len(), 1);
        assert_eq!(report.moments[0].at_seconds, 1_780);
        assert!((44..=46).contains(&report.moments[0].messages));
    }

    #[test]
    fn a_long_rush_is_one_moment_at_its_peak() {
        // Ten busy minutes from 0:20:00, the busiest second at 0:26:00.
        let mut lines = chat(1_200, 300, 2_000);
        lines.extend(chat(1_560, 30, 600));
        let moments = found(&lines, 3_600);
        assert_eq!(moments.len(), 1, "{moments:?}");
        assert!((1_535..=1_545).contains(&moments[0].0), "{moments:?}");
    }

    #[test]
    fn at_most_the_five_busiest_in_time_order() {
        let mut lines = Vec::new();
        for (index, count) in [20, 60, 30, 15, 50, 40, 12].into_iter().enumerate() {
            lines.extend(chat(600 * (index as i64 + 1), count, 300));
        }
        let moments = found(&lines, 5_400);
        assert_eq!(
            moments,
            vec![
                (580, 20),
                (1_180, 60),
                (1_780, 30),
                (2_980, 50),
                (3_580, 40)
            ]
        );
        // A rush in the first seconds never starts before the stream.
        assert_eq!(found(&chat(5, 30, 300), 3_600), vec![(0, 30)]);
        // Chat from before the stream, or after it, is not in it.
        assert_eq!(found(&chat(-600, 30, 300), 3_600), vec![]);
        assert_eq!(found(&chat(3_700, 30, 300), 3_600), vec![]);
    }

    fn row(platform: &str, published: Option<i64>, received: Option<i64>) -> SavedRow {
        SavedRow {
            platform: platform.into(),
            author: format!("{platform}:1"),
            published_at: published.map(at),
            received_at: received.map(at),
        }
    }

    #[test]
    fn messages_handed_over_after_a_reconnect_keep_their_own_times() {
        let lines = on_this_clock(vec![
            row("twitch", Some(100), Some(101)),
            row("twitch", Some(110), Some(112)),
            row("twitch", Some(200), Some(900)),
            row("twitch", Some(300), Some(900)),
            // Its clock is 30 s ahead of this computer's.
            row("youtube", Some(430), Some(401)),
            row("youtube", Some(440), Some(411)),
        ]);
        let times: Vec<_> = lines.iter().map(|line| line.at).collect();
        assert_eq!(
            times,
            vec![at(101), at(111), at(201), at(301), at(401), at(411)]
        );
    }

    #[test]
    fn one_wrong_time_never_moves_the_others() {
        for wrong in [160, 1_000] {
            let lines = on_this_clock(vec![
                row("twitch", Some(50), Some(51)),
                row("twitch", Some(wrong), Some(60)),
                row("twitch", Some(70), Some(72)),
            ]);
            let times: Vec<_> = lines.iter().map(|line| line.at).collect();
            assert_eq!(times, vec![at(51), at(60), at(71)]);
        }
    }

    #[test]
    fn a_message_without_a_time_that_can_be_trusted_is_left_out() {
        let lines = on_this_clock(vec![
            row("twitch", Some(100), Some(100)),
            row("twitch", Some(110), Some(110)),
            row("twitch", None, Some(200)),
            row("kick", None, None),
            // Only ever ten minutes late: late, or a wrong clock?
            row("youtube", Some(100), Some(700)),
            row("youtube", Some(101), Some(701)),
            // One message says nothing about its platform's delay.
            row("x", Some(100), Some(101)),
        ]);
        let times: Vec<_> = lines.iter().map(|line| line.at).collect();
        assert_eq!(times, vec![at(100), at(110)]);
    }
}
