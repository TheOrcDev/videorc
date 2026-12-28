//! The stream report email's summary (plan 237, Phase A): what one live
//! session looked like, in numbers only, built from the rows the session
//! already saved on this computer.
//!
//! - Watching: the viewer samples (`viewer_stats`, `stream-viewers` logs).
//!   Peak and average follow the Stream Manager's history
//!   (`stream-manager-stats.ts`, `viewersItem`): the largest `total` of one
//!   saved sample and the rounded mean of the totals, so the email and the
//!   app agree to the viewer.
//! - Chatted: `session_chat_authors` (`<platform>:<author id>` keys), plus the
//!   distinct people when plan 225's community store linked accounts.
//! - Support and community counts: the chat totals and Buddy's report (plan
//!   225 D15).
//! - New followers: one count per platform ([`new_followers`]) from the saved
//!   follower totals and the named follows; the support line's follows are
//!   their sum. YouTube's subscribers are the change of its total, with
//!   whether YouTube gave both readings unrounded.
//! - Busiest moments in chat: [`crate::chat_moments`], as times and counts.
//! - Total views: each platform's own cumulative view count (`stream-views`
//!   logs; today YouTube's `statistics.viewCount`), the latest valid read.
//!   Views, not people: never added across platforms, never "unique".
//!
//! Never a viewer's name, a message or a link. YouTube's numbers are in it
//! like every other platform's (owner, plan 237 D3, 2026-11-14): they pass
//! through videorc.com for the email, which the privacy policy says and the
//! next YouTube compliance report must tell Google. Once YouTube is
//! disconnected they are left out of every report made after it
//! ([`finish_report`]).

use chrono::{DateTime, TimeZone, Utc};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use crate::audience::{AudienceChange, AudienceMetric};
use crate::chat_moments::{ChatLine, ReportChatMoments, busiest_moments, session_chat_lines};
use crate::protocol::CohostReportCommunity;
use crate::storage::{Database, SessionChatTotals};
use crate::streaming::{StreamPlatform, stream_platform_from_id};
use crate::viewer_stats::{PlatformViewCount, ViewerSample, best_view_counts};

/// The wire version of `POST /api/desktop/stream-report`.
pub const STREAM_REPORT_VERSION: u32 = 1;
/// The most bars the watching chart carries.
pub const SERIES_BUCKETS: usize = 48;
/// The longest title the email shows, in characters.
pub const TITLE_MAX_CHARS: usize = 140;
/// Plan 237 D5: a live session shorter than this gets no email.
pub const MIN_STREAM_SECONDS: i64 = 5 * 60;
/// The largest count the web contract takes (`MAX_COUNT` in videorc-web's
/// `lib/stream-report/schema.ts`).
const REPORT_MAX_COUNT: u64 = 100_000_000;
/// How many earlier live sessions "since your last stream" looks through for
/// one with numbers.
const PREVIOUS_SESSIONS_SCAN: usize = 5;

// ---------------------------------------------------------------------------
// Wire shape (videorc-web `docs/stream-report-email.md`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StreamReport {
    pub version: u32,
    pub report_id: String,
    pub started_at: String,
    pub ended_at: String,
    /// The computer's offset from UTC when the stream started, so the email
    /// shows the streamer's own clock.
    pub utc_offset_minutes: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The platforms the stream went live to, in `StreamPlatform` order.
    pub platforms: Vec<StreamPlatform>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viewers: Option<ReportViewers>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat: Option<ReportChat>,
    /// Absent when nothing in chat stood out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_moments: Option<ReportChatMoments>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub audience: Vec<ReportAudience>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub support: Option<ReportSupport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub community: Option<ReportCommunity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_last: Option<ReportSinceLast>,
    /// Always sent by this version, so the web can tell "no platform gave a
    /// view count" (`byPlatform: []`) from a report made before views.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub views: Option<ReportViews>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportViews {
    /// Only platforms that gave their own total view count, in
    /// `StreamPlatform` order. Never summed into one number.
    pub by_platform: Vec<ReportPlatformViews>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportPlatformViews {
    pub platform: StreamPlatform,
    /// The platform's own cumulative count of views (not people).
    pub views: u64,
    /// When that count was last read, `2026-11-14T19:41:58Z`.
    pub read_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportViewers {
    /// The largest combined count of one sample.
    pub peak: u64,
    /// Seconds from the start to that sample.
    pub peak_at_seconds: u64,
    pub average: u64,
    /// The platforms whose counts are in the totals.
    pub coverage: Vec<StreamPlatform>,
    pub by_platform: Vec<ReportPlatformViewers>,
    /// At most [`SERIES_BUCKETS`] bars, oldest first: the largest total in
    /// each slice of the stream, `null` where no sample landed.
    pub series: Vec<Option<u64>>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportPlatformViewers {
    pub platform: StreamPlatform,
    pub peak: u64,
    /// The mean of this platform's counts over the samples that carry it.
    pub average: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportChat {
    pub messages: u64,
    /// Distinct chat accounts that sent a message or a paid message.
    pub chatters: u64,
    /// Distinct people, when plan 225 linked some of those accounts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub people: Option<u64>,
    pub by_platform: Vec<ReportPlatformChat>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportPlatformChat {
    pub platform: StreamPlatform,
    pub messages: u64,
    pub chatters: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportAudience {
    pub platform: StreamPlatform,
    pub metric: AudienceMetric,
    /// New followers, never negative; for subscribers the change of the
    /// total, negative when people left.
    pub delta: i64,
    /// Subscribers only: whether both totals behind `delta` were below 1,000,
    /// where YouTube doesn't round them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exact: Option<bool>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportSupport {
    pub bits: u64,
    pub supporters: u64,
    pub raids: u64,
    /// The sum of [`StreamReport::audience`]'s new followers.
    pub follows: u64,
    pub tips: Vec<ReportTip>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportTip {
    pub currency: String,
    pub amount_micros: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportCommunity {
    pub regulars_back: u32,
    pub new_regulars: u32,
    pub first_timers: u32,
    pub first_timers_stayed: u32,
    pub comebacks: u32,
    pub milestones: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportSinceLast {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_pct: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub average_pct: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chatters_delta: Option<i64>,
}

// ---------------------------------------------------------------------------
// The builder (pure)
// ---------------------------------------------------------------------------

/// Everything the builder reads, already loaded.
#[derive(Debug, Clone)]
pub struct ReportInput {
    pub report_id: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub utc_offset_minutes: i32,
    pub title: Option<String>,
    /// Where the stream went live (from its destinations); may be empty for
    /// an older session, then the data says.
    pub platforms: Vec<StreamPlatform>,
    pub samples: Vec<ViewerSample>,
    /// `session_chat_authors` rows: the `<platform>:<id>` key and its count.
    pub authors: Vec<(String, u64)>,
    pub chat_moments: Option<ReportChatMoments>,
    pub people: Option<u64>,
    pub totals: Option<SessionChatTotals>,
    pub audience: Vec<AudienceChange>,
    /// How many people a follow row names on each platform.
    pub named_follows: Vec<(StreamPlatform, u64)>,
    pub community: Option<CohostReportCommunity>,
    pub previous: Option<PreviousStream>,
    /// `stream-views` reads, any order; the builder keeps the latest in-session read.
    pub views: Vec<PlatformViewCount>,
}

/// The last live session's numbers, for "since your last stream" (D8).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviousStream {
    pub viewers: Option<ReportViewers>,
    pub chatters: Option<u64>,
}

fn sorted_platforms(mut platforms: Vec<StreamPlatform>) -> Vec<StreamPlatform> {
    platforms.sort_by_key(|platform| *platform as u8);
    platforms.dedup();
    platforms
}

fn rounded_mean(sum: u128, count: u128) -> u64 {
    if count == 0 {
        return 0;
    }
    u64::try_from((sum + count / 2) / count).unwrap_or(u64::MAX)
}

/// Peak, average, per-platform numbers and the chart from the saved samples.
/// `None` when no platform reported a count.
pub fn viewer_summary(
    samples: &[ViewerSample],
    started_at: DateTime<Utc>,
    ended_at: DateTime<Utc>,
) -> Option<ReportViewers> {
    // (at, total) per sample.
    let mut points: Vec<(DateTime<Utc>, u64)> = Vec::new();
    // platform → (peak, sum, samples)
    let mut by_platform: Vec<(StreamPlatform, u64, u128, u128)> = Vec::new();
    for sample in samples {
        let Ok(at) = DateTime::parse_from_rfc3339(&sample.at) else {
            continue;
        };
        let mut total = 0u64;
        let mut any = false;
        for entry in &sample.platforms {
            any = true;
            total = total.saturating_add(entry.count);
            match by_platform
                .iter_mut()
                .find(|(platform, ..)| *platform == entry.platform)
            {
                Some((_, peak, sum, count)) => {
                    *peak = (*peak).max(entry.count);
                    *sum += u128::from(entry.count);
                    *count += 1;
                }
                None => by_platform.push((entry.platform, entry.count, u128::from(entry.count), 1)),
            }
        }
        if any {
            points.push((at.with_timezone(&Utc), total));
        }
    }
    if points.is_empty() {
        return None;
    }
    points.sort_by_key(|(at, _)| *at);
    // The first sample with the largest total marks the peak.
    let (peak_at, peak) = points
        .iter()
        .copied()
        .fold(None::<(DateTime<Utc>, u64)>, |best, point| match best {
            Some(best) if best.1 >= point.1 => Some(best),
            _ => Some(point),
        })
        .unwrap_or((started_at, 0));
    let span_seconds = (ended_at - started_at).num_seconds().max(0);
    let peak_at_seconds = (peak_at - started_at)
        .num_seconds()
        .clamp(0, span_seconds.max(0));
    let sum: u128 = points.iter().map(|(_, total)| u128::from(*total)).sum();
    let average = rounded_mean(sum, points.len() as u128);
    by_platform.sort_by_key(|(platform, ..)| *platform as u8);
    Some(ReportViewers {
        peak,
        peak_at_seconds: u64::try_from(peak_at_seconds).unwrap_or(0),
        average,
        coverage: by_platform.iter().map(|(platform, ..)| *platform).collect(),
        by_platform: by_platform
            .iter()
            .map(|(platform, peak, sum, count)| ReportPlatformViewers {
                platform: *platform,
                peak: *peak,
                average: rounded_mean(*sum, *count),
            })
            .collect(),
        series: series(&points, started_at, span_seconds),
    })
}

/// One bar per sample when they fit; otherwise [`SERIES_BUCKETS`] equal
/// slices of the stream, each the largest total in it, `None` where no sample
/// landed (the chart never draws a zero nobody measured).
fn series(
    points: &[(DateTime<Utc>, u64)],
    started_at: DateTime<Utc>,
    span_seconds: i64,
) -> Vec<Option<u64>> {
    if points.len() <= SERIES_BUCKETS || span_seconds <= 0 {
        // Few samples, or no usable span: the samples themselves, newest
        // SERIES_BUCKETS at most.
        let skip = points.len().saturating_sub(SERIES_BUCKETS);
        return points
            .iter()
            .skip(skip)
            .map(|(_, total)| Some(*total))
            .collect();
    }
    let mut buckets: Vec<Option<u64>> = vec![None; SERIES_BUCKETS];
    let buckets_i64 = SERIES_BUCKETS as i64;
    for (at, total) in points {
        let offset = (*at - started_at).num_seconds().clamp(0, span_seconds);
        let index = usize::try_from((offset * buckets_i64 / span_seconds).min(buckets_i64 - 1))
            .unwrap_or(0);
        let bucket = &mut buckets[index];
        *bucket = Some(bucket.map_or(*total, |current| current.max(*total)));
    }
    buckets
}

/// Each platform's best known total view count (see
/// [`best_view_counts`]). A count past the web contract's bound, or a read
/// with a bad time, is left out rather than failing the whole report.
pub fn views_summary(reads: &[PlatformViewCount]) -> ReportViews {
    ReportViews {
        by_platform: best_view_counts(reads)
            .into_iter()
            .filter(|read| read.views <= REPORT_MAX_COUNT)
            .filter_map(|read| {
                Some(ReportPlatformViews {
                    platform: read.platform,
                    views: read.views,
                    read_at: parse_utc(&read.at)?
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                })
            })
            .collect(),
    }
}

/// Messages and chatters per platform from `session_chat_authors` rows.
pub fn chat_summary(authors: &[(String, u64)], people: Option<u64>) -> Option<ReportChat> {
    let mut by_platform: Vec<ReportPlatformChat> = Vec::new();
    for (key, messages) in authors {
        if *messages == 0 {
            continue;
        }
        let Some(platform) = key
            .split_once(':')
            .and_then(|(platform, _)| stream_platform_from_id(platform))
        else {
            continue;
        };
        match by_platform
            .iter_mut()
            .find(|entry| entry.platform == platform)
        {
            Some(entry) => {
                entry.messages = entry.messages.saturating_add(*messages);
                entry.chatters += 1;
            }
            None => by_platform.push(ReportPlatformChat {
                platform,
                messages: *messages,
                chatters: 1,
            }),
        }
    }
    if by_platform.is_empty() {
        return None;
    }
    by_platform.sort_by_key(|entry| entry.platform as u8);
    let messages = by_platform
        .iter()
        .fold(0u64, |sum, entry| sum.saturating_add(entry.messages));
    let chatters = by_platform
        .iter()
        .fold(0u64, |sum, entry| sum.saturating_add(entry.chatters));
    Some(ReportChat {
        messages,
        chatters,
        // Only a real merge is worth saying: fewer people than accounts.
        people: people.filter(|people| *people > 0 && *people < chatters),
        by_platform,
    })
}

fn percent_change(current: u64, previous: u64) -> Option<i64> {
    if previous == 0 {
        return None;
    }
    let change = (current as f64 - previous as f64) * 100.0 / previous as f64;
    Some(change.round() as i64)
}

/// Builds the report. Pure: the caller loaded every row.
pub fn build_report(input: ReportInput) -> StreamReport {
    let viewers = viewer_summary(&input.samples, input.started_at, input.ended_at);
    let chat = chat_summary(&input.authors, input.people);
    let view_reads = input
        .views
        .iter()
        .filter(|read| {
            (input.platforms.is_empty() || input.platforms.contains(&read.platform))
                && parse_utc(&read.at)
                    .is_some_and(|at| at >= input.started_at && at <= input.ended_at)
        })
        .cloned()
        .collect::<Vec<_>>();
    let views = views_summary(&view_reads);

    let audience = new_followers(&input.audience, &input.named_follows);

    // Where it went live: the destinations, else whatever the data shows.
    let mut platforms = input.platforms.clone();
    if platforms.is_empty() {
        platforms.extend(
            input
                .samples
                .iter()
                .flat_map(|sample| sample.platforms.iter().map(|entry| entry.platform)),
        );
        platforms.extend(input.authors.iter().filter_map(|(key, _)| {
            key.split_once(':')
                .and_then(|(platform, _)| stream_platform_from_id(platform))
        }));
        platforms.extend(audience.iter().map(|entry| entry.platform));
        platforms.extend(views.by_platform.iter().map(|entry| entry.platform));
    }
    let platforms = sorted_platforms(platforms);

    let support = match &input.totals {
        Some(SessionChatTotals::Available {
            supporters,
            bits,
            tips,
            raids,
            ..
        }) => {
            let support = ReportSupport {
                bits: *bits,
                supporters: *supporters,
                raids: *raids,
                follows: audience
                    .iter()
                    .filter(|entry| entry.metric == AudienceMetric::Followers)
                    .map(|entry| u64::try_from(entry.delta).unwrap_or(0))
                    .sum(),
                tips: tips
                    .iter()
                    .filter(|tip| tip.amount_micros > 0)
                    .map(|tip| ReportTip {
                        currency: tip.currency.clone(),
                        amount_micros: tip.amount_micros,
                    })
                    .collect(),
            };
            let any = support.bits > 0
                || support.supporters > 0
                || support.raids > 0
                || support.follows > 0
                || !support.tips.is_empty();
            any.then_some(support)
        }
        _ => None,
    };

    let community = input
        .community
        .as_ref()
        .filter(|community| !community.is_empty())
        .map(|community| ReportCommunity {
            regulars_back: community.regulars_back,
            new_regulars: community.new_regulars,
            first_timers: community.first_timers,
            first_timers_stayed: community.first_timers_stayed,
            comebacks: community.comebacks,
            milestones: u32::try_from(community.milestones.len()).unwrap_or(u32::MAX),
        })
        .filter(|community| {
            community.regulars_back > 0
                || community.new_regulars > 0
                || community.first_timers > 0
                || community.comebacks > 0
                || community.milestones > 0
        });

    let since_last = input.previous.as_ref().and_then(|previous| {
        let peak_pct = viewers
            .as_ref()
            .zip(previous.viewers.as_ref())
            .and_then(|(now, before)| percent_change(now.peak, before.peak));
        let average_pct = viewers
            .as_ref()
            .zip(previous.viewers.as_ref())
            .and_then(|(now, before)| percent_change(now.average, before.average));
        let chatters_delta = chat
            .as_ref()
            .map(|chat| chat.chatters)
            .zip(previous.chatters)
            .map(|(now, before)| now as i64 - before as i64);
        (peak_pct.is_some() || average_pct.is_some() || chatters_delta.is_some()).then_some(
            ReportSinceLast {
                peak_pct,
                average_pct,
                chatters_delta,
            },
        )
    });

    StreamReport {
        version: STREAM_REPORT_VERSION,
        report_id: input.report_id,
        started_at: input
            .started_at
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        ended_at: input
            .ended_at
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        utc_offset_minutes: input.utc_offset_minutes,
        title: input.title.as_deref().and_then(report_title),
        platforms,
        viewers,
        chat,
        chat_moments: input.chat_moments,
        audience,
        support,
        community,
        since_last,
        views: Some(views),
    }
}

/// What each platform gained: new followers, or the change in subscribers.
///
/// New followers are the net rise of the platform's total, never below the
/// follows it named (someone who left hides a new one) and never below zero.
/// Single rises are not added up: a total can flicker by itself.
fn new_followers(
    changes: &[AudienceChange],
    named: &[(StreamPlatform, u64)],
) -> Vec<ReportAudience> {
    let mut entries: Vec<ReportAudience> = changes
        .iter()
        .map(|entry| ReportAudience {
            platform: entry.platform,
            metric: entry.metric,
            delta: match entry.metric {
                AudienceMetric::Subscribers => entry.change,
                AudienceMetric::Followers => entry.change.max(0),
            },
            exact: (entry.metric == AudienceMetric::Subscribers).then_some(entry.exact),
        })
        .collect();
    for (platform, count) in named {
        let count = i64::try_from(*count).unwrap_or(i64::MAX);
        match entries.iter_mut().find(|entry| entry.platform == *platform) {
            Some(entry) if entry.metric == AudienceMetric::Followers => {
                entry.delta = entry.delta.max(count);
            }
            Some(_) => {}
            None => entries.push(ReportAudience {
                platform: *platform,
                metric: AudienceMetric::Followers,
                delta: count,
                exact: None,
            }),
        }
    }
    entries.sort_by_key(|entry| entry.platform as u8);
    entries
}

/// The title the email shows: trimmed, at most [`TITLE_MAX_CHARS`]
/// characters (an ellipsis marks a cut), `None` when empty.
pub fn report_title(title: &str) -> Option<String> {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        return None;
    }
    if title.chars().count() <= TITLE_MAX_CHARS {
        return Some(title);
    }
    let mut cut: String = title.chars().take(TITLE_MAX_CHARS - 1).collect();
    cut = cut.trim_end().to_string();
    cut.push('…');
    Some(cut)
}

/// The computer's offset from UTC at `at`, in minutes.
pub fn local_utc_offset_minutes(at: DateTime<Utc>) -> i32 {
    chrono::Local
        .from_utc_datetime(&at.naive_utc())
        .offset()
        .local_minus_utc()
        / 60
}

// ---------------------------------------------------------------------------
// Loading (SQLite)
// ---------------------------------------------------------------------------

/// The session columns the report reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFacts {
    pub title: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub mode: String,
    pub duration_ms: Option<i64>,
    /// It has a recording that didn't fail; it began with the session.
    pub recorded: bool,
}

impl SessionFacts {
    /// Went live: the mode names a stream (`stream`, `record+stream`).
    pub fn live(&self) -> bool {
        self.mode.contains("stream")
    }

    /// Has ended: a running session has no `ended_at` yet, and a report on
    /// it would cover nothing.
    pub fn ended(&self) -> bool {
        self.ended_at.is_some()
    }

    /// The end, or the start plus the duration, or the start.
    pub fn end(&self) -> DateTime<Utc> {
        self.ended_at.unwrap_or_else(|| {
            self.started_at + chrono::TimeDelta::milliseconds(self.duration_ms.unwrap_or(0).max(0))
        })
    }
}

fn parse_utc(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.with_timezone(&Utc))
}

pub fn session_facts(
    database: &Database,
    session_id: &str,
) -> anyhow::Result<Option<SessionFacts>> {
    let conn = database.lock()?;
    let row = conn
        .query_row(
            "SELECT title, started_at, ended_at, mode, duration_ms,
                    TRIM(COALESCE(output_path, '')) != '' AND status != 'failed'
                        AND COALESCE(finalization_state, '') != 'failed'
             FROM sessions WHERE id = ?1",
            params![session_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, bool>(5)?,
                ))
            },
        )
        .optional()?;
    Ok(row.and_then(
        |(title, started_at, ended_at, mode, duration_ms, recorded)| {
            Some(SessionFacts {
                title,
                started_at: parse_utc(&started_at)?,
                ended_at: ended_at.as_deref().and_then(parse_utc),
                mode,
                duration_ms,
                recorded,
            })
        },
    ))
}

/// The latest live session that has ended, for "Send the last one". A
/// stream still running is skipped (its report would cover nothing yet), and
/// so are the Screen and Camera rows of a separate-source take, which share
/// the take's start.
pub fn latest_ended_live_session(database: &Database) -> anyhow::Result<Option<String>> {
    let conn = database.lock()?;
    conn.query_row(
        "SELECT id FROM sessions
         WHERE library_hidden = 0
           AND mode LIKE '%stream%'
           AND ended_at IS NOT NULL
           AND (recording_role IS NULL OR recording_role NOT IN ('screen', 'camera'))
         ORDER BY started_at DESC
         LIMIT 1",
        [],
        |row| row.get(0),
    )
    .optional()
    .map_err(Into::into)
}

/// `session_chat_authors` rows for one session.
pub fn session_chat_authors(
    database: &Database,
    session_id: &str,
) -> anyhow::Result<Vec<(String, u64)>> {
    let conn = database.lock()?;
    let mut statement = conn.prepare(
        "SELECT author_key, message_count FROM session_chat_authors WHERE session_id = ?1",
    )?;
    let rows = statement.query_map(params![session_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;
    let mut authors = Vec::new();
    for row in rows {
        let (key, count) = row?;
        authors.push((key, u64::try_from(count).unwrap_or(0)));
    }
    Ok(authors)
}

/// How many people the follow rows name on each platform, each once.
fn session_named_follows(
    database: &Database,
    session_id: &str,
) -> anyhow::Result<Vec<(StreamPlatform, u64)>> {
    let conn = database.lock()?;
    let mut statement = conn.prepare(
        "SELECT platform, COUNT(DISTINCT COALESCE(NULLIF(author_id, ''), author_name))
         FROM live_chat_messages
         WHERE session_id = ?1 AND event_type = '\"follow\"' AND is_deleted = 0
           AND TRIM(author_name) != ''
         GROUP BY platform",
    )?;
    let rows = statement.query_map(params![session_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;
    let mut follows = Vec::new();
    for row in rows {
        let (platform, count) = row?;
        if let Some(platform) = stream_platform_from_id(&platform) {
            follows.push((platform, u64::try_from(count).unwrap_or(0)));
        }
    }
    Ok(follows)
}

/// Distinct people who chatted (plan 225's links), `None` when the community
/// store has nothing for this session or cannot be read.
pub fn session_people(database: &Database, session_id: &str) -> Option<u64> {
    let conn = database.lock().ok()?;
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(DISTINCT accounts.person_id)
             FROM community_attendance AS attendance
             JOIN community_accounts AS accounts
               ON accounts.account_key = attendance.account_key
             WHERE attendance.session_id = ?1",
            params![session_id],
            |row| row.get(0),
        )
        .ok()?;
    u64::try_from(count).ok().filter(|count| *count > 0)
}

/// Earlier live sessions, newest first.
fn previous_streamed_sessions(
    database: &Database,
    before: &str,
    limit: usize,
) -> anyhow::Result<Vec<String>> {
    let conn = database.lock()?;
    let mut statement = conn.prepare(
        "SELECT id FROM sessions
         WHERE library_hidden = 0 AND mode LIKE '%stream%' AND started_at < ?1
         ORDER BY started_at DESC
         LIMIT ?2",
    )?;
    let rows = statement.query_map(
        params![before, i64::try_from(limit).unwrap_or(i64::MAX)],
        |row| row.get::<_, String>(0),
    )?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

const YOUTUBE: StreamPlatform = StreamPlatform::Youtube;

/// Whether an author key (`<platform>:<id>`) is YouTube's.
fn is_youtube_author(key: &str) -> bool {
    key.split_once(':')
        .is_some_and(|(platform, _)| stream_platform_from_id(platform) == Some(YOUTUBE))
}

fn has_youtube_counts(samples: &[ViewerSample], authors: &[(String, u64)]) -> bool {
    let counted = |sample: &ViewerSample| {
        sample
            .platforms
            .iter()
            .any(|entry| entry.platform == YOUTUBE)
    };
    samples.iter().any(counted) || authors.iter().any(|(key, _)| is_youtube_author(key))
}

/// `lines` counts too: the chat of a session without totals, or of a room
/// that was live more than once, is known only from its messages.
fn has_youtube_numbers(input: &ReportInput, lines: &[ChatLine]) -> bool {
    has_youtube_counts(&input.samples, &input.authors)
        || lines.iter().any(|line| is_youtube_author(&line.author))
        || input
            .named_follows
            .iter()
            .any(|(platform, _)| *platform == YOUTUBE)
        || input.audience.iter().any(|entry| entry.platform == YOUTUBE)
        || input.views.iter().any(|read| read.platform == YOUTUBE)
        || matches!(
            &input.totals,
            Some(SessionChatTotals::Available { platforms, .. }) if platforms.contains(&YOUTUBE)
        )
}

/// Takes YouTube's numbers out of what a report is built from. Every other
/// platform keeps its own, and the combined numbers are theirs alone. What
/// can't be split by platform goes: the distinct people, the community counts
/// and the comparison with the last stream. The list of platforms stays: where
/// the stream went is the streamer's own setting.
fn remove_youtube_numbers(input: &mut ReportInput) {
    for sample in &mut input.samples {
        sample.platforms.retain(|entry| entry.platform != YOUTUBE);
        sample.total = sample
            .platforms
            .iter()
            .fold(0, |sum, entry| sum.saturating_add(entry.count));
    }
    input.samples.retain(|sample| !sample.platforms.is_empty());
    input.authors.retain(|(key, _)| !is_youtube_author(key));
    input.audience.retain(|entry| entry.platform != YOUTUBE);
    input
        .named_follows
        .retain(|(platform, _)| *platform != YOUTUBE);
    input.views.retain(|read| read.platform != YOUTUBE);
    input.people = None;
    input.community = None;
    input.previous = None;
}

/// The last step of every report, right before it is sent: the numbers of a
/// YouTube account that has been disconnected since `began` are left out (the
/// privacy policy promises they go at once), then the report is built.
/// `counted` is the session whose whole totals are in `input`.
fn finish_report(
    database: &Database,
    mut input: ReportInput,
    mut lines: Vec<ChatLine>,
    recorded: bool,
    began: DateTime<Utc>,
    counted: Option<&str>,
) -> anyhow::Result<StreamReport> {
    if has_youtube_numbers(&input, &lines)
        && !database.youtube_numbers_allowed(began, input.ended_at)?
    {
        if let (Some(session_id), Some(totals)) = (counted, input.totals.as_mut()) {
            database.remove_youtube_support(session_id, totals)?;
        }
        remove_youtube_numbers(&mut input);
        lines.retain(|line| !is_youtube_author(&line.author));
    }
    input.chat_moments = busiest_moments(&lines, input.started_at, input.ended_at, recorded);
    Ok(build_report(input))
}

/// The most recent earlier live session that has numbers (D8). None when its
/// numbers include a YouTube account disconnected since: without them the two
/// streams can't be compared.
fn previous_stream(
    database: &Database,
    facts: &SessionFacts,
    started_at_raw: &str,
) -> Option<PreviousStream> {
    let ids = previous_streamed_sessions(database, started_at_raw, PREVIOUS_SESSIONS_SCAN).ok()?;
    for id in ids {
        let Ok(Some(previous)) = session_facts(database, &id) else {
            continue;
        };
        if previous.started_at >= facts.started_at {
            continue;
        }
        let samples =
            crate::viewer_stats::session_viewer_history(database, &id).unwrap_or_default();
        let viewers = viewer_summary(&samples, previous.started_at, previous.end());
        let authors = session_chat_authors(database, &id).unwrap_or_default();
        if has_youtube_counts(&samples, &authors)
            && !database
                .youtube_numbers_allowed(previous.started_at, previous.end())
                .unwrap_or(false)
        {
            return None;
        }
        let chatters = chat_summary(&authors, None).map(|chat| chat.chatters);
        if viewers.is_some() || chatters.is_some() {
            return Some(PreviousStream { viewers, chatters });
        }
    }
    None
}

fn raw_started_at(database: &Database, session_id: &str) -> Option<String> {
    let conn = database.lock().ok()?;
    conn.query_row(
        "SELECT started_at FROM sessions WHERE id = ?1",
        params![session_id],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
}

/// Loads every row of a session and builds its report. `None` when the
/// session is gone, never went live, or has not ended.
pub fn load_report(
    database: &Database,
    session_id: &str,
    report_id: String,
    platforms: Vec<StreamPlatform>,
) -> anyhow::Result<Option<StreamReport>> {
    let Some(facts) = session_facts(database, session_id)? else {
        return Ok(None);
    };
    if !facts.live() || !facts.ended() {
        return Ok(None);
    }
    let samples = crate::viewer_stats::session_viewer_history(database, session_id)?;
    let authors = session_chat_authors(database, session_id)?;
    let totals = database.session_chat_totals(session_id)?;
    let audience = crate::audience::session_audience_change(database, session_id)?;
    let named_follows = session_named_follows(database, session_id)?;
    let community = database
        .get_cohost_report(session_id)?
        .and_then(|report| report.community);
    let people = session_people(database, session_id);
    let views = crate::viewer_stats::session_view_counts(database, session_id)?;
    let previous = raw_started_at(database, session_id)
        .and_then(|raw| previous_stream(database, &facts, &raw));
    let lines = session_chat_lines(database, &[session_id.to_string()])?;
    let input = ReportInput {
        report_id,
        started_at: facts.started_at,
        ended_at: facts.end(),
        utc_offset_minutes: local_utc_offset_minutes(facts.started_at),
        title: Some(facts.title.clone()),
        platforms,
        samples,
        authors,
        chat_moments: None,
        people,
        totals,
        audience,
        named_follows,
        community,
        previous,
        views,
    };
    finish_report(
        database,
        input,
        lines,
        facts.recorded,
        facts.started_at,
        Some(session_id),
    )
    .map(Some)
}

/// Plan 249 S25: what one cloud live interval's report reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntervalReportSource {
    pub show_id: String,
    pub interval_id: String,
    /// Local sessions that fed this interval (solo cloud); empty for a room,
    /// whose rows are kept under the show id.
    pub sessions: Vec<String>,
    /// The server's interval: first leg live, and its end.
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
}

fn show_interval_count(database: &Database, show_id: &str) -> anyhow::Result<i64> {
    let conn = database.lock()?;
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM cloud_live_intervals WHERE show_id = ?1 AND live_since IS NOT NULL",
        params![show_id],
        |row| row.get(0),
    )?)
}

/// Builds the report of one cloud live interval: its time is the server's
/// interval (an open room off air is never counted), its viewer and view
/// reads are the ones inside it. Counts kept for a whole session (chat,
/// audience, community) are used only when they describe this interval
/// alone: one feeding session, or a room show with this one interval.
/// `None` when the interval never lasted.
pub fn load_interval_report(
    database: &Database,
    source: &IntervalReportSource,
    report_id: String,
    platforms: Vec<StreamPlatform>,
) -> anyhow::Result<Option<StreamReport>> {
    if source.ended_at <= source.started_at {
        return Ok(None);
    }
    let room = source.sessions.is_empty();
    let sources: Vec<String> = if room {
        vec![source.show_id.clone()]
    } else {
        source.sessions.clone()
    };
    let mut samples = Vec::new();
    let mut views = Vec::new();
    let mut authors: Vec<(String, u64)> = Vec::new();
    for session_id in &sources {
        // A feeding session can predate the interval (a resume, a leg live
        // before the show): only samples inside the interval count.
        samples.extend(
            crate::viewer_stats::session_viewer_history(database, session_id)?
                .into_iter()
                .filter(|sample| {
                    DateTime::parse_from_rfc3339(&sample.at).is_ok_and(|at| {
                        let at = at.with_timezone(&Utc);
                        at >= source.started_at && at <= source.ended_at
                    })
                }),
        );
        views.extend(crate::viewer_stats::session_view_counts(
            database, session_id,
        )?);
        // One chatter in two feeding sessions is still one chatter.
        for (key, count) in session_chat_authors(database, session_id)? {
            match authors.iter_mut().find(|(known, _)| *known == key) {
                Some((_, total)) => *total = total.saturating_add(count),
                None => authors.push((key, count)),
            }
        }
    }
    let whole = if room {
        show_interval_count(database, &source.show_id)? <= 1
    } else {
        sources.len() == 1
    };
    if room && !whole {
        authors.clear();
    }
    let single = whole.then(|| sources[0].as_str());
    let facts = sources
        .iter()
        .find_map(|id| session_facts(database, id).ok().flatten());
    // The recording began with its session, which can be earlier than the
    // interval: the times match it only when both began together.
    let recorded = !room
        && sources.len() == 1
        && facts.as_ref().is_some_and(|facts| {
            facts.recorded && (facts.started_at - source.started_at).num_seconds().abs() <= 2
        });
    let lines = session_chat_lines(database, &sources)?;
    // A feeding session's counts can start before the interval does.
    let began = sources
        .iter()
        .filter_map(|id| session_facts(database, id).ok().flatten())
        .map(|facts| facts.started_at)
        .fold(source.started_at, std::cmp::min);
    let title = facts.map(|facts| facts.title);
    let (totals, audience, named_follows, community, people) = match single {
        Some(id) => (
            database.session_chat_totals(id)?,
            crate::audience::session_audience_change(database, id)?,
            session_named_follows(database, id)?,
            database
                .get_cohost_report(id)?
                .and_then(|report| report.community),
            session_people(database, id),
        ),
        None => (None, Vec::new(), Vec::new(), None, None),
    };
    let input = ReportInput {
        report_id,
        started_at: source.started_at,
        ended_at: source.ended_at,
        utc_offset_minutes: local_utc_offset_minutes(source.started_at),
        title,
        platforms,
        samples,
        authors,
        chat_moments: None,
        people,
        totals,
        audience,
        named_follows,
        community,
        // "Since your last stream" compares local sessions; an interval is
        // not one, so it says nothing rather than compare unlike things.
        previous: None,
        views,
    };
    finish_report(database, input, lines, recorded, began, single).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::SessionChatTipTotal;
    use crate::stream_report_email::tests_support::connect_youtube;
    use crate::viewer_stats::ViewerPlatformCount;

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-14T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            + chrono::TimeDelta::seconds(seconds)
    }

    fn sample(seconds: i64, counts: &[(StreamPlatform, u64)]) -> ViewerSample {
        ViewerSample {
            session_id: "s".to_string(),
            platforms: counts
                .iter()
                .map(|(platform, count)| ViewerPlatformCount {
                    platform: *platform,
                    count: *count,
                })
                .collect(),
            total: counts.iter().map(|(_, count)| count).sum(),
            at: at(seconds).to_rfc3339(),
        }
    }

    fn input() -> ReportInput {
        ReportInput {
            report_id: "00000000-0000-4000-8000-000000000001".to_string(),
            started_at: at(0),
            ended_at: at(3_600),
            utc_offset_minutes: 60,
            title: Some("Building a Rust TUI".to_string()),
            platforms: vec![StreamPlatform::Twitch, StreamPlatform::Youtube],
            samples: Vec::new(),
            authors: Vec::new(),
            chat_moments: None,
            people: None,
            totals: None,
            audience: Vec::new(),
            named_follows: Vec::new(),
            community: None,
            previous: None,
            views: Vec::new(),
        }
    }

    use StreamPlatform::{Kick, Twitch, X, Youtube};

    #[test]
    fn total_views_select_the_latest_read_inside_the_stream_window() {
        let mut data = input();
        data.views = vec![
            PlatformViewCount {
                platform: Youtube,
                views: 1203,
                at: at(300).to_rfc3339(),
            },
            PlatformViewCount {
                platform: Youtube,
                views: 1200,
                at: at(600).to_rfc3339(),
            },
            PlatformViewCount {
                platform: Youtube,
                views: 9999,
                at: at(3601).to_rfc3339(),
            },
            PlatformViewCount {
                platform: Kick,
                views: 500,
                at: at(600).to_rfc3339(),
            },
        ];
        let report = build_report(data);
        let rows = report.views.unwrap().by_platform;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].platform, Youtube);
        assert_eq!(rows[0].views, 1200);
        assert_eq!(rows[0].read_at, "2026-11-14T18:10:00Z");
    }

    #[test]
    fn no_samples_means_no_viewers_block() {
        assert_eq!(viewer_summary(&[], at(0), at(600)), None);
        let report = build_report(input());
        assert_eq!(report.viewers, None);
        assert_eq!(report.chat, None);
        assert_eq!(report.support, None);
        assert_eq!(report.since_last, None);
        let json = serde_json::to_value(&report).unwrap();
        assert!(json.get("viewers").is_none());
        assert!(json.get("audience").is_none());
        assert_eq!(json["platforms"], serde_json::json!(["youtube", "twitch"]));
        assert!(json.get("youtubeOmitted").is_none());
        assert_eq!(json["utcOffsetMinutes"], 60);
    }

    #[test]
    fn one_platform_peak_and_average_match_the_stream_manager() {
        let samples = vec![
            sample(60, &[(Twitch, 10)]),
            sample(120, &[(Twitch, 25)]),
            sample(180, &[(Twitch, 20)]),
        ];
        let viewers = viewer_summary(&samples, at(0), at(600)).unwrap();
        assert_eq!(viewers.peak, 25);
        assert_eq!(viewers.peak_at_seconds, 120);
        // (10 + 25 + 20) / 3 = 18.33 → 18, as Math.round in the app.
        assert_eq!(viewers.average, 18);
        assert_eq!(viewers.coverage, vec![Twitch]);
        assert_eq!(viewers.series, vec![Some(10), Some(25), Some(20)]);
    }

    #[test]
    fn platforms_peak_at_different_moments() {
        let samples = vec![
            sample(60, &[(Youtube, 100), (Twitch, 10), (Kick, 5), (X, 1)]),
            sample(120, &[(Youtube, 40), (Twitch, 60), (Kick, 20), (X, 9)]),
            sample(180, &[(Youtube, 80), (Twitch, 30), (Kick, 10), (X, 2)]),
        ];
        let viewers = viewer_summary(&samples, at(0), at(600)).unwrap();
        assert_eq!(viewers.peak, 129);
        assert_eq!(viewers.peak_at_seconds, 120);
        let peaks: u64 = viewers.by_platform.iter().map(|entry| entry.peak).sum();
        assert_eq!(peaks, 100 + 60 + 20 + 9);
        assert!(peaks > viewers.peak, "platform peaks add up to more");
        assert_eq!(viewers.coverage, vec![Youtube, Twitch, Kick, X]);
        assert_eq!(viewers.by_platform[0].average, 73); // (100+40+80)/3
    }

    #[test]
    fn a_platform_that_drops_out_averages_over_its_own_samples() {
        let samples = vec![
            sample(60, &[(Twitch, 10), (Kick, 4)]),
            sample(120, &[(Twitch, 20)]),
            sample(180, &[(Twitch, 30)]),
        ];
        let viewers = viewer_summary(&samples, at(0), at(600)).unwrap();
        let kick = viewers
            .by_platform
            .iter()
            .find(|entry| entry.platform == Kick)
            .unwrap();
        assert_eq!((kick.peak, kick.average), (4, 4));
        assert_eq!(viewers.average, 21); // (14 + 20 + 30) / 3 = 21.33
    }

    #[test]
    fn youtube_counts_like_every_platform_in_every_block() {
        // Plan 237 D3 (owner, 2026-11-14): YouTube's numbers are in the email.
        let mut report_input = input();
        report_input.samples = vec![
            sample(60, &[(Youtube, 100), (Twitch, 10)]),
            sample(120, &[(Youtube, 200)]),
            sample(180, &[(Youtube, 50), (Twitch, 30)]),
        ];
        report_input.authors = vec![
            ("youtube:a".to_string(), 5),
            ("twitch:b".to_string(), 2),
            ("twitch:c".to_string(), 1),
        ];
        report_input.totals = Some(SessionChatTotals::Available {
            session_id: "s".to_string(),
            revision: 1,
            message_count: 8,
            chatters: 3,
            platforms: vec![Youtube, Twitch],
            follows: 2,
            supporters: 4,
            bits: 100,
            tips: vec![SessionChatTipTotal {
                currency: "USD".to_string(),
                amount_micros: 5_000_000,
            }],
            raids: 1,
        });
        report_input.community = Some(CohostReportCommunity {
            regulars_back: 3,
            ..Default::default()
        });
        report_input.audience = vec![
            changed(Youtube, AudienceMetric::Subscribers, 7),
            changed(Twitch, AudienceMetric::Followers, 2),
        ];
        let report = build_report(report_input);
        let viewers = report.viewers.unwrap();
        assert_eq!(viewers.coverage, vec![Youtube, Twitch]);
        assert_eq!(viewers.peak, 200);
        assert_eq!(viewers.peak_at_seconds, 120);
        assert_eq!(viewers.average, 130); // (110 + 200 + 80) / 3
        let chat = report.chat.unwrap();
        assert_eq!((chat.messages, chat.chatters), (8, 3));
        assert_eq!(chat.by_platform[0].platform, Youtube);
        assert_eq!(report.audience.len(), 2);
        assert_eq!(report.audience[0].platform, Youtube);
        assert_eq!(report.audience[0].metric, AudienceMetric::Subscribers);
        let support = report.support.unwrap();
        assert_eq!(
            (
                support.bits,
                support.raids,
                support.follows,
                support.supporters
            ),
            (100, 1, 2, 4)
        );
        assert_eq!(support.tips.len(), 1);
        assert_eq!(report.community.unwrap().regulars_back, 3);
    }

    fn changed(platform: StreamPlatform, metric: AudienceMetric, change: i64) -> AudienceChange {
        AudienceChange {
            platform,
            metric,
            change,
            exact: true,
        }
    }

    #[test]
    fn new_followers_are_the_net_rise_and_never_fewer_than_the_named_ones() {
        let count = |change: i64, named: &[(StreamPlatform, u64)]| {
            new_followers(&[changed(Twitch, AudienceMetric::Followers, change)], named)[0].delta
        };
        assert_eq!(count(5, &[(Twitch, 2)]), 5);
        assert_eq!(count(1, &[(Twitch, 2)]), 2);
        assert_eq!(count(-3, &[(Twitch, 2)]), 2);
        assert_eq!(count(-3, &[]), 0);
        // No total was ever read, or none exists.
        let kick = new_followers(&[], &[(Kick, 2)]);
        assert_eq!((kick[0].platform, kick[0].delta), (Kick, 2));
        let youtube = changed(Youtube, AudienceMetric::Subscribers, -4);
        assert_eq!(new_followers(&[youtube], &[])[0].delta, -4);
    }

    /// The stream of 24 Dec 2026: Twitch's total rose by 5 and named two of
    /// them; X's went up by two and down again. The email said "+5" and "2 new
    /// follows". Read from saved rows, as an old session is.
    #[test]
    fn the_support_line_is_the_sum_of_the_tables_new_followers() {
        let database = Database::open_in_memory_for_tests();
        connect_youtube(&database, "channel-1", "2026-11-01T00:00:00Z");
        crate::stream_report_email::tests_support::seed_live_session(
            &database,
            "live-1",
            "2026-11-14T18:00:00Z",
            "2026-11-14T19:00:00Z",
        );
        database
            .lock()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO session_chat_totals (session_id, totals_json) VALUES (?1, ?2)",
                params![
                    "live-1",
                    serde_json::to_string(&SessionChatTotals::empty("live-1")).unwrap()
                ],
            )
            .unwrap();
        let entry = |platform: &str, metric: &str, total: i64, change: i64| {
            serde_json::json!({
                "platform": platform, "metric": metric, "capability": "available",
                "total": total + change, "baseline": total, "delta": change,
                "at": at(10).to_rfc3339(),
            })
        };
        for (twitch, x) in [(0, 0), (1, 1), (2, 2), (4, 1), (5, 0)] {
            let snapshot = serde_json::json!({
                "sessionId": "live-1",
                "updatedAt": at(600).to_rfc3339(),
                "platforms": [
                    entry("twitch", "followers", 85, twitch),
                    entry("x", "followers", 11_378, x),
                    entry("youtube", "subscribers", 33_100, 0),
                ],
            });
            database
                .add_session_log(
                    "live-1",
                    crate::protocol::HealthLevel::Info,
                    crate::audience::AUDIENCE_LOG_CODE,
                    &snapshot.to_string(),
                    None,
                )
                .unwrap();
        }
        for (id, name, seconds) in [("1", "FirstFan", 760), ("2", "SecondFan", 1_560)] {
            let follow: crate::live_chat::LiveChatMessage =
                serde_json::from_value(serde_json::json!({
                    "id": format!("live-1:twitch:twitch:follow:{id}"),
                    "providerMessageId": format!("follow:{id}"),
                    "platform": "twitch", "sessionId": "live-1",
                    "authorId": id, "authorName": name,
                    "publishedAt": at(seconds).to_rfc3339(),
                    "receivedAt": at(seconds).to_rfc3339(),
                    "messageText": format!("{name} followed"),
                    "eventType": "follow", "details": { "kind": "follow" },
                }))
                .unwrap();
            database.save_live_chat_message(&follow).unwrap();
        }
        let report = load_report(
            &database,
            "live-1",
            "r".to_string(),
            vec![Youtube, Twitch, X],
        )
        .unwrap()
        .unwrap();
        let gained = |platform| {
            let entry = report.audience.iter().find(|row| row.platform == platform);
            entry.map(|row| row.delta)
        };
        assert_eq!(gained(Twitch), Some(5));
        assert_eq!(gained(X), Some(0));
        assert_eq!(gained(Youtube), Some(0));
        // Only YouTube's row says whether its totals were exact.
        let wire = serde_json::to_value(&report.audience).unwrap();
        for row in wire.as_array().unwrap() {
            let exact = (row["platform"] == "youtube").then_some(serde_json::json!(false));
            assert_eq!(row.get("exact"), exact.as_ref(), "{row}");
        }
        assert_eq!(report.support.unwrap().follows, 5);
    }

    #[test]
    fn a_legacy_chat_session_has_no_support_block() {
        let mut report_input = input();
        report_input.totals = Some(SessionChatTotals::LegacyUnavailable {
            session_id: "s".to_string(),
        });
        assert_eq!(build_report(report_input).support, None);
    }

    #[test]
    fn a_six_hour_stream_still_has_at_most_48_bars() {
        let samples: Vec<ViewerSample> = (0..360)
            .map(|minute| sample(minute * 60, &[(Twitch, minute as u64)]))
            .collect();
        let viewers = viewer_summary(&samples, at(0), at(6 * 3_600)).unwrap();
        assert_eq!(viewers.series.len(), SERIES_BUCKETS);
        assert!(viewers.series.iter().all(Option::is_some));
        assert_eq!(viewers.series.last().copied().flatten(), Some(359));
        assert_eq!(viewers.peak, 359);
    }

    #[test]
    fn a_gap_in_the_samples_leaves_empty_bars() {
        // 60 samples in the first 10 minutes of a 2-hour stream.
        let samples: Vec<ViewerSample> = (0..60)
            .map(|index| sample(index * 10, &[(Twitch, 5)]))
            .collect();
        let viewers = viewer_summary(&samples, at(0), at(7_200)).unwrap();
        assert_eq!(viewers.series.len(), SERIES_BUCKETS);
        assert_eq!(viewers.series[0], Some(5));
        assert_eq!(viewers.series[47], None, "nothing measured, nothing drawn");
    }

    #[test]
    fn chat_counts_accounts_per_platform_and_people_only_when_merged() {
        let authors = vec![
            ("twitch:1".to_string(), 3),
            ("twitch:2".to_string(), 1),
            ("kick:9".to_string(), 4),
            ("x:7".to_string(), 0),
            ("bogus".to_string(), 9),
        ];
        let chat = chat_summary(&authors, Some(2)).unwrap();
        assert_eq!((chat.messages, chat.chatters), (8, 3));
        assert_eq!(chat.people, Some(2));
        assert_eq!(chat.by_platform[0].platform, Twitch);
        assert_eq!(chat.by_platform[1].platform, Kick);
        // As many people as accounts: no merge to mention.
        assert_eq!(chat_summary(&authors, Some(3)).unwrap().people, None);
        assert_eq!(chat_summary(&[], Some(3)), None);
    }

    #[test]
    fn since_last_compares_peak_average_and_chatters() {
        let mut report_input = input();
        report_input.samples = vec![sample(60, &[(Twitch, 123)])];
        report_input.authors = vec![("twitch:1".to_string(), 1), ("twitch:2".to_string(), 1)];
        report_input.previous = Some(PreviousStream {
            viewers: viewer_summary(&[sample(60, &[(Twitch, 100)])], at(0), at(600)),
            chatters: Some(5),
        });
        let since = build_report(report_input.clone()).since_last.unwrap();
        assert_eq!(since.peak_pct, Some(23));
        assert_eq!(since.average_pct, Some(23));
        assert_eq!(since.chatters_delta, Some(-3));
        // No earlier stream, or one without numbers: no comparison.
        report_input.previous = Some(PreviousStream::default());
        assert_eq!(build_report(report_input.clone()).since_last, None);
        report_input.previous = None;
        assert_eq!(build_report(report_input).since_last, None);
    }

    #[test]
    fn titles_are_trimmed_and_cut() {
        assert_eq!(report_title("   "), None);
        assert_eq!(report_title("  Hi \n there "), Some("Hi there".to_string()));
        let long = "a".repeat(200);
        let cut = report_title(&long).unwrap();
        assert_eq!(cut.chars().count(), TITLE_MAX_CHARS);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn platforms_come_from_the_data_when_no_destination_was_seen() {
        let mut report_input = input();
        report_input.platforms = Vec::new();
        report_input.samples = vec![sample(60, &[(Kick, 3)])];
        report_input.authors = vec![("x:1".to_string(), 1)];
        let report = build_report(report_input);
        assert_eq!(report.platforms, vec![Kick, X]);
    }

    fn log(database: &Database, id: &str, code: &str, message: &str) {
        let info = crate::protocol::HealthLevel::Info;
        database
            .add_session_log(id, info, code, message, None)
            .unwrap();
    }

    fn saved_sample(database: &Database, id: &str, sample: &ViewerSample) {
        let code = crate::viewer_stats::VIEWER_SAMPLE_LOG_CODE;
        log(database, id, code, &serde_json::to_string(sample).unwrap());
    }

    /// Every number a report can hold, from both platforms. After a
    /// disconnect Twitch's own are left, and a reconnect, with another
    /// channel too, brings nothing back.
    #[test]
    fn a_disconnected_youtube_leaves_only_the_other_platforms_numbers() {
        let database = Database::open_in_memory_for_tests();
        connect_youtube(&database, "channel-1", "2026-11-01T00:00:00Z");
        crate::stream_report_email::tests_support::seed_live_session(
            &database,
            "live-1",
            "2026-11-14T18:00:00Z",
            "2026-11-14T19:00:00Z",
        );
        database
            .lock()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO session_chat_totals (session_id, totals_json) VALUES (?1, ?2)",
                params![
                    "live-1",
                    serde_json::to_string(&SessionChatTotals::empty("live-1")).unwrap()
                ],
            )
            .unwrap();
        for counts in [
            sample(120, &[(Youtube, 30), (Twitch, 12)]),
            sample(180, &[(Youtube, 10), (Twitch, 20)]),
            sample(240, &[(Youtube, 5)]),
        ] {
            saved_sample(&database, "live-1", &counts);
        }
        log(
            &database,
            "live-1",
            crate::viewer_stats::VIEW_COUNT_LOG_CODE,
            &serde_json::to_string(&PlatformViewCount {
                platform: Youtube,
                views: 1203,
                at: at(300).to_rfc3339(),
            })
            .unwrap(),
        );
        for (subscribers, followers) in [(500, 85), (507, 88)] {
            let entry = |platform: &str, metric: &str, first: i64, total: i64| {
                serde_json::json!({
                    "platform": platform, "metric": metric, "capability": "available",
                    "total": total, "baseline": first, "delta": total - first,
                    "at": at(10).to_rfc3339(),
                })
            };
            let snapshot = serde_json::json!({
                "sessionId": "live-1",
                "updatedAt": at(600).to_rfc3339(),
                "platforms": [
                    entry("youtube", "subscribers", 500, subscribers),
                    entry("twitch", "followers", 85, followers),
                ],
            });
            let code = crate::audience::AUDIENCE_LOG_CODE;
            log(&database, "live-1", code, &snapshot.to_string());
        }
        let say = |platform: &str, id: &str, author: &str, sent: i64, event: serde_json::Value| {
            let mut message = serde_json::json!({
                "id": format!("live-1:{platform}:{id}"), "providerMessageId": id,
                "platform": platform, "sessionId": "live-1",
                "authorId": author, "authorName": author,
                "publishedAt": at(sent).to_rfc3339(),
                "receivedAt": at(sent).to_rfc3339(),
                "messageText": "hello", "eventType": "message",
            });
            for (key, value) in event.as_object().unwrap() {
                message[key] = value.clone();
            }
            let message: crate::live_chat::LiveChatMessage =
                serde_json::from_value(message).unwrap();
            database.save_live_chat_message(&message).unwrap();
        };
        // A busy minute only YouTube's chat had.
        for index in 0..24 {
            let author = format!("viewer-{}", index % 6);
            say(
                "youtube",
                &format!("m{index}"),
                &author,
                1_200 + index,
                serde_json::json!({}),
            );
        }
        say("twitch", "m1", "tw-viewer", 600, serde_json::json!({}));
        say(
            "youtube",
            "tip",
            "yt-fan",
            700,
            serde_json::json!({ "eventType": "paid", "details": {
                "kind": "super-chat", "amountMicros": 5_000_000, "currency": "USD",
                "amountDisplay": "$5.00",
            } }),
        );
        say(
            "youtube",
            "gift",
            "yt-fan",
            710,
            serde_json::json!({ "eventType": "membership", "details": {
                "kind": "membership", "membership": "gift", "giftCount": 5,
            } }),
        );
        say(
            "twitch",
            "bits",
            "tw-fan",
            720,
            serde_json::json!({ "eventType": "paid", "details": { "kind": "cheer", "bits": 100 } }),
        );
        say(
            "twitch",
            "sub",
            "tw-fan",
            730,
            serde_json::json!({ "eventType": "membership", "details": {
                "kind": "subscription", "subscription": "sub",
            } }),
        );
        let load = || {
            load_report(&database, "live-1", "r".to_string(), vec![Youtube, Twitch])
                .unwrap()
                .unwrap()
        };

        let before = load();
        assert_eq!(before.viewers.as_ref().unwrap().peak, 42);
        assert!(before.chat_moments.is_some());
        let support = before.support.as_ref().unwrap();
        assert_eq!((support.supporters, support.tips.len()), (6, 1));

        database.disconnect_platform_account(Youtube).unwrap();
        let after = load();
        let viewers = after.viewers.as_ref().unwrap();
        assert_eq!((viewers.peak, viewers.peak_at_seconds), (20, 180));
        assert_eq!(viewers.average, 16);
        assert_eq!(viewers.series, vec![Some(12), Some(20)]);
        let chat = after.chat.as_ref().unwrap();
        assert_eq!((chat.messages, chat.chatters), (2, 2));
        let support = after.support.as_ref().unwrap();
        assert_eq!((support.bits, support.supporters), (100, 1));
        assert_eq!((support.follows, support.tips.len()), (3, 0));
        assert_eq!(after.audience.len(), 1);
        assert_eq!(after.chat_moments, None);
        assert_eq!(after.platforms, vec![Youtube, Twitch]);
        let mut wire = serde_json::to_value(&after).unwrap();
        wire.as_object_mut().unwrap().remove("platforms");
        assert!(!wire.to_string().contains("youtube"), "{wire}");

        for channel in ["channel-1", "channel-2"] {
            connect_youtube(&database, channel, &Utc::now().to_rfc3339());
            assert_eq!(load(), after, "{channel}");
            database.disconnect_platform_account(Youtube).unwrap();
        }
    }

    /// Nothing but its messages says YouTube had a chat: a session without chat
    /// totals, and a room that was live twice.
    #[test]
    fn a_busy_moment_of_youtubes_chat_goes_even_without_other_numbers() {
        let database = Database::open_in_memory_for_tests();
        connect_youtube(&database, "channel-1", "2026-11-01T00:00:00Z");
        // A room's rows are kept under its show id.
        for id in ["live-1", "sh_room"] {
            crate::stream_report_email::tests_support::seed_live_session(
                &database,
                id,
                "2026-11-14T18:00:00Z",
                "2026-11-14T19:00:00Z",
            );
        }
        for (interval, live_since) in [("iv_1", at(-7_200)), ("iv_2", at(0))] {
            database
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO cloud_live_intervals (id, show_id, requested_at, live_since)
                     VALUES (?1, 'sh_room', ?2, ?2)",
                    params![interval, live_since.to_rfc3339()],
                )
                .unwrap();
        }
        for session in ["live-1", "sh_room"] {
            for index in 0..24 {
                let message: crate::live_chat::LiveChatMessage =
                    serde_json::from_value(serde_json::json!({
                        "id": format!("{session}:youtube:m{index}"),
                        "providerMessageId": format!("m{index}"),
                        "platform": "youtube", "sessionId": session,
                        "authorId": format!("viewer-{}", index % 6),
                        "authorName": format!("viewer-{}", index % 6),
                        "publishedAt": at(1_200 + index).to_rfc3339(),
                        "receivedAt": at(1_200 + index).to_rfc3339(),
                        "messageText": "hello", "eventType": "message",
                    }))
                    .unwrap();
                database.save_live_chat_message(&message).unwrap();
            }
        }
        let room = IntervalReportSource {
            show_id: "sh_room".to_string(),
            interval_id: "iv_2".to_string(),
            sessions: Vec::new(),
            started_at: at(0),
            ended_at: at(3_600),
        };
        let moments = || {
            let local = load_report(&database, "live-1", "r".to_string(), vec![Youtube]);
            let room = load_interval_report(&database, &room, "r".to_string(), vec![Youtube]);
            [local, room].map(|report| report.unwrap().unwrap().chat_moments)
        };
        assert!(moments().iter().all(Option::is_some));
        database.disconnect_platform_account(Youtube).unwrap();
        assert_eq!(moments(), [None, None]);
    }

    /// What can't be split by platform goes with YouTube, and only then.
    #[test]
    fn combined_counts_go_with_youtubes_numbers() {
        let filled = |platform: StreamPlatform| {
            let mut data = input();
            data.samples = vec![sample(60, &[(platform, 10)])];
            data.people = Some(1);
            data.community = Some(CohostReportCommunity {
                regulars_back: 3,
                ..Default::default()
            });
            data.previous = Some(PreviousStream::default());
            data
        };
        let database = Database::open_in_memory_for_tests();
        let finish = |data: ReportInput| {
            finish_report(&database, data, Vec::new(), false, at(0), None).unwrap()
        };
        // No YouTube account at all: a stream without its numbers is as ever.
        assert_eq!(finish(filled(Twitch)), build_report(filled(Twitch)));
        assert!(finish(filled(Twitch)).community.is_some());
        let mut stripped = filled(Youtube);
        remove_youtube_numbers(&mut stripped);
        assert!(stripped.people.is_none() && stripped.previous.is_none());
        let report = finish(filled(Youtube));
        assert!(report.community.is_none() && report.viewers.is_none());
    }

    #[test]
    fn youtube_numbers_need_the_account_that_was_there_for_the_stream() {
        let database = Database::open_in_memory_for_tests();
        let allowed = |from: DateTime<Utc>, to: DateTime<Utc>| {
            database.youtube_numbers_allowed(from, to).unwrap()
        };
        assert!(!allowed(at(0), at(3_600)), "never connected");
        connect_youtube(&database, "channel-1", &at(-60).to_rfc3339());
        assert!(allowed(at(0), at(3_600)));
        connect_youtube(&database, "channel-1", &at(3_700).to_rfc3339());
        assert!(!allowed(at(0), at(3_600)), "connected after it");
        // Disconnected and connected again while live.
        let now = Utc::now();
        let minutes = chrono::TimeDelta::minutes;
        connect_youtube(&database, "channel-1", &at(0).to_rfc3339());
        assert!(allowed(now - minutes(60), now + minutes(1)));
        database.disconnect_platform_account(Youtube).unwrap();
        connect_youtube(&database, "channel-1", &Utc::now().to_rfc3339());
        assert!(!allowed(now - minutes(60), now + minutes(1)));
        assert!(allowed(now + minutes(2), now + minutes(60)), "the next one");
    }

    /// "Since your last stream" would otherwise tell how YouTube's part did.
    #[test]
    fn a_stream_is_not_compared_with_one_that_lost_youtubes_numbers() {
        let database = Database::open_in_memory_for_tests();
        connect_youtube(&database, "channel-1", "2026-11-01T00:00:00Z");
        for (id, day, platform) in [("before", "13", Youtube), ("live-1", "14", Twitch)] {
            crate::stream_report_email::tests_support::seed_live_session(
                &database,
                id,
                &format!("2026-11-{day}T18:00:00Z"),
                &format!("2026-11-{day}T19:00:00Z"),
            );
            saved_sample(&database, id, &sample(60, &[(platform, 10)]));
        }
        let since_last = || {
            load_report(&database, "live-1", "r".to_string(), vec![Twitch])
                .unwrap()
                .unwrap()
                .since_last
        };
        assert!(since_last().is_some());
        database.disconnect_platform_account(Youtube).unwrap();
        assert_eq!(since_last(), None);
    }

    #[test]
    fn the_report_loads_from_a_saved_session() {
        let database = Database::open_in_memory_for_tests();
        connect_youtube(&database, "channel-1", "2026-11-01T00:00:00Z");
        crate::stream_report_email::tests_support::seed_live_session(
            &database,
            "live-1",
            "2026-11-14T18:00:00Z",
            "2026-11-14T19:00:00Z",
        );
        database
            .add_session_log(
                "live-1",
                crate::protocol::HealthLevel::Info,
                crate::viewer_stats::VIEWER_SAMPLE_LOG_CODE,
                &serde_json::to_string(&sample(120, &[(Twitch, 42)])).unwrap(),
                None,
            )
            .unwrap();
        database
            .add_session_log(
                "live-1",
                crate::protocol::HealthLevel::Info,
                crate::viewer_stats::VIEW_COUNT_LOG_CODE,
                &serde_json::to_string(&PlatformViewCount {
                    platform: Youtube,
                    views: 1203,
                    at: at(300).to_rfc3339(),
                })
                .unwrap(),
                None,
            )
            .unwrap();
        let report = load_report(&database, "live-1", "r".to_string(), vec![Youtube, Twitch])
            .unwrap()
            .unwrap();
        assert_eq!(report.views.as_ref().unwrap().by_platform[0].views, 1203);
        let wire = serde_json::to_value(&report).unwrap();
        assert_eq!(
            wire["views"]["byPlatform"][0]["readAt"],
            "2026-11-14T18:05:00Z"
        );
        assert_eq!(report.viewers.unwrap().peak, 42);
        assert_eq!(report.started_at, "2026-11-14T18:00:00Z");
        assert_eq!(report.ended_at, "2026-11-14T19:00:00Z");
        assert_eq!(report.title.as_deref(), Some("Friday stream"));
        assert_eq!(
            load_report(&database, "missing", "r".to_string(), vec![]).unwrap(),
            None
        );
    }

    #[test]
    fn the_report_names_the_busiest_moment_of_the_saved_chat() {
        let database = Database::open_in_memory_for_tests();
        crate::stream_report_email::tests_support::seed_live_session(
            &database,
            "live-1",
            "2026-11-14T18:00:00Z",
            "2026-11-14T19:00:00Z",
        );
        let save = |platform: &str, id: String, author: &str, role: &str, text: &str, sent: i64| {
            let message: crate::live_chat::LiveChatMessage =
                serde_json::from_value(serde_json::json!({
                    "id": format!("live-1:{platform}:{id}"), "providerMessageId": id,
                    "platform": platform, "sessionId": "live-1",
                    "authorId": author, "authorName": author, "authorRoles": [role],
                    "publishedAt": at(sent).to_rfc3339(),
                    "receivedAt": at(sent + 1).to_rfc3339(),
                    "messageText": text, "eventType": "message",
                }))
                .unwrap();
            database.save_live_chat_message(&message).unwrap();
        };
        for index in 0..24 {
            let sent = 1_200 + index;
            let viewer = format!("viewer-{}", index % 6);
            let platform = if index % 2 == 0 { "twitch" } else { "kick" };
            save(platform, format!("m{index}"), &viewer, "", "hello", sent);
            // None of these is a viewer talking.
            save("twitch", format!("b{index}"), "Nightbot", "", "hi", sent);
            save("twitch", format!("c{index}"), &viewer, "", "!points", sent);
            save(
                "twitch",
                format!("s{index}"),
                "me",
                "broadcaster",
                "hi",
                sent,
            );
        }
        let load = || {
            load_report(&database, "live-1", "r".to_string(), vec![Twitch, Kick])
                .unwrap()
                .unwrap()
        };
        let wire = serde_json::to_value(load()).unwrap();
        assert_eq!(
            wire["chatMoments"],
            serde_json::json!({
                "moments": [{ "atSeconds": 1_181, "messages": 24 }],
                "recorded": false,
                "usualPerMinute": 0,
            })
        );
        database
            .lock()
            .unwrap()
            .execute("UPDATE sessions SET output_path = '/x/take.mp4'", [])
            .unwrap();
        assert!(load().chat_moments.unwrap().recorded);
        for change in [
            "finalization_state = 'failed'",
            "finalization_state = NULL, output_path = ' '",
        ] {
            database
                .lock()
                .unwrap()
                .execute(&format!("UPDATE sessions SET {change}"), [])
                .unwrap();
            assert!(!load().chat_moments.unwrap().recorded, "{change}");
        }
    }

    #[test]
    fn a_stream_still_running_gets_no_report_and_is_not_the_last_one() {
        let database = Database::open_in_memory_for_tests();
        crate::stream_report_email::tests_support::seed_live_session(
            &database,
            "earlier",
            "2026-11-13T18:00:00Z",
            "2026-11-13T19:00:00Z",
        );
        {
            let conn = database.lock().unwrap();
            conn.execute(
                "INSERT INTO sessions (
                    id, title, started_at, status, mode, sources_json, layout_json, output_json
                 ) VALUES ('running', 'Live now', '2026-11-14T18:00:00Z', 'running', 'stream',
                    '{}', '{}', '{}')",
                [],
            )
            .unwrap();
            // A separate-source take's Camera rows, one per camera (plan 279
            // M7): ended, but not the stream.
            for camera in ["Face", "Desk"] {
                conn.execute(
                    "INSERT INTO sessions (
                        id, title, started_at, ended_at, status, mode, sources_json, layout_json,
                        output_json, recording_role, source_label
                     ) VALUES (?1, 'Live now: ' || ?1, '2026-11-14T18:00:00Z',
                        '2026-11-14T18:30:00Z', 'completed', 'record+stream', '{}', '{}', '{}',
                        'camera', ?1)",
                    [camera],
                )
                .unwrap();
            }
        }
        assert_eq!(
            load_report(&database, "running", "r".to_string(), vec![]).unwrap(),
            None
        );
        assert_eq!(
            latest_ended_live_session(&database).unwrap().as_deref(),
            Some("earlier")
        );
    }
}
