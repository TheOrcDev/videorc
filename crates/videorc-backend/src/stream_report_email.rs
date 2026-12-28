//! The stream report email (plan 237, Phase C): about a minute after a live
//! stream ends, the numbers of `stream_report::build_report` go to
//! videorc.com (`POST /api/desktop/stream-report`), which applies the signed-in
//! account's email and history preferences.
//!
//! - An observer reads `recording.status` and `stream.targets` from the event
//!   bus. A live session that ran 5 minutes or more (D5) becomes a row in
//!   `stream_report_emails`, due 60 s after the end so the last viewer poll,
//!   the chat totals and Buddy's community block settle (D6). The row holds
//!   no numbers: the report is built from the session's rows when it is
//!   sent, and deleting the session deletes the row.
//! - The row is armed (`live`) as soon as the session goes live, for the
//!   account signed in then. An end the observer never sees (a lagged event
//!   bus, the app quitting before the end was handled) is recovered from the
//!   session's own row at the next launch, after a lag, and every two
//!   minutes while a row is armed. The end and the recovery move the same
//!   row from `live` to `queued`, so the report goes once.
//! - A sender sends due rows one at a time: it checks the row's account is
//!   still the signed-in one, asks the web whether the account wants these
//!   emails or history (`GET /api/account/stream-report-email`), and only then sends the
//!   numbers. A report older than 14 days ([`MAX_AGE`]) is dropped, and so are
//!   the oldest past [`MAX_WAITING`]; a sign-out or another account drops them
//!   all, so one account's report never reaches another. A problem that can
//!   pass (offline, an account or token that can't be read, a session the web
//!   refused) only waits.
//! - A clean quit sends what is still waiting, due or not ([`send_before_quit`]):
//!   closing the app within the minute held the report until the next launch
//!   (21 Dec 2026). It takes at most [`QUIT_SEND_BUDGET`]; what it can't send
//!   stays queued for the next launch, under the same report id, which the web
//!   sends once.
//! - YouTube's numbers go like every other platform's (owner, plan 237 D3):
//!   the privacy policy says so, and the next YouTube compliance report must
//!   tell Google that stream statistics now pass through videorc.com.
//! - `VIDEORC_STREAM_REPORT_EMAIL=0` turns it all off for a run (smokes and
//!   the live lab set it). Nothing here touches the recording or stream path:
//!   a failure only means no email.
//!
//! The renderer's switch (Livestream → After the stream) reads and writes the
//! web preference through `streamReport.email.get` / `.set`, and
//! `streamReport.email.sendLast` sends the latest ended live session's report
//! now. Each RPC gives up after `RPC_BUDGET`, inside the backend's 10 s
//! mutation watchdog, so a slow videorc.com never restarts the backend.

pub(crate) mod history;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Notify, broadcast};

use crate::protocol::{
    AccountChangeReason, AccountChangedEvent, AccountStatus, RecordingState, RecordingStatus,
    ServerEvent,
};
use crate::state::AppState;
use crate::storage::Database;
use crate::stream_report::{MIN_STREAM_SECONDS, StreamReport};
use crate::streaming::{StreamPlatform, StreamTargetsSnapshot};

/// `0` / `false` / `no` / `off` turns the email off for this run. Nothing
/// turns it on.
pub const DISABLE_ENV_VAR: &str = "VIDEORC_STREAM_REPORT_EMAIL";
pub const REPORT_PATH: &str = "/api/desktop/stream-report";
pub const PREFERENCE_PATH: &str = "/api/account/stream-report-email";
/// D6: the wait after the end before the report is built.
pub const SETTLE: Duration = Duration::from_secs(60);
/// D6: a report not sent within 14 days of the stream is dropped (owner,
/// 2026-12-28; 3 days before). The only place the limit lives. It must stay
/// under the 30 days videorc.com remembers a sent report id, or a repeat could
/// send the email twice.
const MAX_AGE: TimeDelta = TimeDelta::days(14);
/// The most reports that wait, the newest ones. videorc.com saves this many
/// streams a day to the history; it emails ten of them and refuses an email
/// for the rest for good.
const MAX_WAITING: usize = 30;
/// The most a quit waits for the reports still queued. It runs beside the
/// teardown, whose own deadline is longer, so it never adds to the worst case.
pub(crate) const QUIT_SEND_BUDGET: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// An RPC's whole budget: the account read, the wait for the send lock and
/// every web call. The backend restarts a mutation that runs past
/// `WEBSOCKET_MUTATION_MAX_EXECUTION_AGE` (10 s, main.rs), even mid-stream, so
/// these give up well before it. A send cut off here may still arrive: the web
/// can finish what it started.
const RPC_BUDGET: Duration = Duration::from_secs(8);
/// Leave startup alone before sending what an earlier run left due.
const STARTUP_DELAY: Duration = Duration::from_secs(30);
/// While a report is armed, how often the sender checks whether its session
/// ended unseen.
const ARMED_RECHECK: Duration = Duration::from_secs(120);
const RETRY_MIN: Duration = Duration::from_secs(60);
const RETRY_MAX: Duration = Duration::from_secs(30 * 60);

/// Armed at go-live: the session is (or was) live and its end has not been
/// handled yet. Never sent as it is; the end, or the recovery below, turns
/// it into a queued report.
const STATUS_LIVE: &str = "live";
const STATUS_QUEUED: &str = "queued";
const STATUS_SENT: &str = "sent";
const STATUS_DISABLED: &str = "disabled";
const STATUS_DROPPED: &str = "dropped";
const STATUS_EXPIRED: &str = "expired";

// ---------------------------------------------------------------------------
// Wire types (renderer)
// ---------------------------------------------------------------------------

/// `streamReport.email.get` / `.set`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StreamReportEmailState {
    pub signed_in: bool,
    /// Where the email goes: the account's own address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// The account's choice; `null` when it could not be read (signed out,
    /// offline, or a videorc.com without the route).
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<bool>,
    /// `VIDEORC_STREAM_REPORT_EMAIL=0` turned it off for this run.
    pub env_disabled: bool,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StreamReportEmailSetParams {
    pub enabled: bool,
}

/// What "Send the last one" did.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum StreamReportSendStatus {
    Sent,
    AlreadySent,
    /// The account turned these emails off.
    Disabled,
    /// No live session to report on.
    NoStream,
    SignedOut,
    /// Ten reports in a day already.
    RateLimited,
    /// Off for this run, or a videorc.com without the route.
    Unavailable,
    Failed,
}

/// `streamReport.email.sendLast`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StreamReportSendResult {
    pub status: StreamReportSendStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

// ---------------------------------------------------------------------------
// The live session tracker (pure)
// ---------------------------------------------------------------------------

/// A live session that just ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EndedLive {
    pub session_id: String,
    pub platforms: Vec<StreamPlatform>,
    pub seconds_live: i64,
}

#[derive(Debug)]
struct TrackedSession {
    session_id: String,
    live: bool,
    started_at: DateTime<Utc>,
    platforms: Vec<StreamPlatform>,
    /// The platforms the report row was last armed with; `None` until the
    /// session went live and was armed.
    armed: Option<Vec<StreamPlatform>>,
    /// A failed arm was logged: the next event tries again without a word.
    arm_failure_logged: bool,
}

/// A live session to arm a report row for (or to update its platforms).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LiveToArm {
    pub session_id: String,
    pub platforms: Vec<StreamPlatform>,
}

/// Folds `recording.status` and `stream.targets` into "this live session
/// ended". A recording-only session never counts; neither does a session
/// whose end never came (the next start replaces it).
#[derive(Debug, Default)]
pub(crate) struct LiveTracker {
    active: Option<TrackedSession>,
    early_targets: Option<StreamTargetsSnapshot>,
}

impl LiveTracker {
    /// The same live-session decision used by the ended-report observer.
    pub(crate) fn active_live(&self) -> Option<(&str, DateTime<Utc>)> {
        self.active
            .as_ref()
            .filter(|session| session.live)
            .map(|session| (session.session_id.as_str(), session.started_at))
    }

    /// Once a session is live, and again whenever its platforms grow: the
    /// row to arm, so a report survives an end this observer never sees (a
    /// lagged event bus, the app quitting before the end was handled). Asked
    /// again on every event until [`Self::armed`] says the row was written.
    pub(crate) fn to_arm(&self) -> Option<LiveToArm> {
        let session = self.active.as_ref().filter(|session| session.live)?;
        let mut platforms = session.platforms.clone();
        platforms.sort_by_key(|platform| *platform as u8);
        platforms.dedup();
        if session.armed.as_ref() == Some(&platforms) {
            return None;
        }
        Some(LiveToArm {
            session_id: session.session_id.clone(),
            platforms,
        })
    }

    /// The row for `live` was written: no more arming until its platforms
    /// grow. A write that failed (signed out, the session's row not there
    /// yet) is not marked, so the next event tries again.
    pub(crate) fn armed(&mut self, live: &LiveToArm) {
        if let Some(session) = self
            .active
            .as_mut()
            .filter(|session| session.session_id == live.session_id)
        {
            session.armed = Some(live.platforms.clone());
        }
    }

    /// Arming `live` failed. True the first time in a session: it is tried
    /// again on every event, chat included, so a database that keeps failing
    /// would log a line for each one.
    fn first_arm_failure(&mut self, live: &LiveToArm) -> bool {
        self.active
            .as_mut()
            .filter(|session| session.session_id == live.session_id)
            .is_some_and(|session| !std::mem::replace(&mut session.arm_failure_logged, true))
    }

    pub(crate) fn observe(&mut self, event: &ServerEvent, now: DateTime<Utc>) -> Option<EndedLive> {
        match event.event.as_str() {
            "recording.status" => {
                let status = RecordingStatus::deserialize(&event.payload).ok()?;
                self.observe_status(&status, now)
            }
            "stream.targets" => {
                let snapshot = StreamTargetsSnapshot::deserialize(&event.payload).ok()?;
                match self.active.as_mut() {
                    Some(session) if session.session_id == snapshot.session_id => {
                        add_platforms(session, &snapshot);
                    }
                    _ => self.early_targets = Some(snapshot),
                }
                None
            }
            _ => None,
        }
    }

    fn observe_status(
        &mut self,
        status: &RecordingStatus,
        now: DateTime<Utc>,
    ) -> Option<EndedLive> {
        match status.state {
            RecordingState::Recording | RecordingState::Streaming => {
                let session_id = status.session_id.as_deref()?;
                // Only presence is read: the stream URL never leaves here.
                let live = status.stream_url.is_some()
                    || matches!(status.state, RecordingState::Streaming);
                if let Some(session) = self
                    .active
                    .as_mut()
                    .filter(|session| session.session_id == session_id)
                {
                    session.live |= live;
                    return None;
                }
                let started_at = status
                    .started_at
                    .as_deref()
                    .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                    .map(|value| value.with_timezone(&Utc))
                    .unwrap_or(now);
                let mut session = TrackedSession {
                    session_id: session_id.to_string(),
                    live,
                    started_at,
                    platforms: Vec::new(),
                    armed: None,
                    arm_failure_logged: false,
                };
                if let Some(snapshot) = self
                    .early_targets
                    .take()
                    .filter(|snapshot| snapshot.session_id == session_id)
                {
                    add_platforms(&mut session, &snapshot);
                }
                self.active = Some(session);
                None
            }
            RecordingState::Idle | RecordingState::Failed => {
                let matches = self.active.as_ref().is_some_and(|session| {
                    status
                        .session_id
                        .as_deref()
                        .is_none_or(|id| id == session.session_id)
                });
                if !matches {
                    return None;
                }
                let session = self.active.take()?;
                if !session.live {
                    return None;
                }
                let seconds_live = status
                    .duration_ms
                    .map(|ms| ms.max(0) / 1000)
                    .unwrap_or_else(|| (now - session.started_at).num_seconds().max(0));
                let mut platforms = session.platforms;
                platforms.sort_by_key(|platform| *platform as u8);
                platforms.dedup();
                Some(EndedLive {
                    session_id: session.session_id,
                    platforms,
                    seconds_live,
                })
            }
            RecordingState::Starting | RecordingState::Stopping => None,
        }
    }
}

fn add_platforms(session: &mut TrackedSession, snapshot: &StreamTargetsSnapshot) {
    for target in &snapshot.targets {
        if !session.platforms.contains(&target.platform) {
            session.platforms.push(target.platform);
        }
    }
    if !snapshot.targets.is_empty() {
        session.live = true;
    }
}

/// D5: long enough to be worth an email.
pub(crate) fn worth_a_report(ended: &EndedLive) -> bool {
    ended.seconds_live >= MIN_STREAM_SECONDS
}

// ---------------------------------------------------------------------------
// Web answers (pure)
// ---------------------------------------------------------------------------

/// `POST /api/desktop/stream-report`'s answer, as the sender acts on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PostAnswer {
    Sent,
    AlreadySent,
    Disabled,
    RateLimited,
    /// 401: the session is gone.
    Unauthorized,
    /// 404: a videorc.com without the route.
    Missing,
    /// Any other 4xx: sending it again cannot help.
    Refused(u16),
    /// 408, 5xx or no answer.
    Retry,
}

pub(crate) fn classify_post(status: u16, body_status: Option<&str>) -> PostAnswer {
    match status {
        200..=299 => match body_status {
            Some("already-sent") => PostAnswer::AlreadySent,
            Some("disabled") => PostAnswer::Disabled,
            _ => PostAnswer::Sent,
        },
        401 => PostAnswer::Unauthorized,
        404 => PostAnswer::Missing,
        408 => PostAnswer::Retry,
        429 => PostAnswer::RateLimited,
        400..=499 => PostAnswer::Refused(status),
        _ => PostAnswer::Retry,
    }
}

/// `GET` / `PUT /api/account/stream-report-email`'s answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PreferenceAnswer {
    Known {
        enabled: bool,
        history: Option<bool>,
        email: Option<String>,
    },
    Unauthorized,
    Missing,
    Retry,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WirePreference {
    enabled: bool,
    #[serde(default)]
    history: Option<bool>,
    #[serde(default)]
    email: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)] // History is web metadata; email status keeps its existing meaning.
struct WireSendAnswer {
    #[serde(default)]
    history: Option<HistoryAnswer>,
    #[serde(default)]
    history_id: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum HistoryAnswer {
    Saved,
    Off,
    Limit,
}

pub(crate) fn classify_preference(status: u16, body: Option<&str>) -> PreferenceAnswer {
    match status {
        200..=299 => {
            match body.and_then(|body| serde_json::from_str::<WirePreference>(body).ok()) {
                Some(preference) => PreferenceAnswer::Known {
                    enabled: preference.enabled,
                    history: preference.history,
                    email: preference.email.filter(|email| !email.trim().is_empty()),
                },
                None => PreferenceAnswer::Retry,
            }
        }
        401 | 403 => PreferenceAnswer::Unauthorized,
        404 => PreferenceAnswer::Missing,
        _ => PreferenceAnswer::Retry,
    }
}

/// 60 s, doubling per failed attempt, at most 30 min.
pub(crate) fn retry_delay(attempts: u32) -> Duration {
    RETRY_MIN
        .saturating_mul(2u32.saturating_pow(attempts.saturating_sub(1).min(16)))
        .min(RETRY_MAX)
}

pub(crate) fn env_disables(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        )
    })
}

fn same_account(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

// ---------------------------------------------------------------------------
// The queue (SQLite)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QueuedReport {
    /// The local session, or for a cloud interval its show.
    pub session_id: String,
    pub report_id: String,
    pub platforms: Vec<StreamPlatform>,
    pub account_email: String,
    pub due_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub attempts: u32,
    /// Plan 249 S25: the cloud live interval this report covers.
    pub interval: Option<IntervalWindow>,
}

/// Plan 249 S25: one cloud live interval, as the server timed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IntervalWindow {
    pub interval_id: String,
    pub started_at: DateTime<Utc>,
}

fn parse_utc(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.with_timezone(&Utc))
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Arms the report of a session that just went live, for the account signed
/// in now (sign-out is locked while live). Called again when its platforms
/// grow. Only a row still armed changes; a queued, sent or dropped row keeps
/// what it has. Returns whether a row was added or updated.
pub(crate) fn arm(
    database: &Database,
    live: &LiveToArm,
    account_email: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<bool> {
    let conn = database.lock()?;
    // `due_at` and `ended_at` are placeholders until the end is known.
    let changed = conn.execute(
        "INSERT INTO stream_report_emails (
            session_id, report_id, platforms_json, account_email, status, due_at, ended_at,
            attempts, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, 0, ?6)
         ON CONFLICT(session_id) DO UPDATE SET
            platforms_json = excluded.platforms_json,
            updated_at = excluded.updated_at
         WHERE stream_report_emails.status = ?5",
        params![
            live.session_id,
            uuid::Uuid::new_v4().to_string(),
            serde_json::to_string(&live.platforms)?,
            account_email.trim(),
            STATUS_LIVE,
            stamp(now),
        ],
    )?;
    Ok(changed == 1)
}

/// [`arm`]s the tracker's live session. Returns the error to log: a session's
/// first, and none for the tries after it.
fn arm_tracked(
    database: &Database,
    tracker: &mut LiveTracker,
    live: &LiveToArm,
    account_email: &str,
    now: DateTime<Utc>,
) -> Option<anyhow::Error> {
    match arm(database, live, account_email, now) {
        Ok(_) => {
            tracker.armed(live);
            None
        }
        Err(error) => tracker.first_arm_failure(live).then_some(error),
    }
}

/// The end of a live session not worth a report (too short, signed out, a
/// cloud interval reports it): its armed row goes.
pub(crate) fn disarm(database: &Database, session_id: &str) -> anyhow::Result<()> {
    let conn = database.lock()?;
    conn.execute(
        "DELETE FROM stream_report_emails WHERE session_id = ?1 AND status = ?2",
        params![session_id, STATUS_LIVE],
    )?;
    Ok(())
}

/// Queues one ended live session: its armed row becomes due a minute after
/// the end, keeping the report id and the account it was armed for, or a
/// new row is added. A session already queued, sent or given up keeps its
/// row, so an end seen twice (the event and the recovery) is one report.
/// Returns whether a row was queued.
pub(crate) fn enqueue(
    database: &Database,
    ended: &EndedLive,
    account_email: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<bool> {
    let due_at = now + TimeDelta::from_std(SETTLE).unwrap_or(TimeDelta::seconds(60));
    queue_row(database, ended, account_email, now, due_at)
}

fn queue_row(
    database: &Database,
    ended: &EndedLive,
    account_email: &str,
    ended_at: DateTime<Utc>,
    due_at: DateTime<Utc>,
) -> anyhow::Result<bool> {
    let conn = database.lock()?;
    // An armed row keeps its platforms when the end knows none (the
    // recovery reads them from the row itself).
    let changed = conn.execute(
        "INSERT INTO stream_report_emails (
            session_id, report_id, platforms_json, account_email, status, due_at, ended_at,
            attempts, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?7)
         ON CONFLICT(session_id) DO UPDATE SET
            status = excluded.status,
            platforms_json = CASE WHEN excluded.platforms_json = '[]'
                THEN stream_report_emails.platforms_json
                ELSE excluded.platforms_json END,
            due_at = excluded.due_at,
            ended_at = excluded.ended_at,
            updated_at = excluded.updated_at
         WHERE stream_report_emails.status = ?8",
        params![
            ended.session_id,
            uuid::Uuid::new_v4().to_string(),
            serde_json::to_string(&ended.platforms)?,
            account_email.trim(),
            STATUS_QUEUED,
            stamp(due_at),
            stamp(ended_at),
            STATUS_LIVE,
        ],
    )?;
    Ok(changed == 1)
}

/// What the recovery did with one armed row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Recovered {
    /// The session has not ended yet (or its end is still being written).
    StillLive,
    Queued,
    /// Ended too short, or fed a cloud interval (the interval reports it).
    NotAReport,
    /// Ended by a crash: its end time is the next launch, not the stream's.
    Interrupted,
    Expired,
}

/// Finishes every armed row whose session already ended, from the session's
/// own row: the end this observer missed (a lagged event bus, the app
/// quitting before the end was handled, a status it could not match). Runs
/// at launch and whenever the sender wakes. Returns what it did, per session.
pub(crate) fn recover_missed_ends(
    database: &Database,
    now: DateTime<Utc>,
) -> anyhow::Result<Vec<(String, Recovered)>> {
    let armed = {
        let conn = database.lock()?;
        let mut statement = conn.prepare(
            "SELECT session_id, platforms_json, account_email
             FROM stream_report_emails WHERE status = ?1",
        )?;
        let rows = statement.query_map(params![STATUS_LIVE], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut outcomes = Vec::new();
    for (session_id, platforms, account_email) in armed {
        let outcome = recover_one(database, &session_id, &platforms, &account_email, now)?;
        if outcome != Recovered::StillLive {
            tracing::info!("Stream report: recovered the end of session {session_id}: {outcome:?}");
        }
        outcomes.push((session_id, outcome));
    }
    Ok(outcomes)
}

fn recover_one(
    database: &Database,
    session_id: &str,
    platforms: &str,
    account_email: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<Recovered> {
    let Some(facts) = crate::stream_report::session_facts(database, session_id)? else {
        // Deleted (the cascade took the row too), or a start time that
        // can't be read: never a report, and never armed forever.
        disarm(database, session_id)?;
        return Ok(Recovered::NotAReport);
    };
    let status = session_status(database, session_id)?;
    let Some(ended_at) = facts
        .ended_at
        .filter(|_| status.as_deref() != Some("running"))
    else {
        return Ok(Recovered::StillLive);
    };
    let seconds_live = facts
        .duration_ms
        .map(|ms| ms.max(0) / 1000)
        .unwrap_or_else(|| (ended_at - facts.started_at).num_seconds().max(0));
    if facts.duration_ms.is_none() && status.as_deref() != Some("completed") {
        // The launch's crash recovery closed it at the time of the launch,
        // which is not when the stream ended.
        give_up_armed(database, session_id, STATUS_DROPPED, now)?;
        return Ok(Recovered::Interrupted);
    }
    if seconds_live < MIN_STREAM_SECONDS || fed_a_cloud_interval(database, session_id)? {
        disarm(database, session_id)?;
        return Ok(Recovered::NotAReport);
    }
    if now - ended_at > MAX_AGE {
        give_up_armed(database, session_id, STATUS_EXPIRED, now)?;
        return Ok(Recovered::Expired);
    }
    let ended = EndedLive {
        session_id: session_id.to_string(),
        platforms: serde_json::from_str(platforms).unwrap_or_default(),
        seconds_live,
    };
    // D6: a minute after the end, so the last viewer poll has settled.
    let settled = ended_at + TimeDelta::from_std(SETTLE).unwrap_or(TimeDelta::seconds(60));
    queue_row(database, &ended, account_email, ended_at, settled.max(now))?;
    Ok(Recovered::Queued)
}

fn give_up_armed(
    database: &Database,
    session_id: &str,
    status: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    let conn = database.lock()?;
    conn.execute(
        "UPDATE stream_report_emails SET status = ?2, updated_at = ?3
         WHERE session_id = ?1 AND status = ?4",
        params![session_id, status, stamp(now), STATUS_LIVE],
    )?;
    Ok(())
}

fn session_status(database: &Database, session_id: &str) -> anyhow::Result<Option<String>> {
    use rusqlite::OptionalExtension;
    let conn = database.lock()?;
    Ok(conn
        .query_row(
            "SELECT status FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?)
}

/// Plan 249 S25: a local session that fed a cloud interval is reported by
/// the interval. Read from the table, so it holds after a relaunch too.
fn fed_a_cloud_interval(database: &Database, session_id: &str) -> anyhow::Result<bool> {
    if crate::cloud_output_session::local_session_bound(session_id) {
        return Ok(true);
    }
    let conn = database.lock()?;
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM cloud_interval_sessions WHERE session_id = ?1",
        params![session_id],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

/// Whether any row is still armed: the sender then looks again on its own.
fn any_armed(database: &Database) -> bool {
    database
        .lock()
        .ok()
        .and_then(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM stream_report_emails WHERE status = ?1)",
                params![STATUS_LIVE],
                |row| row.get::<_, bool>(0),
            )
            .ok()
        })
        .unwrap_or(false)
}

/// Plan 249 S25: queues the report of one ended cloud live interval. Its id
/// is derived from show and interval, so a report another computer already
/// sent for it is answered `already-sent`. Returns whether a row was added.
pub(crate) fn enqueue_interval(
    database: &Database,
    session: &crate::cloud_output_session::OutputSession,
    ended_at: DateTime<Utc>,
    account_email: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<bool> {
    let conn = database.lock()?;
    let due_at = now + TimeDelta::from_std(SETTLE).unwrap_or(TimeDelta::seconds(60));
    let added = conn.execute(
        "INSERT INTO cloud_interval_report_emails (
            show_id, interval_id, report_id, platforms_json, account_email, status, due_at,
            started_at, ended_at, attempts, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10)
         ON CONFLICT(show_id, interval_id) DO NOTHING",
        params![
            session.show_id,
            session.interval_id,
            crate::cloud_output_session::report_id(session),
            serde_json::to_string(&session.platforms)?,
            account_email.trim(),
            STATUS_QUEUED,
            stamp(due_at),
            stamp(session.live_since),
            stamp(ended_at),
            stamp(now),
        ],
    )?;
    Ok(added == 1)
}

/// Plan 249 S25: a local session fed this solo interval (idempotent).
pub(crate) fn note_interval_session(
    database: &Database,
    show_id: &str,
    interval_id: &str,
    session_id: &str,
) -> anyhow::Result<()> {
    let conn = database.lock()?;
    conn.execute(
        "INSERT OR IGNORE INTO cloud_interval_sessions (interval_id, show_id, session_id)
         VALUES (?1, ?2, ?3)",
        params![interval_id, show_id, session_id],
    )?;
    Ok(())
}

fn interval_sessions(database: &Database, interval_id: &str) -> anyhow::Result<Vec<String>> {
    let conn = database.lock()?;
    let mut statement = conn.prepare(
        "SELECT session_id FROM cloud_interval_sessions WHERE interval_id = ?1 ORDER BY rowid",
    )?;
    let rows = statement.query_map(params![interval_id], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub(crate) fn queued_reports(database: &Database) -> anyhow::Result<Vec<QueuedReport>> {
    let mut reports = queued_session_reports(database)?;
    reports.extend(queued_interval_reports(database)?);
    reports.sort_by_key(|report| report.due_at);
    Ok(reports)
}

/// The queued reports to send, the newest stream first (it should get one of
/// the day's emails), after dropping the oldest past [`MAX_WAITING`]. Call it
/// under the send lock.
fn reports_to_send(database: &Database, now: DateTime<Utc>) -> anyhow::Result<Vec<QueuedReport>> {
    let mut reports = queued_reports(database)?;
    reports.sort_by_key(|report| std::cmp::Reverse(report.ended_at));
    for report in reports.split_off(reports.len().min(MAX_WAITING)) {
        set_status(database, &report, STATUS_DROPPED, now)?;
        tracing::info!(
            "Stream report for session {}: dropped ({MAX_WAITING} newer ones wait).",
            report.session_id
        );
    }
    Ok(reports)
}

fn queued_interval_reports(database: &Database) -> anyhow::Result<Vec<QueuedReport>> {
    let conn = database.lock()?;
    let mut statement = conn.prepare(
        "SELECT show_id, interval_id, report_id, platforms_json, account_email, due_at,
                started_at, ended_at, attempts
         FROM cloud_interval_report_emails WHERE status = ?1 ORDER BY due_at ASC",
    )?;
    let rows = statement.query_map(params![STATUS_QUEUED], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, i64>(8)?,
        ))
    })?;
    let mut reports = Vec::new();
    for row in rows {
        let (
            show_id,
            interval_id,
            report_id,
            platforms,
            account_email,
            due_at,
            started_at,
            ended_at,
            attempts,
        ) = row?;
        let (Some(due_at), Some(started_at), Some(ended_at)) = (
            parse_utc(&due_at),
            parse_utc(&started_at),
            parse_utc(&ended_at),
        ) else {
            continue;
        };
        reports.push(QueuedReport {
            session_id: show_id,
            report_id,
            platforms: serde_json::from_str(&platforms).unwrap_or_default(),
            account_email,
            due_at,
            ended_at,
            attempts: u32::try_from(attempts).unwrap_or(0),
            interval: Some(IntervalWindow {
                interval_id,
                started_at,
            }),
        });
    }
    Ok(reports)
}

fn queued_session_reports(database: &Database) -> anyhow::Result<Vec<QueuedReport>> {
    let conn = database.lock()?;
    let mut statement = conn.prepare(
        "SELECT session_id, report_id, platforms_json, account_email, due_at, ended_at, attempts
         FROM stream_report_emails WHERE status = ?1 ORDER BY due_at ASC",
    )?;
    let rows = statement.query_map(params![STATUS_QUEUED], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, i64>(6)?,
        ))
    })?;
    let mut reports = Vec::new();
    for row in rows {
        let (session_id, report_id, platforms, account_email, due_at, ended_at, attempts) = row?;
        let (Some(due_at), Some(ended_at)) = (parse_utc(&due_at), parse_utc(&ended_at)) else {
            continue;
        };
        reports.push(QueuedReport {
            session_id,
            report_id,
            platforms: serde_json::from_str(&platforms).unwrap_or_default(),
            account_email,
            due_at,
            ended_at,
            attempts: u32::try_from(attempts).unwrap_or(0),
            interval: None,
        });
    }
    Ok(reports)
}

fn set_status(
    database: &Database,
    report: &QueuedReport,
    status: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    let conn = database.lock()?;
    match &report.interval {
        Some(window) => conn.execute(
            "UPDATE cloud_interval_report_emails SET status = ?3, updated_at = ?4
             WHERE show_id = ?1 AND interval_id = ?2",
            params![report.session_id, window.interval_id, status, stamp(now)],
        )?,
        None => conn.execute(
            "UPDATE stream_report_emails SET status = ?2, updated_at = ?3 WHERE session_id = ?1",
            params![report.session_id, status, stamp(now)],
        )?,
    };
    Ok(())
}

fn reschedule(
    database: &Database,
    report: &QueuedReport,
    attempts: u32,
    due_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    let conn = database.lock()?;
    match &report.interval {
        Some(window) => conn.execute(
            "UPDATE cloud_interval_report_emails SET attempts = ?3, due_at = ?4, updated_at = ?5
             WHERE show_id = ?1 AND interval_id = ?2",
            params![
                report.session_id,
                window.interval_id,
                i64::from(attempts),
                stamp(due_at),
                stamp(now)
            ],
        )?,
        None => conn.execute(
            "UPDATE stream_report_emails SET attempts = ?2, due_at = ?3, updated_at = ?4
             WHERE session_id = ?1",
            params![
                report.session_id,
                i64::from(attempts),
                stamp(due_at),
                stamp(now)
            ],
        )?,
    };
    Ok(())
}

/// A sign-out or another account: every queued report of anyone else is
/// dropped, never sent later to the wrong inbox.
pub(crate) fn drop_other_accounts(
    database: &Database,
    current_email: Option<&str>,
    now: DateTime<Utc>,
) -> anyhow::Result<usize> {
    let mut dropped = 0;
    for report in queued_reports(database)? {
        let keep = current_email.is_some_and(|email| same_account(email, &report.account_email));
        if !keep {
            set_status(database, &report, STATUS_DROPPED, now)?;
            dropped += 1;
        }
    }
    Ok(dropped)
}

/// The streamer signed out: no report waits for anyone. Done inside
/// `account.sign_out`, so it holds even when the app quits right after.
pub(crate) fn drop_at_sign_out(state: &AppState) {
    // An end nobody saw yet is queued first, so it is dropped with the rest.
    if let Err(error) = recover_missed_ends(&state.database, Utc::now()) {
        tracing::warn!("Stream report: could not check armed reports: {error:#}");
    }
    match drop_other_accounts(&state.database, None, Utc::now()) {
        Ok(0) => {}
        Ok(dropped) => {
            tracing::info!("Stream report: signed out; dropped {dropped} queued report(s).");
        }
        Err(error) => tracing::warn!("Stream report: {error:#}"),
    }
}

/// The destinations a session went live to, when the observer saw them.
fn saved_platforms(database: &Database, session_id: &str) -> Vec<StreamPlatform> {
    let Ok(conn) = database.lock() else {
        return Vec::new();
    };
    conn.query_row(
        "SELECT platforms_json FROM stream_report_emails WHERE session_id = ?1",
        params![session_id],
        |row| row.get::<_, String>(0),
    )
    .ok()
    .and_then(|json| serde_json::from_str(&json).ok())
    .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Runtime
// ---------------------------------------------------------------------------

/// Held in `AppState`.
#[derive(Debug, Default)]
pub struct StreamReportRuntime {
    env_disabled: AtomicBool,
    /// The web answered 404: an older deploy. Quiet for the rest of this run.
    web_missing: AtomicBool,
    /// Wakes the sender: a row was queued, or the account changed.
    wake: Notify,
    /// One send at a time, automatic or "Send the last one".
    send_lock: Mutex<()>,
    /// The signed-in account a test sends as, in place of the secrets store.
    #[cfg(test)]
    test_web: std::sync::Mutex<Option<WebAccess>>,
}

/// The signed-in account's address, or `None`.
async fn signed_in_email(state: &AppState) -> Option<String> {
    let session = state.account_session.lock().await;
    let account = crate::account::current_account(session.as_ref());
    if account.status != AccountStatus::SignedIn {
        return None;
    }
    account.email.filter(|email| !email.trim().is_empty())
}

/// What the sender needs to reach the web as the signed-in account.
#[derive(Debug, Clone)]
pub(crate) struct WebAccess {
    pub base_url: String,
    pub token: String,
    pub email: String,
}

pub(crate) async fn web_access(state: &AppState) -> Option<WebAccess> {
    #[cfg(test)]
    if let Some(web) = state.stream_report.test_web.lock().unwrap().clone() {
        return Some(web);
    }
    // The address and the token are one identity: read both under the account
    // transition lock, as an account refresh does (account.rs), so a sign-in
    // between the two reads can't pair one account's address with another's
    // token. The lock comes before `account_session`, the same order as there.
    let _transition = state.account_auth_transition.lock().await;
    let email = signed_in_email(state).await?;
    let token = crate::account::stored_session_token()?;
    Some(WebAccess {
        base_url: crate::videorc_api::api_base_url(),
        token,
        email,
    })
}

fn http_client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .user_agent(crate::performance_check::desktop_user_agent())
        .build()
        .ok()
}

pub(crate) async fn fetch_preference(
    client: &reqwest::Client,
    web: &WebAccess,
) -> PreferenceAnswer {
    let request = client
        .get(format!("{}{PREFERENCE_PATH}", web.base_url))
        .bearer_auth(&web.token);
    preference_answer(request.send().await).await
}

async fn put_preference(
    client: &reqwest::Client,
    web: &WebAccess,
    enabled: bool,
    history: bool,
) -> PreferenceAnswer {
    let request = client
        .put(format!("{}{PREFERENCE_PATH}", web.base_url))
        .bearer_auth(&web.token)
        .json(&if history {
            serde_json::json!({ "history": enabled })
        } else {
            serde_json::json!({ "enabled": enabled })
        });
    preference_answer(request.send().await).await
}

async fn preference_answer(
    response: Result<reqwest::Response, reqwest::Error>,
) -> PreferenceAnswer {
    match response {
        Ok(response) => {
            let status = response.status().as_u16();
            let body = response.text().await.ok();
            let answer = classify_preference(status, body.as_deref());
            if answer == PreferenceAnswer::Retry {
                tracing::info!("Stream report: the account's choice was answered {status}.");
            }
            answer
        }
        Err(error) => {
            tracing::info!(
                "Stream report: videorc.com did not answer: {}",
                error.without_url()
            );
            PreferenceAnswer::Retry
        }
    }
}

pub(crate) async fn post_report(
    client: &reqwest::Client,
    web: &WebAccess,
    report: &StreamReport,
) -> PostAnswer {
    let response = client
        .post(format!("{}{REPORT_PATH}", web.base_url))
        .bearer_auth(&web.token)
        .json(report)
        .send()
        .await;
    match response {
        Ok(response) => {
            let status = response.status().as_u16();
            let body = response.text().await.ok();
            let body_status = body
                .as_deref()
                .and_then(|body| serde_json::from_str::<WireSendAnswer>(body).ok())
                .and_then(|answer| answer.status);
            let answer = classify_post(status, body_status.as_deref());
            if answer == PostAnswer::Retry {
                tracing::info!("Stream report: the report was answered {status}.");
            }
            answer
        }
        Err(error) => {
            tracing::info!(
                "Stream report: videorc.com did not answer: {}",
                error.without_url()
            );
            PostAnswer::Retry
        }
    }
}

/// What became of one due report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delivery {
    Sent,
    Disabled,
    Dropped,
    Expired,
    /// The web failed: try again at this time, later after each attempt.
    Retry(DateTime<Utc>),
    /// No account to send as right now, though nobody signed out (that drops
    /// the row): look again at this time.
    Wait(DateTime<Utc>),
}

/// A report given up for `reason`, said in the log: a dropped report is
/// otherwise silent.
fn dropped(report: &QueuedReport, reason: &str) -> Delivery {
    tracing::info!(
        "Stream report for session {}: dropped ({reason}).",
        report.session_id
    );
    Delivery::Dropped
}

/// Sends one due report as `web`'s account. Never panics, never blocks the
/// stream: every failure becomes a status.
pub(crate) async fn deliver(
    state: &AppState,
    client: &reqwest::Client,
    web: Option<&WebAccess>,
    report: &QueuedReport,
    now: DateTime<Utc>,
) -> Delivery {
    if now - report.ended_at > MAX_AGE {
        return Delivery::Expired;
    }
    let wait = |reason: &str| {
        tracing::info!(
            "Stream report for session {}: waiting ({reason}).",
            report.session_id
        );
        Delivery::Wait(now + TimeDelta::from_std(RETRY_MAX).unwrap_or(TimeDelta::minutes(30)))
    };
    // A sign-out already dropped the row (`drop_at_sign_out`). Without one,
    // the account or its token could not be read, which can pass.
    let Some(web) = web else {
        return wait("the signed-in account could not be read");
    };
    if !same_account(&web.email, &report.account_email) {
        return dropped(report, "another account is signed in");
    }
    if state.stream_report.web_missing.load(Ordering::Acquire) {
        return dropped(report, "videorc.com has no stream report route");
    }
    // Only `MAX_AGE` ends the retries: a count ran out in under three hours
    // offline.
    let retry = || {
        let delay = retry_delay(report.attempts.saturating_add(1));
        Delivery::Retry(now + TimeDelta::from_std(delay).unwrap_or(TimeDelta::minutes(30)))
    };
    // The account's choice comes first: an "off" account sends no numbers.
    match fetch_preference(client, web).await {
        PreferenceAnswer::Known {
            enabled: false,
            history: None | Some(false),
            ..
        } => return Delivery::Disabled,
        PreferenceAnswer::Known { .. } => {}
        PreferenceAnswer::Unauthorized => {
            return wait("videorc.com refused the session (401)");
        }
        PreferenceAnswer::Missing => {
            state
                .stream_report
                .web_missing
                .store(true, Ordering::Release);
            return dropped(report, "videorc.com has no stream report route");
        }
        PreferenceAnswer::Retry => return retry(),
    }
    let built = match &report.interval {
        Some(window) => {
            interval_sessions(&state.database, &window.interval_id).and_then(|sessions| {
                crate::stream_report::load_interval_report(
                    &state.database,
                    &crate::stream_report::IntervalReportSource {
                        show_id: report.session_id.clone(),
                        interval_id: window.interval_id.clone(),
                        sessions,
                        started_at: window.started_at,
                        ended_at: report.ended_at,
                    },
                    report.report_id.clone(),
                    report.platforms.clone(),
                )
            })
        }
        None => crate::stream_report::load_report(
            &state.database,
            &report.session_id,
            report.report_id.clone(),
            report.platforms.clone(),
        ),
    };
    let built = match built {
        Ok(Some(built)) => built,
        Ok(None) => return dropped(report, "the session is gone or never went live"),
        Err(error) => {
            tracing::warn!("Stream report: could not read the session: {error:#}");
            return retry();
        }
    };
    match post_report(client, web, &built).await {
        PostAnswer::Sent => Delivery::Sent,
        PostAnswer::AlreadySent => {
            tracing::info!(
                "Stream report for session {}: videorc.com had already sent it.",
                report.session_id
            );
            Delivery::Sent
        }
        PostAnswer::Disabled => Delivery::Disabled,
        PostAnswer::Missing => {
            state
                .stream_report
                .web_missing
                .store(true, Ordering::Release);
            dropped(report, "videorc.com has no stream report route")
        }
        PostAnswer::RateLimited => dropped(report, "ten reports in a day already"),
        PostAnswer::Unauthorized => wait("videorc.com refused the session (401)"),
        PostAnswer::Refused(status) => {
            tracing::warn!("Stream report: videorc.com refused the report ({status}); dropped it.");
            Delivery::Dropped
        }
        PostAnswer::Retry => retry(),
    }
}

/// Records what became of one report.
fn settle(database: &Database, report: &QueuedReport, delivery: Delivery, now: DateTime<Utc>) {
    let result = match delivery {
        Delivery::Sent => set_status(database, report, STATUS_SENT, now),
        Delivery::Disabled => set_status(database, report, STATUS_DISABLED, now),
        Delivery::Dropped => set_status(database, report, STATUS_DROPPED, now),
        Delivery::Expired => set_status(database, report, STATUS_EXPIRED, now),
        Delivery::Wait(due_at) => reschedule(database, report, report.attempts, due_at, now),
        Delivery::Retry(due_at) => reschedule(
            database,
            report,
            report.attempts.saturating_add(1),
            due_at,
            now,
        ),
    };
    if let Err(error) = result {
        tracing::warn!("Stream report: could not save the report's status: {error:#}");
    }
    tracing::info!(
        "Stream report for session {}: {delivery:?}",
        report.session_id
    );
}

/// Sends every due report; returns when the next one is due.
async fn send_due(state: &AppState, client: &reqwest::Client) -> Option<DateTime<Utc>> {
    let _guard = state.stream_report.send_lock.lock().await;
    let reports = match reports_to_send(&state.database, Utc::now()) {
        Ok(reports) => reports,
        Err(error) => {
            // Look again later; without a time the sender would sleep until
            // the next stream queued a report.
            tracing::warn!("Stream report: queue unreadable: {error:#}");
            return Some(
                Utc::now() + TimeDelta::from_std(RETRY_MIN).unwrap_or(TimeDelta::minutes(1)),
            );
        }
    };
    let mut next_due: Option<DateTime<Utc>> = None;
    for report in reports {
        let now = Utc::now();
        if report.due_at > now {
            next_due = Some(next_due.map_or(report.due_at, |due| due.min(report.due_at)));
            continue;
        }
        let web = web_access(state).await;
        let delivery = deliver(state, client, web.as_ref(), &report, now).await;
        settle(&state.database, &report, delivery, Utc::now());
        if let Delivery::Retry(due_at) | Delivery::Wait(due_at) = delivery {
            next_due = Some(next_due.map_or(due_at, |due| due.min(due_at)));
        }
    }
    next_due
}

/// A clean quit, once the last session is finalized: sends every report still
/// waiting, due or not. The minute's wait only lets the last chat and viewer
/// rows settle, so an early report may miss the final few, which is better
/// than no report until the app is opened again. No request is made when
/// nothing waits.
pub(crate) async fn send_before_quit(state: &AppState) {
    if state.stream_report.env_disabled.load(Ordering::Acquire) {
        return;
    }
    send_waiting(state, QUIT_SEND_BUDGET).await;
}

async fn send_waiting(state: &AppState, budget: Duration) {
    // The end of a stream the quit itself stopped may not have been observed.
    if let Err(error) = recover_missed_ends(&state.database, Utc::now()) {
        tracing::warn!("Stream report: could not check armed reports: {error:#}");
    }
    let waiting = queued_reports(&state.database).map_or(0, |reports| reports.len());
    if waiting == 0 {
        return;
    }
    tracing::info!("Stream report: {waiting} waiting at quit; sending now.");
    let send = async {
        let client = http_client()?;
        let _guard = state.stream_report.send_lock.lock().await;
        // Read again under the lock: the sender may just have sent one.
        for report in reports_to_send(&state.database, Utc::now()).ok()? {
            let now = Utc::now();
            let web = web_access(state).await;
            let delivery = deliver(state, &client, web.as_ref(), &report, now).await;
            // A failure here leaves the row as it was, for the next launch.
            if !matches!(delivery, Delivery::Retry(_) | Delivery::Wait(_)) {
                settle(&state.database, &report, delivery, Utc::now());
            }
        }
        Some(())
    };
    let in_time = tokio::time::timeout(budget, send).await.is_ok();
    let left = queued_reports(&state.database).map_or(0, |reports| reports.len());
    if left > 0 {
        let why = if in_time { "not sent" } else { "out of time" };
        tracing::info!("Stream report: {left} kept for the next launch ({why}).");
    }
}

/// Boot: read the run's switch, then start the observer and the sender.
/// Never fails the backend.
pub(crate) fn spawn(state: &AppState) {
    let disabled = env_disables(std::env::var(DISABLE_ENV_VAR).ok().as_deref());
    state
        .stream_report
        .env_disabled
        .store(disabled, Ordering::Release);
    if disabled {
        return;
    }
    tokio::spawn(run_observer(state.clone(), state.events.subscribe()));
    tokio::spawn(run_sender(state.clone()));
}

async fn run_observer(state: AppState, mut events: broadcast::Receiver<ServerEvent>) {
    let mut tracker = LiveTracker::default();
    let mut intervals = crate::cloud_output_session::OutputSessionTracker::default();
    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                // The end of a live session may be among the missed events:
                // the sender's recovery finishes it from the session's row.
                tracing::debug!(
                    "Stream report: the observer missed {missed} event(s); checking armed reports."
                );
                state.stream_report.wake.notify_one();
                continue;
            }
            Err(broadcast::error::RecvError::Closed) => return,
        };
        // A benchmark session (Health → performance check) is not a stream.
        if state.performance_check.suppresses_event(&event.event) {
            continue;
        }
        if event.event == "account.changed" {
            // The server ended the session, not the streamer: the reports
            // wait for the same account to sign in again. Anyone else signing
            // in drops them, below.
            if AccountChangedEvent::deserialize(&event.payload)
                .is_ok_and(|change| change.reason == AccountChangeReason::SessionExpired)
            {
                continue;
            }
            let email = signed_in_email(&state).await;
            match drop_other_accounts(&state.database, email.as_deref(), Utc::now()) {
                Ok(0) => {}
                Ok(dropped) => tracing::info!(
                    "Stream report: the account changed; dropped {dropped} queued report(s)."
                ),
                Err(error) => tracing::warn!("Stream report: {error:#}"),
            }
            continue;
        }
        if event.event == crate::cloud_show::CLOUD_STATE_EVENT {
            observe_cloud_interval(&state, &mut intervals, &event).await;
            continue;
        }
        let ended = tracker.observe(&event, Utc::now());
        // Armed at go-live, so the report survives an end never seen here.
        if let Some(live) = tracker.to_arm()
            && let Some(email) = signed_in_email(&state).await
            && let Some(error) =
                arm_tracked(&state.database, &mut tracker, &live, &email, Utc::now())
        {
            tracing::warn!("Stream report: could not arm the report: {error:#}");
        }
        let Some(ended) = ended else {
            continue;
        };
        // Plan 249 S25: a local session that fed a cloud live interval is
        // reported once, by the interval, however often it was resumed.
        let email = if !worth_a_report(&ended)
            || crate::cloud_output_session::local_session_bound(&ended.session_id)
        {
            None
        } else {
            // Signed out: nobody to email.
            signed_in_email(&state).await
        };
        let Some(email) = email else {
            if let Err(error) = disarm(&state.database, &ended.session_id) {
                tracing::warn!("Stream report: {error:#}");
            }
            continue;
        };
        match enqueue(&state.database, &ended, &email, Utc::now()) {
            Ok(true) => {
                tracing::info!(
                    "Stream report for session {}: queued, due in {}s.",
                    ended.session_id,
                    SETTLE.as_secs()
                );
                state.stream_report.wake.notify_one();
            }
            Ok(false) => {}
            Err(error) => tracing::warn!("Stream report: could not queue the report: {error:#}"),
        }
    }
}

/// Plan 249 S25: a cloud live interval this computer may act for queues
/// its one report when the server ends it.
async fn observe_cloud_interval(
    state: &AppState,
    intervals: &mut crate::cloud_output_session::OutputSessionTracker,
    event: &ServerEvent,
) {
    use crate::cloud_output_session::OutputEvent;
    let Ok(status) = crate::cloud_show::CloudStatus::deserialize(&event.payload) else {
        return;
    };
    let now = Utc::now();
    // Every local session that fed the open interval (each solo resume is
    // a new one), so its report reads all of their rows.
    if let Some(local) = status.session_id.as_deref()
        && let Some(interval) = crate::cloud_services::canonical_live_interval(&status)
        && !interval.ended
        && let Some(show) = status.show.as_ref()
        && crate::cloud_controller::ownership_allows(&show.id)
        && let Err(error) = note_interval_session(&state.database, &show.id, &interval.id, local)
    {
        tracing::warn!("Stream report: could not note the interval's session: {error:#}");
    }
    for output in intervals.observe(&status, now, crate::cloud_controller::ownership_allows) {
        let OutputEvent::Ended {
            session, ended_at, ..
        } = &output
        else {
            continue;
        };
        if output.seconds_live().unwrap_or(0) < MIN_STREAM_SECONDS {
            continue;
        }
        let Some(email) = signed_in_email(state).await else {
            continue;
        };
        match enqueue_interval(&state.database, session, *ended_at, &email, now) {
            Ok(true) => {
                tracing::info!(
                    "Stream report for session {}: queued, due in {}s.",
                    session.show_id,
                    SETTLE.as_secs()
                );
                state.stream_report.wake.notify_one();
            }
            Ok(false) => {}
            Err(error) => tracing::warn!("Stream report: could not queue the report: {error:#}"),
        }
    }
}

async fn run_sender(state: AppState) {
    let Some(client) = http_client() else {
        return;
    };
    tokio::time::sleep(STARTUP_DELAY).await;
    loop {
        if let Err(error) = recover_missed_ends(&state.database, Utc::now()) {
            tracing::warn!("Stream report: could not check armed reports: {error:#}");
        }
        let next_due = send_due(&state, &client).await;
        let mut wait = next_due.map(|due| (due - Utc::now()).to_std().unwrap_or_default());
        // A live session's end may never reach the observer: look again.
        if any_armed(&state.database) {
            wait = Some(wait.map_or(ARMED_RECHECK, |wait| wait.min(ARMED_RECHECK)));
        }
        tokio::select! {
            () = state.stream_report.wake.notified() => {}
            () = sleep_for(wait) => {}
        }
    }
}

async fn sleep_for(wait: Option<Duration>) {
    match wait {
        Some(wait) => tokio::time::sleep(wait).await,
        None => std::future::pending().await,
    }
}

// ---------------------------------------------------------------------------
// RPCs
// ---------------------------------------------------------------------------

/// `streamReport.email.get`: the account's choice, read from the web.
pub(crate) async fn current_state(state: &AppState) -> StreamReportEmailState {
    if let Ok(snapshot) = tokio::time::timeout(RPC_BUDGET, read_state(state)).await {
        return snapshot;
    }
    // videorc.com is slow: the choice is unknown for now.
    let email = signed_in_email(state).await;
    StreamReportEmailState {
        signed_in: email.is_some(),
        email,
        enabled: None,
        history: None,
        env_disabled: state.stream_report.env_disabled.load(Ordering::Acquire),
    }
}

async fn read_state(state: &AppState) -> StreamReportEmailState {
    let env_disabled = state.stream_report.env_disabled.load(Ordering::Acquire);
    let Some(web) = web_access(state).await else {
        // Signed out, or signed in without a readable session token.
        let email = signed_in_email(state).await;
        return StreamReportEmailState {
            signed_in: email.is_some(),
            email,
            enabled: None,
            history: None,
            env_disabled,
        };
    };
    let Some(client) = http_client() else {
        return state_for(&web, None, env_disabled);
    };
    let answer = fetch_preference(&client, &web).await;
    preference_state(&web, answer, env_disabled)
}

/// `streamReport.email.set`.
pub(crate) async fn set_enabled(
    state: &AppState,
    enabled: bool,
) -> anyhow::Result<StreamReportEmailState> {
    tokio::time::timeout(RPC_BUDGET, save_enabled(state, enabled, false))
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("videorc.com didn't answer. Try again.")))
}

/// `streamReport.history.set`, with the same account checks and RPC budget.
pub(crate) async fn set_history(
    state: &AppState,
    enabled: bool,
) -> anyhow::Result<StreamReportEmailState> {
    tokio::time::timeout(RPC_BUDGET, save_enabled(state, enabled, true))
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("videorc.com didn't answer. Try again.")))
}

async fn save_enabled(
    state: &AppState,
    enabled: bool,
    history: bool,
) -> anyhow::Result<StreamReportEmailState> {
    let env_disabled = state.stream_report.env_disabled.load(Ordering::Acquire);
    let Some(web) = web_access(state).await else {
        anyhow::bail!("Sign in to Videorc to change stream report preferences.");
    };
    let client = http_client().ok_or_else(|| anyhow::anyhow!("No HTTP client."))?;
    match put_preference(&client, &web, enabled, history).await {
        answer @ PreferenceAnswer::Known { .. } => Ok(preference_state(&web, answer, env_disabled)),
        PreferenceAnswer::Unauthorized => anyhow::bail!("Sign in to Videorc again."),
        PreferenceAnswer::Missing => anyhow::bail!("videorc.com can't send stream reports yet."),
        PreferenceAnswer::Retry => anyhow::bail!("videorc.com didn't answer. Try again."),
    }
}

fn state_for(web: &WebAccess, enabled: Option<bool>, env_disabled: bool) -> StreamReportEmailState {
    StreamReportEmailState {
        signed_in: true,
        email: Some(web.email.clone()),
        enabled,
        history: None,
        env_disabled,
    }
}

fn preference_state(
    web: &WebAccess,
    answer: PreferenceAnswer,
    env_disabled: bool,
) -> StreamReportEmailState {
    match answer {
        PreferenceAnswer::Known {
            enabled,
            history,
            email,
        } => StreamReportEmailState {
            signed_in: true,
            email: email.or_else(|| Some(web.email.clone())),
            enabled: Some(enabled),
            history,
            env_disabled,
        },
        _ => state_for(web, None, env_disabled),
    }
}

/// `streamReport.email.sendLast`: the latest ended live session's report,
/// now, to the account's own address. A fresh report id each time: the
/// streamer asked for another copy. Ignores the 5-minute floor (it is the
/// owner's preview).
pub(crate) async fn send_last(state: &AppState) -> StreamReportSendResult {
    match tokio::time::timeout(RPC_BUDGET, send_last_now(state)).await {
        Ok(result) => result,
        Err(_) => {
            tracing::warn!(
                "Stream report: Send the last one ran out of its {}s budget.",
                RPC_BUDGET.as_secs()
            );
            StreamReportSendResult {
                status: StreamReportSendStatus::Failed,
                email: None,
            }
        }
    }
}

async fn send_last_now(state: &AppState) -> StreamReportSendResult {
    let result = |status, email: Option<&str>| StreamReportSendResult {
        status,
        email: email.map(str::to_string),
    };
    if state.stream_report.env_disabled.load(Ordering::Acquire) {
        return result(StreamReportSendStatus::Unavailable, None);
    }
    let Some(web) = web_access(state).await else {
        return result(StreamReportSendStatus::SignedOut, None);
    };
    let Some(client) = http_client() else {
        return result(StreamReportSendStatus::Failed, Some(&web.email));
    };
    let status = send_last_as(state, &client, &web).await;
    result(status, Some(&web.email))
}

/// "Send the last one" as `web`'s account. The account's choice comes first,
/// as for an automatic report: an "off" account sends no numbers.
pub(crate) async fn send_last_as(
    state: &AppState,
    client: &reqwest::Client,
    web: &WebAccess,
) -> StreamReportSendStatus {
    let _guard = state.stream_report.send_lock.lock().await;
    match fetch_preference(client, web).await {
        PreferenceAnswer::Known { enabled: false, .. } => return StreamReportSendStatus::Disabled,
        PreferenceAnswer::Known { enabled: true, .. } => {}
        PreferenceAnswer::Unauthorized => return StreamReportSendStatus::SignedOut,
        PreferenceAnswer::Missing => return StreamReportSendStatus::Unavailable,
        PreferenceAnswer::Retry => return StreamReportSendStatus::Failed,
    }
    let session_id = match crate::stream_report::latest_ended_live_session(&state.database) {
        Ok(Some(session_id)) => session_id,
        Ok(None) => return StreamReportSendStatus::NoStream,
        Err(error) => {
            tracing::warn!("Stream report: {error:#}");
            return StreamReportSendStatus::Failed;
        }
    };
    let built = crate::stream_report::load_report(
        &state.database,
        &session_id,
        uuid::Uuid::new_v4().to_string(),
        saved_platforms(&state.database, &session_id),
    );
    let built = match built {
        Ok(Some(built)) => built,
        Ok(None) => return StreamReportSendStatus::NoStream,
        Err(error) => {
            tracing::warn!("Stream report: could not read the session: {error:#}");
            return StreamReportSendStatus::Failed;
        }
    };
    match post_report(client, web, &built).await {
        PostAnswer::Sent => StreamReportSendStatus::Sent,
        PostAnswer::AlreadySent => StreamReportSendStatus::AlreadySent,
        PostAnswer::Disabled => StreamReportSendStatus::Disabled,
        PostAnswer::RateLimited => StreamReportSendStatus::RateLimited,
        PostAnswer::Unauthorized => StreamReportSendStatus::SignedOut,
        PostAnswer::Missing => StreamReportSendStatus::Unavailable,
        PostAnswer::Refused(_) | PostAnswer::Retry => StreamReportSendStatus::Failed,
    }
}

#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;

    /// A finished live session row with the columns the report reads.
    pub(crate) fn seed_live_session(
        database: &Database,
        id: &str,
        started_at: &str,
        ended_at: &str,
    ) {
        let conn = database.lock().unwrap();
        conn.execute(
            "INSERT INTO sessions (
                id, title, started_at, ended_at, status, mode, sources_json, layout_json,
                output_json
             ) VALUES (?1, 'Friday stream', ?2, ?3, 'completed', 'stream', '{}', '{}', '{}')",
            params![id, started_at, ended_at],
        )
        .unwrap();
    }

    /// A YouTube account connected at `connected_at`.
    pub(crate) fn connect_youtube(database: &Database, account_id: &str, connected_at: &str) {
        database
            .upsert_platform_account(crate::streaming::UpsertPlatformAccount {
                platform: StreamPlatform::Youtube,
                account_id: account_id.to_string(),
                account_label: "Test channel".to_string(),
                account_handle: None,
                avatar_url: None,
                scopes: Vec::new(),
                token_secret_ref: None,
                refresh_token_secret_ref: None,
                stream_key_secret_ref: None,
                expires_at: None,
                status: crate::streaming::PlatformAccountStatus::Connected,
            })
            .unwrap();
        database
            .lock()
            .unwrap()
            .execute(
                "UPDATE platform_accounts SET connected_at = ?1 WHERE platform = 'youtube'",
                [connected_at],
            )
            .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::{connect_youtube, seed_live_session};
    use super::*;
    use crate::streaming::{StreamTargetRuntime, StreamTargetState};
    use axum::extract::State;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::Mutex as StdMutex;

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-14T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            + TimeDelta::seconds(seconds)
    }

    fn status(state: &str, session_id: &str, extra: serde_json::Value) -> ServerEvent {
        let mut payload = json!({ "state": state, "sessionId": session_id });
        if let (Some(payload), Some(extra)) = (payload.as_object_mut(), extra.as_object()) {
            payload.extend(extra.clone());
        }
        ServerEvent {
            event: "recording.status".to_string(),
            payload,
        }
    }

    fn targets(session_id: &str, platforms: &[StreamPlatform]) -> ServerEvent {
        let snapshot = StreamTargetsSnapshot {
            session_id: session_id.to_string(),
            targets: platforms
                .iter()
                .enumerate()
                .map(|(index, platform)| StreamTargetRuntime {
                    target_id: format!("target-{index}"),
                    platform: *platform,
                    label: format!("Destination {index}"),
                    state: StreamTargetState::Connecting,
                    message: None,
                    redacted_url: None,
                    uplink_overflows: None,
                    uplink_overflow_at: None,
                })
                .collect(),
        };
        ServerEvent {
            event: "stream.targets".to_string(),
            payload: serde_json::to_value(snapshot).unwrap(),
        }
    }

    #[test]
    fn a_live_session_end_carries_its_destinations() {
        let mut tracker = LiveTracker::default();
        assert_eq!(
            tracker.observe(
                &status(
                    "streaming",
                    "s1",
                    json!({ "startedAt": at(0).to_rfc3339() })
                ),
                at(0)
            ),
            None
        );
        tracker.observe(
            &targets("s1", &[StreamPlatform::Twitch, StreamPlatform::Youtube]),
            at(1),
        );
        let ended = tracker
            .observe(
                &status("idle", "s1", json!({ "durationMs": 600_000 })),
                at(600),
            )
            .unwrap();
        assert_eq!(ended.session_id, "s1");
        assert_eq!(
            ended.platforms,
            vec![StreamPlatform::Youtube, StreamPlatform::Twitch]
        );
        assert_eq!(ended.seconds_live, 600);
        assert!(worth_a_report(&ended));
    }

    #[test]
    fn targets_before_the_running_status_still_count() {
        let mut tracker = LiveTracker::default();
        tracker.observe(&targets("s1", &[StreamPlatform::Kick]), at(0));
        tracker.observe(&status("recording", "s1", json!({})), at(0));
        let ended = tracker
            .observe(&status("idle", "s1", json!({})), at(400))
            .unwrap();
        assert_eq!(ended.platforms, vec![StreamPlatform::Kick]);
        assert_eq!(ended.seconds_live, 400);
    }

    #[test]
    fn recording_only_and_short_streams_get_no_report() {
        let mut tracker = LiveTracker::default();
        tracker.observe(&status("recording", "rec", json!({})), at(0));
        assert_eq!(
            tracker.observe(&status("idle", "rec", json!({})), at(900)),
            None
        );
        tracker.observe(&status("streaming", "short", json!({})), at(0));
        let short = tracker
            .observe(&status("idle", "short", json!({})), at(120))
            .unwrap();
        assert!(!worth_a_report(&short), "D5: under 5 minutes");
        // An end for another session changes nothing.
        tracker.observe(&status("streaming", "a", json!({})), at(0));
        assert_eq!(
            tracker.observe(&status("idle", "b", json!({})), at(900)),
            None
        );
    }

    #[test]
    fn web_answers_map_to_actions() {
        assert_eq!(classify_post(200, Some("sent")), PostAnswer::Sent);
        assert_eq!(classify_post(200, None), PostAnswer::Sent);
        assert_eq!(
            classify_post(200, Some("already-sent")),
            PostAnswer::AlreadySent
        );
        assert_eq!(classify_post(200, Some("disabled")), PostAnswer::Disabled);
        assert_eq!(classify_post(401, None), PostAnswer::Unauthorized);
        assert_eq!(classify_post(404, None), PostAnswer::Missing);
        assert_eq!(classify_post(429, None), PostAnswer::RateLimited);
        assert_eq!(classify_post(400, None), PostAnswer::Refused(400));
        assert_eq!(classify_post(413, None), PostAnswer::Refused(413));
        assert_eq!(classify_post(408, None), PostAnswer::Retry);
        assert_eq!(classify_post(503, None), PostAnswer::Retry);
        assert_eq!(
            classify_preference(200, Some(r#"{"enabled":false,"email":"a@b.c"}"#)),
            PreferenceAnswer::Known {
                enabled: false,
                history: None,
                email: Some("a@b.c".to_string())
            }
        );
        assert_eq!(
            classify_preference(200, Some("nope")),
            PreferenceAnswer::Retry
        );
        assert_eq!(
            classify_preference(401, None),
            PreferenceAnswer::Unauthorized
        );
        assert_eq!(classify_preference(404, None), PreferenceAnswer::Missing);
        assert_eq!(classify_preference(502, None), PreferenceAnswer::Retry);
    }

    #[test]
    fn retries_back_off_to_half_an_hour() {
        assert_eq!(retry_delay(1), Duration::from_secs(60));
        assert_eq!(retry_delay(2), Duration::from_secs(120));
        assert_eq!(retry_delay(20), RETRY_MAX);
        assert!(env_disables(Some("0")) && env_disables(Some(" OFF ")));
        assert!(!env_disables(Some("1")) && !env_disables(None));
    }

    fn ended(session_id: &str) -> EndedLive {
        EndedLive {
            session_id: session_id.to_string(),
            platforms: vec![StreamPlatform::Twitch],
            seconds_live: 3_600,
        }
    }

    #[test]
    fn the_queue_keeps_one_row_per_session_and_drops_other_accounts() {
        let database = Database::open_in_memory_for_tests();
        seed_live_session(
            &database,
            "s1",
            "2026-11-14T18:00:00Z",
            "2026-11-14T19:00:00Z",
        );
        seed_live_session(
            &database,
            "s2",
            "2026-11-14T20:00:00Z",
            "2026-11-14T21:00:00Z",
        );
        assert!(enqueue(&database, &ended("s1"), "Ada@Example.com", at(0)).unwrap());
        assert!(!enqueue(&database, &ended("s1"), "ada@example.com", at(5)).unwrap());
        assert!(enqueue(&database, &ended("s2"), "bo@example.com", at(10)).unwrap());
        let queued = queued_reports(&database).unwrap();
        assert_eq!(queued.len(), 2);
        assert_eq!(queued[0].due_at, at(60), "D6: due a minute after the end");
        assert_eq!(queued[0].platforms, vec![StreamPlatform::Twitch]);
        assert_eq!(
            drop_other_accounts(&database, Some("ada@example.com"), at(20)).unwrap(),
            1
        );
        let left = queued_reports(&database).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].session_id, "s1");
        assert_eq!(drop_other_accounts(&database, None, at(30)).unwrap(), 1);
        assert!(queued_reports(&database).unwrap().is_empty());
        // Deleting the session deletes its report row.
        database
            .lock()
            .unwrap()
            .execute("DELETE FROM sessions WHERE id = 's1'", [])
            .unwrap();
        assert_eq!(
            saved_platforms(&database, "s1"),
            Vec::<StreamPlatform>::new()
        );
    }

    /// A fake videorc.com: the preference answer, the report answer, and
    /// what the desktop sent.
    #[derive(Clone)]
    struct FakeWeb {
        preference: Arc<StdMutex<(u16, serde_json::Value)>>,
        report: Arc<StdMutex<(u16, serde_json::Value)>>,
        received: Arc<StdMutex<Vec<(String, serde_json::Value)>>>,
    }

    async fn fake_web(
        preference: (u16, serde_json::Value),
        report: (u16, serde_json::Value),
    ) -> (String, FakeWeb) {
        let web = FakeWeb {
            preference: Arc::new(StdMutex::new(preference)),
            report: Arc::new(StdMutex::new(report)),
            received: Arc::new(StdMutex::new(Vec::new())),
        };
        let app = Router::new()
            .route(
                PREFERENCE_PATH,
                get(
                    |State(web): State<FakeWeb>, headers: axum::http::HeaderMap| async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|value| value.to_str().ok())
                            .unwrap_or_default()
                            .to_string();
                        web.received
                            .lock()
                            .unwrap()
                            .push((format!("GET {auth}"), json!(null)));
                        let (status, body) = web.preference.lock().unwrap().clone();
                        (StatusCode::from_u16(status).unwrap(), Json(body)).into_response()
                    },
                ),
            )
            .route(
                REPORT_PATH,
                post(
                    |State(web): State<FakeWeb>, Json(body): Json<serde_json::Value>| async move {
                        web.received
                            .lock()
                            .unwrap()
                            .push(("POST".to_string(), body));
                        let (status, body) = web.report.lock().unwrap().clone();
                        (StatusCode::from_u16(status).unwrap(), Json(body)).into_response()
                    },
                ),
            )
            .with_state(web.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{address}"), web)
    }

    /// With YouTube connected since before every stream here.
    fn test_state() -> AppState {
        let database = Database::open_in_memory_for_tests();
        connect_youtube(&database, "channel-1", "2026-11-01T00:00:00Z");
        AppState::new(
            "test".into(),
            1234,
            tokio::sync::broadcast::channel(64).0,
            database,
        )
    }

    fn queued(state: &AppState) -> QueuedReport {
        seed_live_session(
            &state.database,
            "live-1",
            "2026-11-14T18:00:00Z",
            "2026-11-14T19:00:00Z",
        );
        state
            .database
            .add_session_log(
                "live-1",
                crate::protocol::HealthLevel::Info,
                crate::viewer_stats::VIEWER_SAMPLE_LOG_CODE,
                r#"{"sessionId":"live-1","platforms":[{"platform":"youtube","count":30},{"platform":"twitch","count":12}],"total":42,"at":"2026-11-14T18:10:00Z"}"#,
                None,
            )
            .unwrap();
        enqueue(
            &state.database,
            &EndedLive {
                session_id: "live-1".to_string(),
                platforms: vec![StreamPlatform::Youtube, StreamPlatform::Twitch],
                seconds_live: 3_600,
            },
            "ada@example.com",
            at(3_600),
        )
        .unwrap();
        queued_reports(&state.database).unwrap().remove(0)
    }

    /// Plan 249 S25: a solo show resumed once is one interval and one
    /// report, timed by the server and reading both feeding sessions.
    #[tokio::test]
    async fn a_cloud_interval_is_one_report_across_a_resume_with_a_derived_id() {
        use crate::cloud_output_session::{OutputSession, report_id};
        let state = test_state();
        for id in ["local-1", "local-2"] {
            seed_live_session(
                &state.database,
                id,
                "2026-11-14T17:58:00Z",
                "2026-11-14T18:30:00Z",
            );
        }
        for (id, at_viewers, count) in [
            ("local-1", "2026-11-14T18:05:00Z", 10),
            ("local-2", "2026-11-14T18:40:00Z", 25),
            // Before the first leg went live: never counted.
            ("local-1", "2026-11-14T17:59:00Z", 99),
        ] {
            state
                .database
                .add_session_log(
                    id,
                    crate::protocol::HealthLevel::Info,
                    crate::viewer_stats::VIEWER_SAMPLE_LOG_CODE,
                    &format!(
                        r#"{{"sessionId":"{id}","platforms":[{{"platform":"youtube","count":{count}}}],"total":{count},"at":"{at_viewers}"}}"#
                    ),
                    None,
                )
                .unwrap();
        }
        let session = OutputSession {
            show_id: "sh_solo".to_string(),
            interval_id: "iv_1".to_string(),
            kind: Some("solo".to_string()),
            live_since: at(0),
            platforms: vec![StreamPlatform::Youtube],
            local_session_id: Some("local-2".to_string()),
        };
        for local in ["local-1", "local-2", "local-2"] {
            note_interval_session(&state.database, "sh_solo", "iv_1", local).unwrap();
        }
        assert!(
            enqueue_interval(
                &state.database,
                &session,
                at(3_000),
                "ada@example.com",
                at(3_000)
            )
            .unwrap()
        );
        // Seen again (a relaunch, a poll): nothing more is queued.
        assert!(
            !enqueue_interval(
                &state.database,
                &session,
                at(3_000),
                "ada@example.com",
                at(3_010)
            )
            .unwrap()
        );
        // A resumed local session ending is not a report of its own.
        crate::cloud_output_session::note_status(&{
            let mut status = crate::cloud_show::CloudShowRuntime::default().status();
            status.show = Some(
                serde_json::from_value(json!({"id": "sh_solo", "nodeId": "managed", "resumable": false, "kind": "solo"}))
                    .unwrap(),
            );
            status.live_interval = Some(crate::cloud_show::CloudLiveInterval {
                id: "iv_1".to_string(),
                requested_at: "2026-11-14T18:00:00Z".to_string(),
                live_since: Some("2026-11-14T18:00:00Z".to_string()),
                end_requested_at: None,
                ended_at: None,
            });
            status.session_id = Some("local-2".to_string());
            status
        });
        assert!(crate::cloud_output_session::local_session_bound("local-2"));
        let queued = queued_reports(&state.database).unwrap();
        assert_eq!(queued.len(), 1);
        let report = queued[0].clone();
        assert_eq!(report.report_id, report_id(&session));
        let (base, web) = fake_web(
            (200, json!({ "enabled": true, "email": "ada@example.com" })),
            (200, json!({ "status": "sent" })),
        )
        .await;
        let client = http_client().unwrap();
        let delivery = deliver(
            &state,
            &client,
            Some(&access(&base, "ada@example.com")),
            &report,
            at(3_100),
        )
        .await;
        assert_eq!(delivery, Delivery::Sent);
        let received = web.received.lock().unwrap().clone();
        let body = &received[1].1;
        assert_eq!(body["reportId"], report_id(&session));
        assert_eq!(body["startedAt"], "2026-11-14T18:00:00Z");
        assert_eq!(body["endedAt"], "2026-11-14T18:50:00Z");
        // Both feeding sessions, nothing before the interval went live.
        assert_eq!(body["viewers"]["peak"], 25);
        assert_eq!(body["platforms"], json!(["youtube"]));
        settle(&state.database, &report, delivery, at(3_100));
        assert!(queued_reports(&state.database).unwrap().is_empty());
    }

    fn access(base_url: &str, email: &str) -> WebAccess {
        WebAccess {
            base_url: base_url.to_string(),
            token: "session-token".to_string(),
            email: email.to_string(),
        }
    }

    #[tokio::test]
    async fn a_due_report_is_sent_with_every_platform_youtube_included() {
        let state = test_state();
        let report = queued(&state);
        let (base, web) = fake_web(
            (200, json!({ "enabled": true, "email": "ada@example.com" })),
            (200, json!({ "status": "sent" })),
        )
        .await;
        let client = http_client().unwrap();
        let delivery = deliver(
            &state,
            &client,
            Some(&access(&base, "ADA@example.com")),
            &report,
            at(3_700),
        )
        .await;
        assert_eq!(delivery, Delivery::Sent);
        let received = web.received.lock().unwrap().clone();
        assert_eq!(
            received[0].0, "GET Bearer session-token",
            "preference first"
        );
        let body = &received[1].1;
        assert_eq!(body["version"], 1);
        assert_eq!(body["reportId"], report.report_id);
        assert!(body.get("youtubeOmitted").is_none());
        // D3: YouTube's 30 and Twitch's 12 are one total.
        assert_eq!(body["viewers"]["peak"], 42);
        assert_eq!(body["viewers"]["coverage"], json!(["youtube", "twitch"]));
        assert_eq!(body["platforms"], json!(["youtube", "twitch"]));
        settle(&state.database, &report, delivery, at(3_700));
        assert!(queued_reports(&state.database).unwrap().is_empty());
    }

    async fn disconnect_youtube(state: &AppState) {
        let command = json!({
            "id": "1", "method": "platformAccounts.disconnect", "params": { "platform": "youtube" },
        });
        let response = crate::handle_text_message(state, &command.to_string()).await;
        assert!(response.ok, "{response:?}");
    }

    fn last_post(web: &FakeWeb) -> serde_json::Value {
        let received = web.received.lock().unwrap();
        let post = received.iter().rev().find(|(kind, _)| kind == "POST");
        post.expect("a report").1.clone()
    }

    /// The privacy policy: YouTube's numbers go at once when YouTube is
    /// disconnected. A report still waiting then is sent without them.
    #[tokio::test]
    async fn a_waiting_report_leaves_youtube_out_once_it_is_disconnected() {
        let (base, web) = fake_web(
            (200, json!({ "enabled": true })),
            (200, json!({ "status": "sent" })),
        )
        .await;
        let client = http_client().unwrap();
        let ada = access(&base, "ada@example.com");
        for case in [
            "disconnected",
            "the same channel again",
            "another channel",
            "by an older version",
        ] {
            let state = test_state();
            let report = queued(&state);
            if case == "by an older version" {
                // It removed the account and kept no record of when.
                state
                    .database
                    .lock()
                    .unwrap()
                    .execute("DELETE FROM platform_accounts", [])
                    .unwrap();
            } else {
                disconnect_youtube(&state).await;
            }
            match case {
                "disconnected" => {}
                "another channel" => {
                    connect_youtube(&state.database, "channel-2", &stamp(Utc::now()));
                }
                _ => connect_youtube(&state.database, "channel-1", &stamp(Utc::now())),
            }
            assert_eq!(
                deliver(&state, &client, Some(&ada), &report, at(3_700)).await,
                Delivery::Sent,
                "{case}"
            );
            let body = last_post(&web);
            assert_eq!(body["reportId"], report.report_id, "{case}");
            assert_eq!(body["viewers"]["peak"], 12, "{case}");
            assert_eq!(body["viewers"]["coverage"], json!(["twitch"]), "{case}");
            assert_eq!(
                body["platforms"],
                json!(["youtube", "twitch"]),
                "{case}: where it went live is not YouTube's data"
            );
        }
    }

    /// Nothing but YouTube's numbers: the usual report of a stream nobody
    /// counted, from every way a report is sent.
    #[tokio::test]
    async fn a_youtube_only_stream_is_reported_without_numbers_after_a_disconnect() {
        let state = test_state();
        seed_live_session(
            &state.database,
            "yt-only",
            "2026-11-14T18:00:00Z",
            "2026-11-14T19:00:00Z",
        );
        state
            .database
            .add_session_log(
                "yt-only",
                crate::protocol::HealthLevel::Info,
                crate::viewer_stats::VIEWER_SAMPLE_LOG_CODE,
                r#"{"sessionId":"yt-only","platforms":[{"platform":"youtube","count":30}],"total":30,"at":"2026-11-14T18:10:00Z"}"#,
                None,
            )
            .unwrap();
        let live = EndedLive {
            session_id: "yt-only".to_string(),
            platforms: vec![StreamPlatform::Youtube],
            seconds_live: 3_600,
        };
        assert!(enqueue(&state.database, &live, "ada@example.com", at(3_600)).unwrap());
        // The same rows, as a cloud show's report reads them.
        note_interval_session(&state.database, "sh_yt", "iv_yt", "yt-only").unwrap();
        let show = crate::cloud_output_session::OutputSession {
            show_id: "sh_yt".to_string(),
            interval_id: "iv_yt".to_string(),
            kind: Some("solo".to_string()),
            live_since: at(0),
            platforms: vec![StreamPlatform::Youtube],
            local_session_id: None,
        };
        assert!(
            enqueue_interval(
                &state.database,
                &show,
                at(3_600),
                "ada@example.com",
                at(3_600)
            )
            .unwrap()
        );
        let (base, web) = fake_web(
            (200, json!({ "enabled": true })),
            (200, json!({ "status": "sent" })),
        )
        .await;
        let client = http_client().unwrap();
        let ada = access(&base, "ada@example.com");
        let waiting = queued_reports(&state.database).unwrap();
        assert_eq!(waiting.len(), 2);
        disconnect_youtube(&state).await;
        let empty = |body: serde_json::Value| {
            assert_eq!(body["startedAt"], "2026-11-14T18:00:00Z");
            assert_eq!(body["endedAt"], "2026-11-14T19:00:00Z");
            assert_eq!(body["title"], "Friday stream");
            assert_eq!(body["platforms"], json!(["youtube"]));
            assert_eq!(body.get("viewers"), None);
            assert_eq!(body["views"], json!({ "byPlatform": [] }));
        };
        for report in &waiting {
            let delivery = deliver(&state, &client, Some(&ada), report, at(3_700)).await;
            assert_eq!(delivery, Delivery::Sent);
            empty(last_post(&web));
        }
        assert_eq!(
            send_last_as(&state, &client, &ada).await,
            StreamReportSendStatus::Sent
        );
        empty(last_post(&web));
    }

    #[tokio::test]
    async fn an_account_that_turned_it_off_sends_no_numbers() {
        let state = test_state();
        let report = queued(&state);
        let (base, web) = fake_web((200, json!({ "enabled": false })), (500, json!({}))).await;
        let client = http_client().unwrap();
        let delivery = deliver(
            &state,
            &client,
            Some(&access(&base, "ada@example.com")),
            &report,
            at(3_700),
        )
        .await;
        assert_eq!(delivery, Delivery::Disabled);
        assert_eq!(web.received.lock().unwrap().len(), 1, "no POST");
    }

    #[tokio::test]
    async fn web_failures_retry_refusals_drop_and_404_quiets_the_run() {
        let state = test_state();
        let report = queued(&state);
        let client = http_client().unwrap();
        let (base, web) = fake_web((200, json!({ "enabled": true })), (503, json!({}))).await;
        let ada = access(&base, "ada@example.com");
        let delivery = deliver(&state, &client, Some(&ada), &report, at(3_700)).await;
        assert_eq!(delivery, Delivery::Retry(at(3_760)));
        *web.report.lock().unwrap() = (429, json!({}));
        assert_eq!(
            deliver(&state, &client, Some(&ada), &report, at(3_700)).await,
            Delivery::Dropped
        );
        *web.report.lock().unwrap() = (400, json!({}));
        assert_eq!(
            deliver(&state, &client, Some(&ada), &report, at(3_700)).await,
            Delivery::Dropped
        );
        // A long outage never runs the retries out; only the age does.
        let tired = QueuedReport {
            attempts: 50,
            ..report.clone()
        };
        *web.report.lock().unwrap() = (502, json!({}));
        assert_eq!(
            deliver(&state, &client, Some(&ada), &tired, at(3_700)).await,
            Delivery::Retry(at(3_700 + 30 * 60))
        );
        // A session the web refuses waits for the next sign-in.
        *web.report.lock().unwrap() = (401, json!({}));
        assert_eq!(
            deliver(&state, &client, Some(&ada), &report, at(3_700)).await,
            Delivery::Wait(at(3_700 + 30 * 60))
        );
        // An older videorc.com: dropped, and nothing more is asked this run.
        *web.preference.lock().unwrap() = (404, json!({}));
        assert_eq!(
            deliver(&state, &client, Some(&ada), &report, at(3_700)).await,
            Delivery::Dropped
        );
        let asked = web.received.lock().unwrap().len();
        *web.preference.lock().unwrap() = (200, json!({ "enabled": true }));
        assert_eq!(
            deliver(&state, &client, Some(&ada), &report, at(3_700)).await,
            Delivery::Dropped
        );
        assert_eq!(web.received.lock().unwrap().len(), asked);
    }

    #[test]
    fn every_rpc_gives_up_inside_the_mutation_watchdog() {
        // A mutation past the watchdog restarts the backend, even mid-stream.
        assert!(RPC_BUDGET + Duration::from_secs(1) < crate::WEBSOCKET_MUTATION_MAX_EXECUTION_AGE);
        assert!(
            RPC_BUDGET < REQUEST_TIMEOUT,
            "the budget, not the client, cuts an RPC off"
        );
    }

    #[tokio::test]
    async fn send_the_last_one_asks_the_account_first_and_skips_a_running_stream() {
        let state = test_state();
        let _ = queued(&state);
        let client = http_client().unwrap();
        // Off: no numbers leave the computer.
        let (base, web) = fake_web((200, json!({ "enabled": false })), (200, json!({}))).await;
        let ada = access(&base, "ada@example.com");
        assert_eq!(
            send_last_as(&state, &client, &ada).await,
            StreamReportSendStatus::Disabled
        );
        assert_eq!(web.received.lock().unwrap().len(), 1, "no POST");
        // On, with a stream still running: the ended one goes.
        {
            let conn = state.database.lock().unwrap();
            conn.execute(
                "INSERT INTO sessions (
                    id, title, started_at, status, mode, sources_json, layout_json, output_json
                 ) VALUES ('live-2', 'Live now', '2026-11-14T21:00:00Z', 'running', 'stream',
                    '{}', '{}', '{}')",
                [],
            )
            .unwrap();
        }
        *web.preference.lock().unwrap() = (200, json!({ "enabled": true }));
        *web.report.lock().unwrap() = (200, json!({ "status": "sent" }));
        assert_eq!(
            send_last_as(&state, &client, &ada).await,
            StreamReportSendStatus::Sent
        );
        let received = web.received.lock().unwrap().clone();
        let body = &received.last().unwrap().1;
        assert_eq!(body["endedAt"], "2026-11-14T19:00:00Z");
        assert_eq!(body["viewers"]["peak"], 42);
    }

    #[tokio::test]
    async fn another_account_no_account_or_a_stale_report_never_sends() {
        let state = test_state();
        let report = queued(&state);
        let (base, web) = fake_web((200, json!({ "enabled": true })), (200, json!({}))).await;
        let client = http_client().unwrap();
        assert_eq!(
            deliver(
                &state,
                &client,
                Some(&access(&base, "bo@example.com")),
                &report,
                at(3_700)
            )
            .await,
            Delivery::Dropped
        );
        assert_eq!(
            deliver(&state, &client, None, &report, at(3_700)).await,
            Delivery::Wait(at(3_700 + 30 * 60)),
            "an unreadable account is not a sign-out"
        );
        assert_eq!(
            deliver(
                &state,
                &client,
                Some(&access(&base, "ada@example.com")),
                &report,
                at(3_600 + 15 * 24 * 3_600)
            )
            .await,
            Delivery::Expired,
            "D6: older than 14 days"
        );
        assert!(web.received.lock().unwrap().is_empty());
    }

    const FOURTEEN_DAYS: i64 = 14 * 24 * 3_600;

    /// D6 (owner, 2026-12-28): a report waits up to 14 days after the stream,
    /// for the account it was queued for and nobody else.
    #[tokio::test]
    async fn a_report_waits_up_to_14_days_and_only_for_its_own_account() {
        let state = test_state();
        let report = queued(&state);
        let (base, web) = fake_web(
            (200, json!({ "enabled": true })),
            (200, json!({ "status": "sent" })),
        )
        .await;
        let client = http_client().unwrap();
        let ada = access(&base, "ada@example.com");
        let bo = access(&base, "bo@example.com");
        let just_under = at(3_600 + FOURTEEN_DAYS - 1);
        let just_over = at(3_600 + FOURTEEN_DAYS + 1);
        assert_eq!(
            deliver(&state, &client, Some(&bo), &report, just_under).await,
            Delivery::Dropped
        );
        assert_eq!(
            deliver(&state, &client, Some(&ada), &report, just_over).await,
            Delivery::Expired
        );
        assert!(web.received.lock().unwrap().is_empty(), "nothing was asked");
        assert_eq!(
            deliver(&state, &client, Some(&ada), &report, just_under).await,
            Delivery::Sent
        );
        assert_eq!(posts(&web), vec![json!(report.report_id)]);
    }

    /// The same 14 days for an end nobody saw, found at a later launch.
    #[test]
    fn a_missed_end_is_recovered_for_14_days() {
        let database = Database::open_in_memory_for_tests();
        let end = ended_at("2026-12-01T19:00:00Z");
        for id in ["under", "over"] {
            start_session_row(&database, id, "stream", "2026-12-01T18:00:00Z");
            let live = LiveToArm {
                session_id: id.to_string(),
                platforms: vec![StreamPlatform::Twitch],
            };
            assert!(arm(&database, &live, "ada@example.com", end).unwrap());
        }
        let recovered = |id: &str, seconds: i64| {
            finish_session_row(&database, id, "2026-12-01T19:00:00Z", 3_600_000);
            recover_missed_ends(&database, end + TimeDelta::seconds(seconds))
                .unwrap()
                .into_iter()
                .find(|(session_id, _)| session_id == id)
                .map(|(_, outcome)| outcome)
        };
        assert_eq!(
            recovered("under", FOURTEEN_DAYS - 1),
            Some(Recovered::Queued)
        );
        assert_eq!(
            recovered("over", FOURTEEN_DAYS + 1),
            Some(Recovered::Expired)
        );
        assert_eq!(row_status(&database, "under").unwrap().0, STATUS_QUEUED);
        assert_eq!(row_status(&database, "over").unwrap().0, STATUS_EXPIRED);
    }

    /// Rows as 0.40.4 and older left them, opened by this version: one still
    /// queued after a week offline goes once, under the id it already had,
    /// and one the old 3-day limit gave up stays given up.
    #[tokio::test]
    async fn a_report_queued_by_an_older_version_is_sent_after_a_week() {
        let state = test_state();
        let now = Utc::now();
        let week_ago = now - TimeDelta::days(7);
        for (id, report_id, status) in [
            ("waiting", "8d5b1c1e-5a53-4c0e-9d57-0d6c8a1f0001", "queued"),
            (
                "given-up",
                "8d5b1c1e-5a53-4c0e-9d57-0d6c8a1f0002",
                "expired",
            ),
        ] {
            seed_live_session(
                &state.database,
                id,
                &stamp(week_ago - TimeDelta::hours(1)),
                &stamp(week_ago),
            );
            state
                .database
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO stream_report_emails (
                        session_id, report_id, platforms_json, account_email, status, due_at,
                        ended_at, attempts, updated_at
                     ) VALUES (?1, ?2, '[\"twitch\"]', 'ada@example.com', ?3, ?4, ?5, 9, ?4)",
                    params![
                        id,
                        report_id,
                        status,
                        stamp(week_ago + TimeDelta::hours(2)),
                        stamp(week_ago)
                    ],
                )
                .unwrap();
        }
        let (base, web) = fake_web(
            (200, json!({ "enabled": true })),
            (200, json!({ "status": "sent" })),
        )
        .await;
        *state.stream_report.test_web.lock().unwrap() = Some(access(&base, "ada@example.com"));
        let client = http_client().unwrap();
        assert_eq!(send_due(&state, &client).await, None);
        assert_eq!(send_due(&state, &client).await, None);
        assert_eq!(
            posts(&web),
            vec![json!("8d5b1c1e-5a53-4c0e-9d57-0d6c8a1f0001")]
        );
        assert_eq!(
            row_status(&state.database, "waiting").unwrap().0,
            STATUS_SENT
        );
        assert_eq!(
            row_status(&state.database, "given-up").unwrap().0,
            STATUS_EXPIRED
        );
    }

    /// At most [`MAX_WAITING`] wait, whatever their kind. The newest streams'
    /// go first, so videorc.com's ten emails a day are theirs, and the oldest
    /// are given up before it is asked.
    #[tokio::test]
    async fn only_the_newest_waiting_reports_are_sent_and_they_go_first() {
        let state = test_state();
        let now = Utc::now();
        let mut ids = Vec::new();
        // One stream every ten hours, the newest first: 32 in 14 days.
        for index in 1..=32 {
            let end = now - TimeDelta::hours(10 * index);
            // The two oldest are cloud intervals.
            if index > 30 {
                let session = crate::cloud_output_session::OutputSession {
                    show_id: format!("sh_{index}"),
                    interval_id: format!("iv_{index}"),
                    kind: Some("solo".to_string()),
                    live_since: end - TimeDelta::hours(1),
                    platforms: vec![StreamPlatform::Youtube],
                    local_session_id: None,
                };
                assert!(
                    enqueue_interval(&state.database, &session, end, "ada@example.com", end)
                        .unwrap()
                );
                continue;
            }
            let id = format!("live-{index}");
            seed_live_session(
                &state.database,
                &id,
                &stamp(end - TimeDelta::hours(1)),
                &stamp(end),
            );
            assert!(enqueue(&state.database, &ended(&id), "ada@example.com", end).unwrap());
            ids.push(json!(row_status(&state.database, &id).unwrap().1));
        }
        assert_eq!(queued_reports(&state.database).unwrap().len(), 32);
        let (base, web) = fake_web(
            (200, json!({ "enabled": true })),
            (200, json!({ "status": "sent" })),
        )
        .await;
        *state.stream_report.test_web.lock().unwrap() = Some(access(&base, "ada@example.com"));
        assert_eq!(send_due(&state, &http_client().unwrap()).await, None);
        assert_eq!(posts(&web), ids, "thirty, the newest first");
        assert!(queued_reports(&state.database).unwrap().is_empty());
        let dropped: i64 = state
            .database
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM cloud_interval_report_emails WHERE status = ?1",
                params![STATUS_DROPPED],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(dropped, 2);
    }

    /// A stream whose end nobody saw is not queued yet when the streamer signs
    /// out: signing in again must not bring its report back.
    #[tokio::test]
    async fn a_sign_out_drops_the_report_of_a_missed_end_too() {
        let state = test_state();
        let end = Utc::now() - TimeDelta::days(1);
        let start = stamp(end - TimeDelta::hours(1));
        start_session_row(&state.database, "missed", "stream", &start);
        let live = LiveToArm {
            session_id: "missed".to_string(),
            platforms: vec![StreamPlatform::Twitch],
        };
        assert!(arm(&state.database, &live, "ada@example.com", end).unwrap());
        finish_session_row(&state.database, "missed", &stamp(end), 3_600_000);
        drop_at_sign_out(&state);
        assert_eq!(
            row_status(&state.database, "missed").unwrap().0,
            STATUS_DROPPED
        );
        assert!(
            recover_missed_ends(&state.database, Utc::now())
                .unwrap()
                .is_empty()
        );
        assert!(queued_reports(&state.database).unwrap().is_empty());
    }

    #[test]
    fn history_preference_and_extended_answers_are_backward_compatible() {
        for history in [false, true] {
            assert_eq!(
                classify_preference(
                    200,
                    Some(&json!({"enabled":false,"history":history}).to_string())
                ),
                PreferenceAnswer::Known {
                    enabled: false,
                    history: Some(history),
                    email: None
                }
            );
        }
        for history in ["saved", "off", "limit"] {
            let wire: WireSendAnswer = serde_json::from_value(
                json!({"status":"disabled","history":history,"historyId":"st_example"}),
            )
            .unwrap();
            assert_eq!(
                classify_post(200, wire.status.as_deref()),
                PostAnswer::Disabled
            );
        }
        let unknown = StreamReportEmailState {
            signed_in: false,
            email: None,
            enabled: None,
            history: None,
            env_disabled: false,
        };
        assert!(
            serde_json::to_value(unknown)
                .unwrap()
                .get("history")
                .is_none()
        );
    }

    #[tokio::test]
    async fn history_on_posts_when_email_is_off() {
        let state = test_state();
        let report = queued(&state);
        let (base, web) = fake_web(
            (200, json!({"enabled":false,"history":true})),
            (
                200,
                json!({"status":"disabled","history":"saved","historyId":"st_example"}),
            ),
        )
        .await;
        let delivery = deliver(
            &state,
            &http_client().unwrap(),
            Some(&access(&base, "ada@example.com")),
            &report,
            at(3700),
        )
        .await;
        assert_eq!(delivery, Delivery::Disabled); // Email status retains its meaning.
        assert_eq!(
            web.received.lock().unwrap().len(),
            2,
            "the report still reached history"
        );
    }

    #[tokio::test]
    async fn history_put_sends_only_history_and_email_put_only_enabled() {
        let received = Arc::new(StdMutex::new(Vec::<serde_json::Value>::new()));
        let sink = received.clone();
        let app = Router::new().route(
            PREFERENCE_PATH,
            axum::routing::put(move |Json(body): Json<serde_json::Value>| {
                let sink = sink.clone();
                async move {
                    sink.lock().unwrap().push(body);
                    Json(json!({"enabled":true,"history":false}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let web = access(
            &format!("http://{}", listener.local_addr().unwrap()),
            "ada@example.com",
        );
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = http_client().unwrap();
        assert!(matches!(
            put_preference(&client, &web, false, true).await,
            PreferenceAnswer::Known {
                history: Some(false),
                ..
            }
        ));
        assert!(matches!(
            put_preference(&client, &web, true, false).await,
            PreferenceAnswer::Known { enabled: true, .. }
        ));
        assert_eq!(
            *received.lock().unwrap(),
            vec![json!({"history":false}), json!({"enabled":true})]
        );
        task.abort();
    }

    // -----------------------------------------------------------------------
    // Armed at go-live, recovered when the end is missed (fix list item 15)
    // -----------------------------------------------------------------------

    async fn signed_in_as(state: &AppState, email: &str) {
        *state.account_session.lock().await = Some(crate::protocol::VideorcAccountSnapshot {
            status: AccountStatus::SignedIn,
            username: Some("ada".to_string()),
            display_name: None,
            email: Some(email.to_string()),
            avatar_url: None,
        });
    }

    /// A session row as `session.start` writes it: running, no end yet.
    fn start_session_row(database: &Database, id: &str, mode: &str, started_at: &str) {
        database
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO sessions (
                    id, title, started_at, status, mode, sources_json, layout_json, output_json
                 ) VALUES (?1, 'Friday stream', ?2, 'running', ?3, '{}', '{}', '{}')",
                params![id, started_at, mode],
            )
            .unwrap();
    }

    /// The row as the backend's stop writes it.
    fn finish_session_row(database: &Database, id: &str, ended_at: &str, duration_ms: i64) {
        database
            .finish_session(
                id,
                "completed",
                Some(ended_at.to_string()),
                None,
                Some(duration_ms),
            )
            .unwrap();
    }

    fn viewer_sample(database: &Database, id: &str) {
        database
            .add_session_log(
                id,
                crate::protocol::HealthLevel::Info,
                crate::viewer_stats::VIEWER_SAMPLE_LOG_CODE,
                &format!(
                    r#"{{"sessionId":"{id}","platforms":[{{"platform":"youtube","count":30}},{{"platform":"twitch","count":12}}],"total":42,"at":"2026-12-17T18:10:00Z"}}"#
                ),
                None,
            )
            .unwrap();
    }

    fn row_status(database: &Database, id: &str) -> Option<(String, String)> {
        use rusqlite::OptionalExtension;
        database
            .lock()
            .unwrap()
            .query_row(
                "SELECT status, report_id FROM stream_report_emails WHERE session_id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .unwrap()
    }

    fn row_count(database: &Database) -> i64 {
        database
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM stream_report_emails", [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn send(state: &AppState, event: ServerEvent) {
        state.events.send(event).unwrap();
    }

    /// Lets the observer task drain what was sent.
    async fn let_observer_run() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    fn spawn_observer(state: &AppState) -> tokio::task::JoinHandle<()> {
        tokio::spawn(run_observer(state.clone(), state.events.subscribe()))
    }

    fn ended_at(value: &str) -> DateTime<Utc> {
        parse_utc(value).unwrap()
    }

    /// The GPUI app's Go Live, as the backend publishes it: the Clips ring
    /// hands over to the live session (its own id), the destinations arrive,
    /// End stops it and the ring re-arms. One row, armed at go-live, queued
    /// at the end, and exactly one report with the session's numbers.
    #[tokio::test]
    async fn a_gpui_go_live_and_end_send_exactly_one_report_with_its_numbers() {
        let state = test_state();
        signed_in_as(&state, "ada@example.com").await;
        let observer = spawn_observer(&state);

        send(&state, status("recording", "ring-1", json!({})));
        send(&state, status("idle", "ring-1", json!({})));
        start_session_row(
            &state.database,
            "live-gpui",
            "record+stream",
            "2026-12-17T18:00:00Z",
        );
        send(&state, status("starting", "live-gpui", json!({})));
        send(
            &state,
            status(
                "recording",
                "live-gpui",
                json!({ "startedAt": "2026-12-17T18:00:00Z", "streamUrl": "rtmp://redacted" }),
            ),
        );
        send(
            &state,
            targets(
                "live-gpui",
                &[StreamPlatform::Twitch, StreamPlatform::Youtube],
            ),
        );
        let_observer_run().await;
        let (armed, report_id) = row_status(&state.database, "live-gpui").expect("armed");
        assert_eq!(armed, STATUS_LIVE, "armed at go-live, never sent as it is");
        assert!(queued_reports(&state.database).unwrap().is_empty());
        assert_eq!(
            saved_platforms(&state.database, "live-gpui"),
            vec![StreamPlatform::Youtube, StreamPlatform::Twitch]
        );

        viewer_sample(&state.database, "live-gpui");
        finish_session_row(
            &state.database,
            "live-gpui",
            "2026-12-17T19:00:00Z",
            3_600_000,
        );
        send(&state, status("stopping", "live-gpui", json!({})));
        send(
            &state,
            status("idle", "live-gpui", json!({ "durationMs": 3_600_000 })),
        );
        send(&state, status("recording", "ring-2", json!({})));
        let_observer_run().await;
        observer.abort();

        // The recovery finds nothing more to do: the end was seen.
        assert!(
            recover_missed_ends(&state.database, ended_at("2026-12-17T19:01:00Z"))
                .unwrap()
                .is_empty()
        );
        let queued = queued_reports(&state.database).unwrap();
        assert_eq!(queued.len(), 1, "one report for one stream");
        assert_eq!(queued[0].session_id, "live-gpui");
        assert_eq!(queued[0].report_id, report_id, "the armed row's id");
        assert_eq!(row_count(&state.database), 1, "no row for the Clips ring");

        let (base, web) = fake_web(
            (200, json!({ "enabled": true, "email": "ada@example.com" })),
            (200, json!({ "status": "sent" })),
        )
        .await;
        let client = http_client().unwrap();
        let delivery = deliver(
            &state,
            &client,
            Some(&access(&base, "ada@example.com")),
            &queued[0],
            ended_at("2026-12-17T19:02:00Z"),
        )
        .await;
        assert_eq!(delivery, Delivery::Sent);
        settle(
            &state.database,
            &queued[0],
            delivery,
            ended_at("2026-12-17T19:02:00Z"),
        );
        let received = web.received.lock().unwrap().clone();
        let posts: Vec<_> = received.iter().filter(|(kind, _)| kind == "POST").collect();
        assert_eq!(posts.len(), 1, "exactly one report request");
        let body = &posts[0].1;
        assert_eq!(body["version"], 1);
        assert_eq!(body["reportId"], report_id);
        assert_eq!(body["startedAt"], "2026-12-17T18:00:00Z");
        assert_eq!(body["endedAt"], "2026-12-17T19:00:00Z");
        assert_eq!(body["title"], "Friday stream");
        assert_eq!(body["platforms"], json!(["youtube", "twitch"]));
        assert_eq!(body["viewers"]["peak"], 42);
        assert_eq!(body["viewers"]["coverage"], json!(["youtube", "twitch"]));
        assert_eq!(body["views"], json!({ "byPlatform": [] }));
        assert!(queued_reports(&state.database).unwrap().is_empty());
        assert_eq!(
            row_status(&state.database, "live-gpui").unwrap().0,
            STATUS_SENT
        );
    }

    /// The end is lost on a lagged event bus (before this fix, the report
    /// with it). The lag wakes the sender, whose recovery queues the armed
    /// row from the session's own end; a late end and a second recovery add
    /// nothing, and the report goes once.
    #[tokio::test]
    async fn an_end_the_observer_missed_is_recovered_from_the_session_row_once() {
        let state = test_state();
        signed_in_as(&state, "ada@example.com").await;
        let observer = spawn_observer(&state);
        start_session_row(
            &state.database,
            "live-lag",
            "stream",
            "2026-12-17T18:00:00Z",
        );
        send(
            &state,
            status(
                "streaming",
                "live-lag",
                json!({ "startedAt": "2026-12-17T18:00:00Z" }),
            ),
        );
        send(&state, targets("live-lag", &[StreamPlatform::Youtube]));
        let_observer_run().await;
        assert_eq!(
            row_status(&state.database, "live-lag").unwrap().0,
            STATUS_LIVE
        );

        // The stop's burst overruns the observer's queue (64 here, 256 in
        // the app) before it runs again: the end is overwritten.
        viewer_sample(&state.database, "live-lag");
        finish_session_row(
            &state.database,
            "live-lag",
            "2026-12-17T19:00:00Z",
            3_600_000,
        );
        send(
            &state,
            status("idle", "live-lag", json!({ "durationMs": 3_600_000 })),
        );
        for _ in 0..100 {
            send(
                &state,
                ServerEvent {
                    event: "session.log".to_string(),
                    payload: json!({ "sessionId": "live-lag" }),
                },
            );
        }
        let_observer_run().await;
        observer.abort();
        assert_eq!(
            row_status(&state.database, "live-lag").unwrap().0,
            STATUS_LIVE,
            "the end never reached the observer"
        );
        assert!(
            tokio::time::timeout(
                Duration::from_millis(50),
                state.stream_report.wake.notified()
            )
            .await
            .is_ok(),
            "the lag wakes the sender"
        );

        let now = ended_at("2026-12-17T19:00:30Z");
        assert_eq!(
            recover_missed_ends(&state.database, now).unwrap(),
            vec![("live-lag".to_string(), Recovered::Queued)]
        );
        let queued = queued_reports(&state.database).unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].ended_at, ended_at("2026-12-17T19:00:00Z"));
        assert_eq!(
            queued[0].due_at,
            ended_at("2026-12-17T19:01:00Z"),
            "D6: a minute after the stream's own end"
        );
        assert_eq!(queued[0].platforms, vec![StreamPlatform::Youtube]);
        // Seen again: a second recovery, the late end itself.
        assert!(
            recover_missed_ends(&state.database, now)
                .unwrap()
                .is_empty()
        );
        assert!(
            !enqueue(
                &state.database,
                &EndedLive {
                    session_id: "live-lag".to_string(),
                    platforms: vec![StreamPlatform::Youtube],
                    seconds_live: 3_600,
                },
                "ada@example.com",
                now,
            )
            .unwrap()
        );
        assert_eq!(queued_reports(&state.database).unwrap().len(), 1);

        let (base, web) = fake_web(
            (200, json!({ "enabled": true })),
            (200, json!({ "status": "sent" })),
        )
        .await;
        let client = http_client().unwrap();
        let delivery = deliver(
            &state,
            &client,
            Some(&access(&base, "ada@example.com")),
            &queued[0],
            ended_at("2026-12-17T19:02:00Z"),
        )
        .await;
        assert_eq!(delivery, Delivery::Sent);
        let received = web.received.lock().unwrap().clone();
        let body = &received.last().unwrap().1;
        assert_eq!(body["endedAt"], "2026-12-17T19:00:00Z");
        assert_eq!(body["platforms"], json!(["youtube"]));
        assert_eq!(body["viewers"]["peak"], 42);
    }

    /// No report for a session that never went live, one too short, one a
    /// crash closed at the next launch, or one a cloud interval reports.
    #[tokio::test]
    async fn a_stream_that_never_went_live_or_does_not_count_is_never_sent() {
        let state = test_state();
        signed_in_as(&state, "ada@example.com").await;
        let observer = spawn_observer(&state);

        // Record only: never armed, never queued.
        start_session_row(&state.database, "rec", "record", "2026-12-17T18:00:00Z");
        send(&state, status("recording", "rec", json!({})));
        let_observer_run().await;
        assert_eq!(row_status(&state.database, "rec"), None);
        finish_session_row(&state.database, "rec", "2026-12-17T19:00:00Z", 3_600_000);
        send(
            &state,
            status("idle", "rec", json!({ "durationMs": 3_600_000 })),
        );

        // Live for two minutes: armed, then gone at the end (D5).
        start_session_row(&state.database, "short", "stream", "2026-12-17T20:00:00Z");
        send(
            &state,
            status(
                "streaming",
                "short",
                json!({ "startedAt": "2026-12-17T20:00:00Z" }),
            ),
        );
        let_observer_run().await;
        assert_eq!(row_status(&state.database, "short").unwrap().0, STATUS_LIVE);
        finish_session_row(&state.database, "short", "2026-12-17T20:02:00Z", 120_000);
        send(
            &state,
            status("idle", "short", json!({ "durationMs": 120_000 })),
        );
        let_observer_run().await;
        observer.abort();
        assert_eq!(row_status(&state.database, "short"), None);

        // Armed rows whose ends were missed: a crash closed one at the next
        // launch (no duration), one was short, one fed a cloud interval.
        let armed = |id: &str| {
            arm(
                &state.database,
                &LiveToArm {
                    session_id: id.to_string(),
                    platforms: vec![StreamPlatform::Twitch],
                },
                "ada@example.com",
                ended_at("2026-12-17T21:00:00Z"),
            )
            .unwrap()
        };
        start_session_row(&state.database, "crashed", "stream", "2026-12-17T21:00:00Z");
        assert!(armed("crashed"));
        state.database.reconcile_orphaned_sessions().unwrap();
        start_session_row(&state.database, "brief", "stream", "2026-12-17T21:00:00Z");
        assert!(armed("brief"));
        finish_session_row(&state.database, "brief", "2026-12-17T21:03:00Z", 180_000);
        start_session_row(
            &state.database,
            "cloud-fed",
            "stream",
            "2026-12-17T21:00:00Z",
        );
        assert!(armed("cloud-fed"));
        note_interval_session(&state.database, "sh_1", "iv_1", "cloud-fed").unwrap();
        finish_session_row(
            &state.database,
            "cloud-fed",
            "2026-12-17T22:00:00Z",
            3_600_000,
        );
        let mut outcomes =
            recover_missed_ends(&state.database, ended_at("2026-12-17T22:05:00Z")).unwrap();
        outcomes.sort();
        assert_eq!(
            outcomes,
            vec![
                ("brief".to_string(), Recovered::NotAReport),
                ("cloud-fed".to_string(), Recovered::NotAReport),
                ("crashed".to_string(), Recovered::Interrupted),
            ]
        );
        assert!(queued_reports(&state.database).unwrap().is_empty());
        assert_eq!(
            row_status(&state.database, "crashed").unwrap().0,
            STATUS_DROPPED
        );
        assert!(!any_armed(&state.database));
    }

    /// A send that fails is retried with the same report id (the web dedupes
    /// on it), and nothing on the desktop adds a second report meanwhile.
    #[tokio::test]
    async fn a_failed_send_retries_with_the_same_id_and_never_duplicates() {
        let state = test_state();
        start_session_row(&state.database, "live-r", "stream", "2026-12-17T18:00:00Z");
        let live = LiveToArm {
            session_id: "live-r".to_string(),
            platforms: vec![StreamPlatform::Kick],
        };
        assert!(arm(&state.database, &live, "ada@example.com", at(0)).unwrap());
        // Armed again with the same platforms: still one row.
        arm(&state.database, &live, "ada@example.com", at(1)).unwrap();
        finish_session_row(&state.database, "live-r", "2026-12-17T19:00:00Z", 3_600_000);
        let now = ended_at("2026-12-17T19:00:05Z");
        assert!(
            enqueue(
                &state.database,
                &EndedLive {
                    session_id: "live-r".to_string(),
                    platforms: Vec::new(),
                    seconds_live: 3_600,
                },
                "ada@example.com",
                now,
            )
            .unwrap()
        );
        let report = queued_reports(&state.database).unwrap().remove(0);
        assert_eq!(
            report.platforms,
            vec![StreamPlatform::Kick],
            "the armed platforms"
        );

        let (base, web) = fake_web((200, json!({ "enabled": true })), (503, json!({}))).await;
        let client = http_client().unwrap();
        let ada = access(&base, "ada@example.com");
        let first = deliver(&state, &client, Some(&ada), &report, now).await;
        assert!(matches!(first, Delivery::Retry(_)));
        settle(&state.database, &report, first, now);
        // A recovery and a late end while it waits: no second row.
        assert!(
            recover_missed_ends(&state.database, now)
                .unwrap()
                .is_empty()
        );
        assert!(
            !enqueue(
                &state.database,
                &EndedLive {
                    session_id: "live-r".to_string(),
                    platforms: Vec::new(),
                    seconds_live: 3_600,
                },
                "ada@example.com",
                now,
            )
            .unwrap()
        );
        let retry = queued_reports(&state.database).unwrap();
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].attempts, 1);
        assert_eq!(retry[0].report_id, report.report_id);

        *web.report.lock().unwrap() = (200, json!({ "status": "sent" }));
        let second = deliver(&state, &client, Some(&ada), &retry[0], now).await;
        assert_eq!(second, Delivery::Sent);
        settle(&state.database, &retry[0], second, now);
        assert!(queued_reports(&state.database).unwrap().is_empty());
        let received = web.received.lock().unwrap().clone();
        let ids: Vec<_> = received
            .iter()
            .filter(|(kind, _)| kind == "POST")
            .map(|(_, body)| body["reportId"].clone())
            .collect();
        assert_eq!(ids, vec![json!(report.report_id), json!(report.report_id)]);
    }

    /// A failed arm is not remembered: signed out at go-live, or the
    /// session's row not written yet, the next event arms it.
    #[tokio::test]
    async fn a_failed_arm_is_tried_again_on_the_next_event() {
        let mut tracker = LiveTracker::default();
        tracker.observe(&status("streaming", "s1", json!({})), at(0));
        let live = tracker.to_arm().unwrap();
        assert_eq!(
            tracker.to_arm(),
            Some(live.clone()),
            "not armed until written"
        );
        tracker.armed(&live);
        assert_eq!(tracker.to_arm(), None);
        tracker.observe(&targets("s1", &[StreamPlatform::Kick]), at(1));
        assert_eq!(
            tracker.to_arm().unwrap().platforms,
            vec![StreamPlatform::Kick],
            "the platforms grew"
        );

        let state = test_state();
        *state.account_session.lock().await = Some(crate::account::signed_out_account());
        let observer = spawn_observer(&state);
        // Live before the session's row exists and while signed out.
        send(
            &state,
            status(
                "streaming",
                "live-late",
                json!({ "startedAt": "2026-12-17T18:00:00Z" }),
            ),
        );
        let_observer_run().await;
        assert_eq!(row_status(&state.database, "live-late"), None);
        // Signed in, but the row is still missing: the write fails.
        signed_in_as(&state, "ada@example.com").await;
        send(&state, targets("live-late", &[StreamPlatform::Youtube]));
        let_observer_run().await;
        assert_eq!(row_status(&state.database, "live-late"), None);
        // The row is there now: the next event arms it.
        start_session_row(
            &state.database,
            "live-late",
            "stream",
            "2026-12-17T18:00:00Z",
        );
        send(&state, status("streaming", "live-late", json!({})));
        let_observer_run().await;
        observer.abort();
        assert_eq!(
            row_status(&state.database, "live-late").unwrap().0,
            STATUS_LIVE
        );
        assert_eq!(
            saved_platforms(&state.database, "live-late"),
            vec![StreamPlatform::Youtube]
        );
    }

    /// The arm is tried on every event, chat included: a database that keeps
    /// failing is logged once per session, and still tried.
    #[test]
    fn an_arm_that_keeps_failing_is_logged_once_per_session() {
        let database = Database::open_in_memory_for_tests();
        let mut tracker = LiveTracker::default();
        let logged_over_events = |tracker: &mut LiveTracker, events: usize| {
            (0..events)
                .filter_map(|second| {
                    let live = tracker.to_arm()?;
                    arm_tracked(
                        &database,
                        tracker,
                        &live,
                        "ada@example.com",
                        at(second as i64),
                    )
                })
                .count()
        };
        // No session row yet, so every write fails.
        tracker.observe(&status("streaming", "s1", json!({})), at(0));
        assert_eq!(logged_over_events(&mut tracker, 50), 1);
        // Its platforms growing is the same session.
        tracker.observe(&targets("s1", &[StreamPlatform::Kick]), at(60));
        assert_eq!(logged_over_events(&mut tracker, 50), 0);
        assert!(tracker.to_arm().is_some(), "still tried");
        // The next session says so again.
        tracker.observe(&status("streaming", "s2", json!({})), at(120));
        assert_eq!(logged_over_events(&mut tracker, 50), 1);
        // Once the write works, the session is armed.
        start_session_row(&database, "s2", "stream", "2026-11-14T18:00:00Z");
        assert_eq!(logged_over_events(&mut tracker, 1), 0);
        assert_eq!(tracker.to_arm(), None);
        assert_eq!(row_status(&database, "s2").unwrap().0, STATUS_LIVE);
    }

    /// A session whose start time can't be read is never a report, and its
    /// row is not left armed (the sender would look every two minutes).
    #[test]
    fn an_unreadable_session_is_disarmed_not_left_armed() {
        let database = Database::open_in_memory_for_tests();
        start_session_row(&database, "garbled", "stream", "not a time");
        assert!(
            arm(
                &database,
                &LiveToArm {
                    session_id: "garbled".to_string(),
                    platforms: vec![StreamPlatform::Twitch],
                },
                "ada@example.com",
                at(0),
            )
            .unwrap()
        );
        assert!(any_armed(&database));
        assert_eq!(
            recover_missed_ends(&database, at(60)).unwrap(),
            vec![("garbled".to_string(), Recovered::NotAReport)]
        );
        assert_eq!(row_status(&database, "garbled"), None);
        assert!(!any_armed(&database));
    }

    // -----------------------------------------------------------------------
    // Closing the app inside the minute (21 Dec 2026)
    // -----------------------------------------------------------------------

    /// Tonight's shape: a cloud interval that ended seconds ago, queued and
    /// not due yet.
    fn just_ended_interval(state: &AppState) -> String {
        let session = crate::cloud_output_session::OutputSession {
            show_id: "sh_quit".to_string(),
            interval_id: "iv_quit".to_string(),
            kind: Some("solo".to_string()),
            live_since: Utc::now() - TimeDelta::minutes(77),
            platforms: vec![StreamPlatform::Youtube],
            local_session_id: None,
        };
        let now = Utc::now();
        assert!(enqueue_interval(&state.database, &session, now, "ada@example.com", now).unwrap());
        crate::cloud_output_session::report_id(&session)
    }

    fn posts(web: &FakeWeb) -> Vec<serde_json::Value> {
        web.received
            .lock()
            .unwrap()
            .iter()
            .filter(|(kind, _)| kind == "POST")
            .map(|(_, body)| body["reportId"].clone())
            .collect()
    }

    #[tokio::test]
    async fn quitting_inside_the_minute_sends_the_report_once() {
        let state = test_state();
        let report_id = just_ended_interval(&state);
        let (base, web) = fake_web(
            (200, json!({ "enabled": true })),
            (200, json!({ "status": "sent" })),
        )
        .await;
        *state.stream_report.test_web.lock().unwrap() = Some(access(&base, "ada@example.com"));
        // The sender alone leaves it: it is not due for a minute.
        let client = http_client().unwrap();
        assert!(send_due(&state, &client).await.is_some());
        assert!(posts(&web).is_empty());

        // The backend's own teardown, as a quit runs it.
        crate::tear_down_after_finalization(&state, async {}).await;
        assert_eq!(posts(&web), vec![json!(report_id)]);
        assert!(queued_reports(&state.database).unwrap().is_empty());

        // Nothing waits any more: a second quit or the next launch sends none.
        let asked = web.received.lock().unwrap().len();
        crate::tear_down_after_finalization(&state, async {}).await;
        send_due(&state, &client).await;
        assert_eq!(web.received.lock().unwrap().len(), asked);
    }

    /// A quit that stops the stream itself: the observer may never see the
    /// end, but the session's row has it.
    #[tokio::test]
    async fn quitting_while_live_sends_the_report_of_the_stream_it_ended() {
        let state = test_state();
        let now = Utc::now();
        let started = stamp(now - TimeDelta::minutes(20));
        start_session_row(&state.database, "live-q", "stream", &started);
        let live = LiveToArm {
            session_id: "live-q".to_string(),
            platforms: vec![StreamPlatform::Kick],
        };
        assert!(arm(&state.database, &live, "ada@example.com", now).unwrap());
        finish_session_row(&state.database, "live-q", &stamp(now), 1_200_000);
        let (base, web) = fake_web(
            (200, json!({ "enabled": true })),
            (200, json!({ "status": "sent" })),
        )
        .await;
        *state.stream_report.test_web.lock().unwrap() = Some(access(&base, "ada@example.com"));
        send_before_quit(&state).await;
        assert_eq!(posts(&web).len(), 1);
        assert_eq!(
            row_status(&state.database, "live-q").unwrap().0,
            STATUS_SENT
        );
    }

    /// Offline, or a videorc.com that never answers: the quit goes on inside
    /// its budget and the row is untouched, so the next launch sends it.
    #[tokio::test]
    async fn a_quit_that_cannot_send_is_bounded_and_keeps_the_report() {
        assert!(QUIT_SEND_BUDGET < crate::PROCESS_SHUTDOWN_CLEANUP_GRACE);
        let state = test_state();
        let report_id = just_ended_interval(&state);
        let before = queued_reports(&state.database).unwrap();
        // Accepts the connection and says nothing.
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hung = format!("http://{}", silent.local_addr().unwrap());
        // Nothing listens there: refused at once, as offline.
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let offline = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        for base in [hung, offline] {
            *state.stream_report.test_web.lock().unwrap() = Some(access(&base, "ada@example.com"));
            let started = std::time::Instant::now();
            send_waiting(&state, Duration::from_millis(300)).await;
            assert!(started.elapsed() < Duration::from_secs(3), "{base}");
            assert_eq!(queued_reports(&state.database).unwrap(), before, "{base}");
        }
        assert_eq!(before[0].report_id, report_id);
        assert_eq!(before[0].attempts, 0);
    }

    /// The quit ran out of time after the web had the report: the next launch
    /// asks again with the same id, which the web answers `already-sent`.
    #[tokio::test]
    async fn a_send_cut_off_by_the_quit_repeats_its_id_not_the_email() {
        let state = test_state();
        let report_id = just_ended_interval(&state);
        let received = Arc::new(StdMutex::new(Vec::<serde_json::Value>::new()));
        let sink = received.clone();
        let app = Router::new()
            .route(
                PREFERENCE_PATH,
                get(|| async { Json(json!({ "enabled": true })) }),
            )
            .route(
                REPORT_PATH,
                post(move |Json(body): Json<serde_json::Value>| {
                    let sink = sink.clone();
                    async move {
                        let first = {
                            let mut sink = sink.lock().unwrap();
                            sink.push(body["reportId"].clone());
                            sink.len() == 1
                        };
                        if first {
                            std::future::pending::<()>().await;
                        }
                        Json(json!({ "status": "already-sent" }))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        *state.stream_report.test_web.lock().unwrap() = Some(access(&base, "ada@example.com"));

        send_waiting(&state, Duration::from_secs(1)).await;
        assert_eq!(queued_reports(&state.database).unwrap().len(), 1, "kept");
        send_waiting(&state, Duration::from_secs(5)).await;
        assert!(queued_reports(&state.database).unwrap().is_empty());
        assert_eq!(
            *received.lock().unwrap(),
            vec![json!(report_id), json!(report_id)]
        );
    }

    /// The server ending the session keeps the report for the same account;
    /// a sign-out, or anyone else signing in, still drops it.
    #[tokio::test]
    async fn an_expired_session_keeps_the_report_and_a_sign_out_drops_it() {
        let changed = |reason: &str| ServerEvent {
            event: "account.changed".to_string(),
            payload: json!({ "account": crate::account::signed_out_account(), "reason": reason }),
        };
        let state = test_state();
        let observer = spawn_observer(&state);
        *state.account_session.lock().await = Some(crate::account::signed_out_account());
        just_ended_interval(&state);
        send(&state, changed("session-expired"));
        let_observer_run().await;
        assert_eq!(queued_reports(&state.database).unwrap().len(), 1);
        signed_in_as(&state, "ada@example.com").await;
        send(&state, changed("signed-in"));
        let_observer_run().await;
        assert_eq!(queued_reports(&state.database).unwrap().len(), 1);
        *state.account_session.lock().await = Some(crate::account::signed_out_account());
        send(&state, changed("signed-out"));
        let_observer_run().await;
        assert!(queued_reports(&state.database).unwrap().is_empty());
        observer.abort();
    }

    /// Signing out and quitting at once: no observer runs here, as when the
    /// quit beats it to `account.changed`. The row must be gone already.
    #[tokio::test]
    async fn signing_out_right_before_a_quit_leaves_no_report_behind() {
        crate::secrets::scope_memory_secret_store_for_tests();
        let state = test_state();
        signed_in_as(&state, "ada@example.com").await;
        just_ended_interval(&state);
        let command = json!({ "id": "1", "method": "account.sign_out", "params": {} });
        let response = crate::handle_text_message(&state, &command.to_string()).await;
        assert!(response.ok, "{response:?}");
        assert!(queued_reports(&state.database).unwrap().is_empty());
        crate::tear_down_after_finalization(&state, async {}).await;
        assert!(queued_reports(&state.database).unwrap().is_empty());
    }
}
