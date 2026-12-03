//! S3.5d: Destinations → Upcoming and the Schedule dialog as data
//! (`components/scheduled-streams.tsx`, `schedule-stream-dialog.tsx`,
//! `lib/scheduled-streams.ts`, `lib/schedule-time.ts`).
//!
//! The backend owns every saved stream (`scheduledStreams.list`,
//! `scheduledStreams.changed`) and every change to one (an action returns an
//! operation the Studio follows to its end); nothing is created on a
//! platform unless the streamer schedules it.
//!
//! Times read as Electron's ICU writes them under en-US (`Intl` with the
//! system's locale there; the core has none of its own yet).

use std::sync::LazyLock;

use chrono::{DateTime, Datelike, FixedOffset, NaiveDateTime, Offset, Timelike, Utc};
use jiff::tz::{AmbiguousOffset, TimeZone as Zone, TimeZoneDatabase};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::scheduled_copy as copy;

/// `ScheduledEventMetadata` (what the dialog edits and the event requested).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Requested {
    pub title: String,
    pub description: String,
    pub privacy: String,
    pub made_for_kids: bool,
    pub local_start: String,
    pub time_zone: String,
    pub offset_choice: Option<String>,
    pub thumbnail_asset_id: Option<String>,
    pub planned_end_local: Option<String>,
    pub available_for_replay: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct EventError {
    pub code: Option<String>,
    pub message: String,
}

/// One saved time that the platform has wrong (`times.repair`): a start or
/// an end sent with older time zone rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TimeRepair {
    /// `"start"` or `"end"`.
    pub part: String,
    pub platform_utc: String,
    /// What the typed wall time is today; `None` when it no longer exists.
    pub corrected_utc: Option<String>,
}

/// `ScheduledStreamEvent.times` (the part Upcoming reads).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct EventTimes {
    pub repair: Option<TimeRepair>,
}

/// `ScheduledStreamEvent` (the fields Upcoming reads).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Event {
    pub id: String,
    pub provider: Option<String>,
    pub revision: Value,
    pub schema_version: u32,
    pub lifecycle: String,
    pub operation_state: Option<String>,
    pub create_uncertain: bool,
    pub preparation: Option<Value>,
    pub provider_event_id: Option<String>,
    pub account_id: Option<String>,
    pub account_label: String,
    pub start_utc: String,
    pub requested: Requested,
    pub watch_url: Option<String>,
    pub thumbnail_state: Option<String>,
    pub error: Option<EventError>,
    pub last_synced_at: Option<String>,
    pub times: Option<EventTimes>,
}

impl Event {
    pub fn provider(&self) -> &str {
        self.provider.as_deref().unwrap_or("youtube")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Account {
    pub account_id: String,
    pub account_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ProviderCapability {
    pub provider: String,
    pub available: bool,
    pub reason: Option<String>,
    pub accounts: Vec<Account>,
}

/// `ScheduledStreamCapabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Capabilities {
    pub available: bool,
    pub reason: Option<String>,
    pub accounts: Vec<Account>,
    pub providers: Vec<ProviderCapability>,
}

impl Capabilities {
    /// The provider's capability (`providerCapability`), or the whole one's.
    pub fn provider(&self, provider: &str) -> ProviderCapability {
        self.providers
            .iter()
            .find(|p| p.provider == provider)
            .cloned()
            .unwrap_or_else(|| ProviderCapability {
                provider: provider.to_string(),
                available: self.available,
                reason: self.reason.clone(),
                accounts: self.accounts.clone(),
            })
    }
}

/// `scheduledProviderLabel`.
pub fn provider_label(provider: &str) -> &'static str {
    if provider == "x" { "X" } else { "YouTube" }
}

/// `scheduledProviderNoun`.
pub fn provider_noun(provider: &str) -> &'static str {
    if provider == "x" {
        "broadcast"
    } else {
        "event"
    }
}

/// `scheduledProviderSite`.
pub fn provider_site(provider: &str) -> &'static str {
    if provider == "x" {
        "X"
    } else {
        "YouTube Studio"
    }
}

/// `ScheduledProviderSection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub provider: String,
    pub available: bool,
    pub reason: Option<String>,
    pub events: Vec<Event>,
}

/// `scheduledProviderSections`: YouTube, then X, each kept even when empty;
/// Past holds the ended and canceled ones.
pub fn sections(
    events: &[Event],
    capabilities: Option<&Capabilities>,
    history: bool,
) -> Vec<Section> {
    ["youtube", "x"]
        .iter()
        .map(|provider| {
            let capability =
                capabilities.and_then(|c| c.providers.iter().find(|p| p.provider == *provider));
            Section {
                provider: provider.to_string(),
                available: capability
                    .map(|c| c.available)
                    .or(capabilities.map(|c| c.available))
                    .unwrap_or(false),
                reason: match capability {
                    Some(c) => c.reason.clone(),
                    None => capabilities.and_then(|c| c.reason.clone()),
                },
                events: events
                    .iter()
                    .filter(|e| {
                        e.provider() == *provider
                            && matches!(e.lifecycle.as_str(), "completed" | "canceled") == history
                    })
                    .cloned()
                    .collect(),
            }
        })
        .collect()
}

/// `ScheduledLifecycleChip`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chip {
    Tag(String),
    Live(String),
    /// Words and a tone (`good`, `warn`, `neutral`).
    Status(String, &'static str),
}

/// `scheduledLifecycleChip`.
pub fn lifecycle_chip(event: &Event) -> Chip {
    if event.create_uncertain || event.operation_state.as_deref() == Some("needs-reconciliation") {
        return Chip::Status(copy::NEEDS_REVIEW.into(), "warn");
    }
    match event.lifecycle.as_str() {
        "draft" => Chip::Tag(copy::DRAFT.into()),
        "scheduled" => Chip::Status(copy::SCHEDULED.into(), "good"),
        "preparing" => Chip::Status(copy::PREPARING.into(), "neutral"),
        "live" => Chip::Live(copy::ON_AIR.into()),
        "completed" => Chip::Status(copy::ENDED.into(), "neutral"),
        "canceled" => Chip::Status(copy::CANCELED.into(), "neutral"),
        "missing" => Chip::Status(copy::deleted_on(provider_label(event.provider())), "warn"),
        _ => Chip::Status(copy::NEEDS_REVIEW.into(), "warn"),
    }
}

/// `scheduledPrivacyLabel`: X broadcasts carry none.
pub fn privacy_label(event: &Event) -> Option<&'static str> {
    if event.provider() == "x" {
        return None;
    }
    Some(match event.requested.privacy.as_str() {
        "public" => copy::PUBLIC,
        "unlisted" => copy::UNLISTED,
        _ => copy::PRIVATE,
    })
}

/// `eventCanEdit`.
pub fn can_edit(event: &Event) -> bool {
    event.schema_version == 1
        && event.preparation.is_none()
        && event.operation_state.as_deref() != Some("pending")
        && matches!(event.lifecycle.as_str(), "draft" | "scheduled" | "unknown")
}

/// `formatLocal(at, LOCAL_DATE_TIME)`: what `Date#toLocaleString()` showed in
/// en-US ("12/15/2026, 10:00:00 AM"), in this computer's zone; the given
/// text when it is not a time.
pub fn local_date_time(at: &str) -> String {
    match DateTime::parse_from_rfc3339(at) {
        Ok(time) => time
            .with_timezone(&chrono::Local)
            .format("%-m/%-d/%Y, %-I:%M:%S %p")
            .to_string(),
        Err(_) => at.to_string(),
    }
}

/// Use for Go Live's lock (`isSessionActive`, use-studio.tsx): a recording or
/// livestream runs, starts or stops, or a Show's room is open. The Clips ring
/// alone, a replay-only session, is no session.
pub fn use_for_go_live_locked(session: &crate::studio::SessionView, show_open: bool) -> bool {
    super::setup::session_locks_setup(session) || show_open
}

/// What a start repair offers (`ScheduledStartRepairView`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairAction {
    /// "Fix time": send the saved metadata again, the backend resolves it.
    Fix,
    /// "Edit…": the typed time no longer exists, so the person picks one.
    Edit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartRepair {
    pub line: String,
    pub action: RepairAction,
}

fn can_be_repaired(event: &Event) -> bool {
    event.preparation.is_none()
        && !event.create_uncertain
        && event.operation_state.as_deref() != Some("needs-reconciliation")
        && matches!(event.lifecycle.as_str(), "draft" | "scheduled")
}

fn off_by(milliseconds: i64) -> String {
    let minutes = (milliseconds as f64 / 60_000.0).round() as i64;
    if minutes == 60 {
        "an hour".to_string()
    } else if minutes % 60 == 0 {
        format!("{} hours", minutes / 60)
    } else {
        format!("{minutes} minutes")
    }
}

/// `scheduledStartRepair`: a YouTube or X time sent with older time zone
/// rules, and its one-click fix. `None` when the times are right, the event
/// is not on the platform yet, or it is busy or over.
pub fn start_repair(event: &Event) -> Option<StartRepair> {
    let repair = event.times.as_ref()?.repair.as_ref()?;
    event.provider_event_id.as_ref()?;
    if !can_be_repaired(event) {
        return None;
    }
    let platform = provider_label(event.provider());
    let which = if repair.part == "end" {
        "End time"
    } else {
        "Time"
    };
    let Some(corrected) = repair.corrected_utc.as_deref() else {
        let typed = if repair.part == "end" {
            event
                .requested
                .planned_end_local
                .clone()
                .unwrap_or_default()
        } else {
            event.requested.local_start.clone()
        };
        return Some(StartRepair {
            line: format!(
                "{which} is off on {platform}, and {} no longer exists there",
                typed.replace('T', " ")
            ),
            action: RepairAction::Edit,
        });
    };
    let at = |text: &str| {
        DateTime::parse_from_rfc3339(text)
            .ok()
            .map(|t| t.timestamp_millis())
    };
    let off = (at(&repair.platform_utc)? - at(corrected)?).abs();
    Some(StartRepair {
        line: format!("{which} is {} off on {platform}", off_by(off)),
        action: RepairAction::Fix,
    })
}

/// "Fix time": the saved metadata sent again unchanged through the scheduled
/// update; the backend resolves the typed wall time with today's rules.
pub fn start_repair_params(event: &Event) -> Value {
    json!({
        "eventId": event.id,
        "expectedRevision": event.revision,
        "accountId": event.account_id,
        "metadata": event.requested,
    })
}

/// The row offers Recover.
pub fn needs_recovery(event: &Event) -> bool {
    event.create_uncertain
        || event.preparation.is_some()
        || event.operation_state.as_deref() == Some("needs-reconciliation")
}

// --- Times (`lib/schedule-time.ts`) --------------------------------------

/// The IANA data bundled into the binary, as the backend's `tzdb.rs` reads
/// it: the OS copy and chrono-tz can lag the law by years (tz 2026e moved
/// Vancouver, Edmonton, Winnipeg, Casablanca and Havana).
static BUNDLED: LazyLock<TimeZoneDatabase> = LazyLock::new(TimeZoneDatabase::bundled);

fn zone(name: &str) -> Option<Zone> {
    BUNDLED.get(name).ok()
}

/// The zone an event's wall times are read in: its IANA name with the
/// bundled rules (the OS's own can lag the law), or UTC for a name they don't
/// know, as [`system_time_zone`] sends then. The time a wall clock shows and
/// the zone sent with it always describe the same instant.
fn event_zone(time_zone: &str) -> Zone {
    zone(time_zone).unwrap_or(Zone::UTC)
}

/// `systemTimeZone`: the IANA name a new event's times are in (issue 2663):
/// the zone [`fresh_metadata`] reads its wall clock from, so the time the
/// dialog shows and the zone it sends agree. "UTC" when the system names no
/// zone the bundled rules know.
pub fn system_time_zone() -> String {
    Zone::try_system()
        .ok()
        .and_then(|system| system.iana_name().map(str::to_string))
        .filter(|name| zone(name).is_some())
        .unwrap_or_else(|| "UTC".into())
}

/// All bundled IANA time zones, `"UTC"` first, paired with their formatted
/// `"City (GMT+2)"` label at `at` (mirrors Electron's `TimeZoneList`).
pub fn all_time_zones(at: DateTime<Utc>) -> Vec<(String, String)> {
    let mut ids: Vec<String> = BUNDLED
        .available()
        .map(|name| name.as_str().to_string())
        .filter(|name| name != "UTC" && !name.starts_with("Etc/"))
        .collect();
    ids.sort();
    let mut out = Vec::with_capacity(ids.len() + 1);
    out.push(("UTC".to_string(), "UTC".to_string()));
    for id in ids {
        let label = time_zone_label(&id, at);
        out.push((id, label));
    }
    out
}

/// Case-insensitive filter over [`all_time_zones`], matching the label or the
/// IANA id with underscores replaced by spaces (`TimeZoneList` keywords).
pub fn filter_time_zones(zones: &[(String, String)], query: &str) -> Vec<(String, String)> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return zones.to_vec();
    }
    zones
        .iter()
        .filter(|(id, label)| {
            label.to_lowercase().contains(&needle)
                || id.to_lowercase().contains(&needle)
                || id.replace('_', " ").to_lowercase().contains(&needle)
        })
        .cloned()
        .collect()
}

/// `ScheduledTimeResolution`: backend `scheduledStreams.resolveTime` response
/// and local bundled-tzdb preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TimeResolution {
    pub start_utc: Option<String>,
    pub start_offset_minutes: Option<i32>,
    pub repeated_hour_offsets: Option<[i32; 2]>,
}

/// Resolves a `YYYY-MM-DDTHH:MM` wall time in `time_zone` against the bundled
/// IANA rules so the Schedule dialog shows an instant summary/DST state before
/// the debounced backend `scheduledStreams.resolveTime` RPC answers.
pub fn resolve_local_time_preview(
    local_start: &str,
    time_zone: &str,
    offset_choice: Option<&str>,
) -> Result<TimeResolution, String> {
    let wall = parse_local(local_start).ok_or_else(|| copy::INVALID_DATE_TIME.to_string())?;
    let Some(tz) = zone(time_zone) else {
        return Err(format!("Unknown time zone: {time_zone}"));
    };
    let offsets = local_time_offsets(local_start, time_zone);
    match offsets.as_slice() {
        [] => Err(copy::TIME_DOES_NOT_EXIST.to_string()),
        [only] => {
            let utc = wall.and_utc() - chrono::Duration::minutes(i64::from(*only));
            let _ = tz;
            Ok(TimeResolution {
                start_utc: Some(utc.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
                start_offset_minutes: Some(*only),
                repeated_hour_offsets: None,
            })
        }
        [earlier, later] => {
            let picked = match offset_choice {
                Some("earlier") => Some(*earlier),
                Some("later") => Some(*later),
                _ => None,
            };
            Ok(TimeResolution {
                start_utc: picked.map(|offset| {
                    let utc = wall.and_utc() - chrono::Duration::minutes(i64::from(offset));
                    utc.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                }),
                start_offset_minutes: picked,
                repeated_hour_offsets: Some([*earlier, *later]),
            })
        }
        _ => Err(copy::INVALID_DATE_TIME.to_string()),
    }
}

/// `ScheduleStreamDialog.submit`'s values: the dialog's metadata as the
/// backend's `EventMetadata` reads it. X is never made for kids and always
/// has a planned end after its start; YouTube carries neither a planned end
/// nor a replay switch.
pub fn submission_metadata(provider: &str, requested: &Requested) -> Value {
    let mut values = requested.clone();
    if provider == "x" {
        values.made_for_kids = false;
        let end_after_start = values
            .planned_end_local
            .as_deref()
            .is_some_and(|end| !end.is_empty() && end > values.local_start.as_str());
        if !end_after_start {
            values.planned_end_local =
                Some(default_planned_end(&values.local_start, &values.time_zone));
        }
        values.available_for_replay = Some(values.available_for_replay.unwrap_or(true));
    } else {
        values.planned_end_local = None;
        values.available_for_replay = None;
    }
    serde_json::to_value(values).unwrap_or(Value::Null)
}

/// The Schedule dialog's save (`state.mutate(published ? 'update' :
/// 'saveDraft', ...)`): its action and params. A draft is new only at revision
/// 0, so only then does it name its provider.
pub fn save_params(
    provider: &str,
    account_id: &str,
    event_id: &str,
    expected_revision: u64,
    published: bool,
    metadata: Value,
) -> (&'static str, Value) {
    let mut params = json!({
        "eventId": event_id,
        "expectedRevision": expected_revision,
        "accountId": account_id,
        "metadata": metadata,
    });
    if !published && expected_revision == 0 {
        params["provider"] = json!(provider);
    }
    (if published { "update" } else { "saveDraft" }, params)
}

/// Where a wall time falls in a zone, in seconds east of UTC.
enum WallOffsets {
    Once(i32),
    /// The clocks go back over it: the offsets before and after.
    Twice(i32, i32),
    /// The clocks jump over it.
    Never,
}

/// A zone that turns wall times into instants and back (a bundled IANA zone).
trait WallZone {
    fn offset_at(&self, at: DateTime<Utc>) -> i32;
    fn wall_offsets(&self, wall: NaiveDateTime) -> WallOffsets;
}

impl WallZone for Zone {
    fn offset_at(&self, at: DateTime<Utc>) -> i32 {
        jiff::Timestamp::from_second(at.timestamp()).map_or(0, |ts| self.to_offset(ts).seconds())
    }

    fn wall_offsets(&self, wall: NaiveDateTime) -> WallOffsets {
        let Some(civil) = civil_time(wall) else {
            return WallOffsets::Never;
        };
        match self.to_ambiguous_timestamp(civil).offset() {
            AmbiguousOffset::Unambiguous { offset } => WallOffsets::Once(offset.seconds()),
            AmbiguousOffset::Fold { before, after } => {
                WallOffsets::Twice(before.seconds(), after.seconds())
            }
            AmbiguousOffset::Gap { .. } => WallOffsets::Never,
        }
    }
}

fn civil_time(wall: NaiveDateTime) -> Option<jiff::civil::DateTime> {
    jiff::civil::DateTime::new(
        i16::try_from(wall.year()).ok()?,
        i8::try_from(wall.month()).ok()?,
        i8::try_from(wall.day()).ok()?,
        i8::try_from(wall.hour()).ok()?,
        i8::try_from(wall.minute()).ok()?,
        0,
        0,
    )
    .ok()
}

/// The instant as it reads in the zone.
fn in_zone(at: DateTime<Utc>, zone: &Zone) -> DateTime<FixedOffset> {
    let offset = FixedOffset::east_opt(zone.offset_at(at)).unwrap_or_else(|| Utc.fix());
    at.with_timezone(&offset)
}

/// `zoneOffsetMinutes`: the zone's UTC offset at an instant, in minutes.
pub fn zone_offset_minutes(at: DateTime<Utc>, time_zone: &str) -> Option<i32> {
    Some(zone(time_zone)?.offset_at(at) / 60)
}

/// `formatGmtOffset`: "GMT+2", "GMT-5:30", "GMT".
pub fn format_gmt_offset(minutes: i32) -> String {
    if minutes == 0 {
        return "GMT".into();
    }
    let sign = if minutes > 0 { '+' } else { '-' };
    let hours = minutes.abs() / 60;
    let rest = minutes.abs() % 60;
    if rest == 0 {
        format!("GMT{sign}{hours}")
    } else {
        format!("GMT{sign}{hours}:{rest:02}")
    }
}

/// `timeZoneLabel`: "Madrid (GMT+2)", "UTC".
pub fn time_zone_label(time_zone: &str, at: DateTime<Utc>) -> String {
    if time_zone == "UTC" {
        return "UTC".into();
    }
    let city = time_zone
        .rsplit('/')
        .next()
        .unwrap_or(time_zone)
        .replace('_', " ");
    match zone_offset_minutes(at, time_zone) {
        Some(offset) => format!("{city} ({})", format_gmt_offset(offset)),
        None => city,
    }
}

fn parse_local(local: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(local, "%Y-%m-%dT%H:%M").ok()
}

/// `localTimeOffsets`: every offset at which the wall time happens in the
/// zone, earlier first (two when the clocks go back over it).
pub fn local_time_offsets(local_start: &str, time_zone: &str) -> Vec<i32> {
    let (Some(wall), Some(tz)) = (parse_local(local_start), zone(time_zone)) else {
        return Vec::new();
    };
    match tz.wall_offsets(wall) {
        WallOffsets::Once(offset) => vec![offset / 60],
        WallOffsets::Twice(a, b) => {
            let mut offsets = vec![a / 60, b / 60];
            offsets.sort_by(|x, y| y.cmp(x));
            offsets
        }
        WallOffsets::Never => Vec::new(),
    }
}

/// `resolveLocalTimeMs`: the instant a `datetime-local` value is in the zone,
/// as the backend resolves it. `None` when the clocks jump over it, or when it
/// happens twice and no `"earlier"` or `"later"` choice was made.
pub fn resolve_local_time(
    local_time: &str,
    time_zone: &str,
    choice: Option<&str>,
) -> Option<DateTime<Utc>> {
    let wall = parse_local(local_time)?;
    let offsets = local_time_offsets(local_time, time_zone);
    // The larger offset is the earlier instant.
    let offset = match (offsets.as_slice(), choice) {
        ([only], _) => *only,
        ([earlier, _], Some("earlier")) => *earlier,
        ([_, later], Some("later")) => *later,
        _ => return None,
    };
    Some(wall.and_utc() - chrono::Duration::minutes(i64::from(offset)))
}

/// A wall time in `zone` as JavaScript's `new Date(local)` reads it: the
/// earlier instant when the clocks go back over it, and, when they jump over
/// it, the offset in force before the jump (so 02:30 becomes 03:30).
fn local_instant<Z: WallZone>(wall: NaiveDateTime, zone: &Z) -> DateTime<Utc> {
    // The larger offset is the earlier instant.
    let offset = match zone.wall_offsets(wall) {
        WallOffsets::Once(offset) => offset,
        WallOffsets::Twice(a, b) => a.max(b),
        WallOffsets::Never => match zone.wall_offsets(wall - chrono::Duration::hours(3)) {
            WallOffsets::Once(offset) => offset,
            WallOffsets::Twice(a, b) => a.max(b),
            WallOffsets::Never => 0,
        },
    };
    wall.and_utc() - chrono::Duration::seconds(i64::from(offset))
}

fn wall_time<Z: WallZone>(at: DateTime<Utc>, zone: &Z) -> String {
    (at.naive_utc() + chrono::Duration::seconds(i64::from(zone.offset_at(at))))
        .format("%Y-%m-%dT%H:%M")
        .to_string()
}

/// `defaultPlannedEnd`: two hours of real time after the start, both read as
/// wall clocks in the event's zone.
pub fn default_planned_end(local_start: &str, time_zone: &str) -> String {
    default_planned_end_in(local_start, &event_zone(time_zone))
}

fn default_planned_end_in<Z: WallZone>(local_start: &str, zone: &Z) -> String {
    let Some(start) = parse_local(local_start) else {
        return String::new();
    };
    wall_time(
        local_instant(start, zone) + chrono::Duration::hours(2),
        zone,
    )
}

/// `timeZoneName: 'short'` under en-US: "EST" where the zone has a US name,
/// else "GMT+1".
fn zone_name(at: &DateTime<FixedOffset>, time_zone: &str) -> String {
    let offset = at.offset().local_minus_utc() / 60;
    super::time_zones::en_us_short_name(time_zone, offset)
        .map_or_else(|| format_gmt_offset(offset), str::to_string)
}

/// `formatScheduledStart`: "Sat, Oct 12, 9:00 PM GMT+2", the year only when
/// it isn't this one.
pub fn format_scheduled_start(start_utc: &str, time_zone: &str, now: DateTime<Utc>) -> String {
    let (Ok(start), Some(tz)) = (DateTime::parse_from_rfc3339(start_utc), zone(time_zone)) else {
        return String::new();
    };
    let local = in_zone(start.with_timezone(&Utc), &tz);
    let now_local = in_zone(now, &tz);
    let offset = zone_name(&local, time_zone);
    let same_year = local.year() == now_local.year();
    let date = if same_year {
        local.format("%a, %b %-d").to_string()
    } else {
        local.format("%a, %b %-d, %Y").to_string()
    };
    format!("{date}, {} {offset}", local.format("%-I:%M %p"))
}

/// `scheduledWhenLabel`: when the stream airs, in its own zone ("Mon, Jan 1,
/// 2035, 12:00 PM GMT+1"). An X broadcast shows its planned end as a range
/// ("12:00 – 2:00 PM GMT+1"): the end is a wall time in the start's zone,
/// resolved on its own (#1479), so a DST change between them shows the real
/// end. ICU's range drops the hour's leading zero, says the shared date and
/// AM/PM once, names the end's zone, and puts thin spaces around the dash.
pub fn when_label(event: &Event) -> String {
    let requested = &event.requested;
    let (Ok(start), Some(tz)) = (
        DateTime::parse_from_rfc3339(&event.start_utc),
        zone(&requested.time_zone),
    ) else {
        return requested.local_start.replace('T', " ");
    };
    let start = start.with_timezone(&Utc);
    let local = in_zone(start, &tz);
    let end = (event.provider() == "x")
        .then_some(requested.planned_end_local.as_deref())
        .flatten()
        .filter(|end| !end.is_empty())
        .and_then(|end| {
            resolve_local_time(
                end,
                &requested.time_zone,
                requested.offset_choice.as_deref(),
            )
        })
        .filter(|end| *end > start);
    let date = |at: &DateTime<FixedOffset>| at.format("%a, %b %-d, %Y").to_string();
    let name = |at: &DateTime<FixedOffset>| zone_name(at, &requested.time_zone);
    let Some(end) = end else {
        return format!(
            "{}, {} {}",
            date(&local),
            local.format("%I:%M %p"),
            name(&local)
        );
    };
    let end = in_zone(end, &tz);
    if local.date_naive() != end.date_naive() {
        return format!(
            "{}, {} {}\u{2009}–\u{2009}{}, {} {}",
            date(&local),
            local.format("%-I:%M %p"),
            name(&local),
            date(&end),
            end.format("%-I:%M %p"),
            name(&end)
        );
    }
    let start_time = if local.format("%p").to_string() == end.format("%p").to_string() {
        local.format("%-I:%M").to_string()
    } else {
        local.format("%-I:%M %p").to_string()
    };
    format!(
        "{}, {start_time}\u{2009}–\u{2009}{} {}",
        date(&local),
        end.format("%-I:%M %p"),
        name(&end)
    )
}

/// `lastCheckedLabel`: "Last checked 5m ago", "Last checked just now", or
/// nothing before any check.
pub fn last_checked_label(at: Option<&str>, now: DateTime<Utc>) -> Option<String> {
    let relative = super::format::format_relative_time(at?, now);
    if relative.is_empty() {
        return None;
    }
    if relative == "now" {
        return Some(copy::LAST_CHECKED_JUST_NOW.to_string());
    }
    let (number, unit) = relative.split_at(relative.len() - 1);
    Some(
        if !number.is_empty()
            && number.chars().all(|c| c.is_ascii_digit())
            && matches!(unit, "m" | "h" | "d")
        {
            copy::last_checked_ago(&relative)
        } else {
            copy::last_checked(&relative)
        },
    )
}

/// `scheduleBlockedReason`: why the form can't be sent yet, in field order.
pub struct ScheduleForm<'a> {
    pub provider: &'a str,
    pub account_id: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub audience: &'a str,
    pub planned_end_error: Option<&'a str>,
    pub time_error: Option<&'a str>,
    pub resolving: bool,
}

pub fn schedule_blocked_reason(form: &ScheduleForm<'_>) -> Option<String> {
    if form.account_id.is_empty() {
        return Some(
            if form.provider == "x" {
                copy::CHOOSE_X_ACCOUNT
            } else {
                copy::CHOOSE_YOUTUBE_CHANNEL
            }
            .into(),
        );
    }
    let (title, description) = super::details::info_issues(form.title, form.description, true);
    if let Some(title_issue) = title {
        return Some(if form.title.trim().is_empty() {
            copy::ADD_A_TITLE.into()
        } else {
            title_issue
        });
    }
    if let Some(description) = description {
        return Some(description);
    }
    if let Some(error) = form.time_error {
        return Some(error.into());
    }
    if let Some(error) = form.planned_end_error {
        return Some(error.into());
    }
    if form.provider != "x" && form.audience.is_empty() {
        return Some(copy::CHOOSE_AUDIENCE.into());
    }
    form.resolving.then(|| copy::CHECKING_THE_TIME.to_string())
}

/// The planned end's issue (X needs one, after the start).
pub fn planned_end_error(
    provider: &str,
    local_start: &str,
    planned_end: Option<&str>,
) -> Option<&'static str> {
    if provider != "x" {
        return None;
    }
    match planned_end.filter(|end| !end.is_empty()) {
        None => Some(copy::CHOOSE_PLANNED_END),
        Some(end) if end <= local_start => Some(copy::END_AFTER_START),
        Some(_) => None,
    }
}

/// `freshMetadata`: an hour of real time from now, in `time_zone`;
/// X gets its planned end and replay.
pub fn fresh_metadata(provider: &str, now: DateTime<Utc>, time_zone: &str) -> Requested {
    let tz = event_zone(time_zone);
    fresh_metadata_in(provider, now, time_zone, &tz)
}

fn fresh_metadata_in<Z: WallZone>(
    provider: &str,
    now: DateTime<Utc>,
    time_zone: &str,
    zone: &Z,
) -> Requested {
    let start_utc = now + chrono::Duration::hours(1);
    let local = wall_time(start_utc, zone);
    let offset_choice = parse_local(&local).and_then(|wall| {
        if let WallOffsets::Twice(before, after) = zone.wall_offsets(wall) {
            let actual = zone.offset_at(start_utc);
            if actual == before {
                Some("earlier".to_string())
            } else if actual == after {
                Some("later".to_string())
            } else {
                None
            }
        } else {
            None
        }
    });
    let planned_end_local =
        (provider == "x").then(|| wall_time(start_utc + chrono::Duration::hours(2), zone));
    Requested {
        privacy: "private".into(),
        planned_end_local,
        local_start: local,
        time_zone: time_zone.to_string(),
        offset_choice,
        available_for_replay: Some(true),
        ..Requested::default()
    }
}

/// `selectScheduledStreamForTarget`: the event on its destination for the
/// next Go Live (a signed-in destination of the event's account).
pub fn select_for_target(
    config: &mut Value,
    target_id: &str,
    event: &Event,
    now: &str,
) -> Result<(), &'static str> {
    let provider = event.provider();
    let fits = config["streaming"]["targets"]
        .as_array()
        .and_then(|targets| targets.iter().find(|t| t["id"] == target_id))
        .is_some_and(|t| {
            t["platform"] == provider
                && t["authMode"] == "oauth"
                && t["accountId"].as_str() == event.account_id.as_deref()
        });
    if !fits {
        return Err(if provider == "x" {
            copy::CHOOSE_X_DESTINATION
        } else {
            copy::CHOOSE_YOUTUBE_DESTINATION
        });
    }
    let Some(targets) = config["streaming"]["targets"].as_array_mut() else {
        return Ok(());
    };
    for target in targets.iter_mut() {
        if target["id"] != target_id {
            continue;
        }
        let Some(object) = target.as_object_mut() else {
            continue;
        };
        object.insert("enabled".into(), Value::Bool(true));
        object.insert("scheduledEventId".into(), json!(event.id));
        object.insert("scheduledEventTitle".into(), json!(event.requested.title));
        object.insert("scheduledStartUtc".into(), json!(event.start_utc));
        object.insert("scheduledPrivacy".into(), json!(event.requested.privacy));
        for key in [
            "scheduledAttemptId",
            "platformBroadcastId",
            "platformStreamId",
            "streamKeySecretRef",
        ] {
            object.remove(key);
        }
        object.insert("streamKey".into(), json!(""));
        object.insert("streamKeyPresent".into(), Value::Bool(false));
        object.insert("updatedAt".into(), json!(now));
    }
    let enabled: Vec<Value> = targets
        .iter()
        .filter(|t| t["enabled"] == true)
        .map(|t| t["id"].clone())
        .collect();
    config["streamEnabled"] = Value::Bool(true);
    config["streaming"]["enabled"] = Value::Bool(true);
    config["streaming"]["mode"] = json!(if enabled.len() > 1 { "multi" } else { "single" });
    config["streaming"]["enabledTargetIds"] = Value::Array(enabled);
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn event(provider: &str, lifecycle: &str) -> Event {
        Event {
            id: format!("{provider}-{lifecycle}"),
            provider: Some(provider.into()),
            schema_version: 1,
            lifecycle: lifecycle.into(),
            account_label: "Orc".into(),
            start_utc: "2035-01-01T11:00:00Z".into(),
            requested: Requested {
                title: "Launch".into(),
                privacy: "unlisted".into(),
                local_start: "2035-01-01T12:00".into(),
                time_zone: "Europe/Madrid".into(),
                planned_end_local: Some("2035-01-01T14:00".into()),
                ..Requested::default()
            },
            ..Event::default()
        }
    }

    #[test]
    fn upcoming_splits_by_platform_and_names_each_state() {
        let events = vec![
            event("youtube", "scheduled"),
            event("x", "draft"),
            event("youtube", "completed"),
        ];
        let upcoming = sections(&events, None, false);
        assert_eq!(upcoming.len(), 2);
        assert_eq!(upcoming[0].events.len(), 1);
        assert_eq!(upcoming[1].events[0].lifecycle, "draft");
        assert_eq!(sections(&events, None, true)[0].events.len(), 1);
        assert_eq!(
            lifecycle_chip(&events[0]),
            Chip::Status("Scheduled".into(), "good")
        );
        assert_eq!(lifecycle_chip(&events[1]), Chip::Tag("Draft".into()));
        assert_eq!(
            lifecycle_chip(&event("x", "missing")),
            Chip::Status("Deleted on X".into(), "warn")
        );
        assert_eq!(privacy_label(&events[0]), Some("Unlisted"));
        assert_eq!(privacy_label(&events[1]), None);
        assert!(can_edit(&events[0]));
        assert_eq!(when_label(&events[0]), "Mon, Jan 1, 2035, 12:00 PM GMT+1");
        assert_eq!(
            when_label(&events[1]),
            "Mon, Jan 1, 2035, 12:00\u{2009}–\u{2009}2:00 PM GMT+1"
        );
    }

    fn x_ending(start_utc: &str, local_start: &str, end: &str, choice: Option<&str>) -> Event {
        let mut x = event("x", "scheduled");
        x.start_utc = start_utc.into();
        x.requested.local_start = local_start.into();
        x.requested.planned_end_local = Some(end.into());
        x.requested.offset_choice = choice.map(str::to_string);
        x
    }

    // The strings are Node 24's `Intl` (en-US, Europe/Madrid) for the same events.
    #[test]
    fn an_x_planned_end_reads_as_icu_writes_the_range() {
        let start = "2035-01-01T11:00:00Z";
        let local = "2035-01-01T12:00";
        assert_eq!(
            when_label(&x_ending(start, local, "2035-01-01T13:30", None)),
            "Mon, Jan 1, 2035, 12:00\u{2009}–\u{2009}1:30 PM GMT+1"
        );
        assert_eq!(
            when_label(&x_ending(start, local, "2035-01-02T01:00", None)),
            "Mon, Jan 1, 2035, 12:00 PM GMT+1\u{2009}–\u{2009}Tue, Jan 2, 2035, 1:00 AM GMT+1"
        );
        assert_eq!(
            when_label(&x_ending(start, local, "2035-01-01T11:00", None)),
            "Mon, Jan 1, 2035, 12:00 PM GMT+1"
        );
        let mut youtube = x_ending(start, local, "2035-01-01T13:30", None);
        youtube.provider = Some("youtube".into());
        assert_eq!(when_label(&youtube), "Mon, Jan 1, 2035, 12:00 PM GMT+1");
    }

    // #1479: the end is a wall time resolved on its own, so a DST change between
    // start and end doesn't shift it.
    #[test]
    fn a_planned_end_across_a_clock_change_shows_the_real_end() {
        let cases = [
            (
                "2027-03-28T00:30:00Z",
                "2027-03-28T01:30",
                "2027-03-28T03:30",
                "Sun, Mar 28, 2027, 1:30\u{2009}–\u{2009}3:30 AM GMT+2",
            ),
            (
                "2027-10-30T23:30:00Z",
                "2027-10-31T01:30",
                "2027-10-31T03:30",
                "Sun, Oct 31, 2027, 1:30\u{2009}–\u{2009}3:30 AM GMT+1",
            ),
            (
                "2027-03-27T00:30:00Z",
                "2027-03-27T01:30",
                "2027-03-27T03:30",
                "Sat, Mar 27, 2027, 1:30\u{2009}–\u{2009}3:30 AM GMT+1",
            ),
        ];
        for (start, local, end, label) in cases {
            assert_eq!(when_label(&x_ending(start, local, end, None)), label);
        }
        let repeated = |choice| {
            when_label(&x_ending(
                "2027-10-30T23:30:00Z",
                "2027-10-31T01:30",
                "2027-10-31T02:30",
                choice,
            ))
        };
        assert_eq!(
            repeated(Some("earlier")),
            "Sun, Oct 31, 2027, 1:30\u{2009}–\u{2009}2:30 AM GMT+2"
        );
        assert_eq!(
            repeated(Some("later")),
            "Sun, Oct 31, 2027, 1:30\u{2009}–\u{2009}2:30 AM GMT+1"
        );
        assert!(!repeated(None).contains('–'));
    }

    #[test]
    fn local_times_resolve_as_the_backend_does() {
        let at = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        assert_eq!(
            resolve_local_time("2035-01-01T12:00", "Europe/Madrid", None),
            Some(at("2035-01-01T11:00:00Z"))
        );
        assert_eq!(
            resolve_local_time("2035-03-25T02:30", "Europe/Madrid", Some("earlier")),
            None
        );
        assert_eq!(
            resolve_local_time("2035-10-28T02:30", "Europe/Madrid", Some("earlier")),
            Some(at("2035-10-28T00:30:00Z"))
        );
        assert_eq!(
            resolve_local_time("2035-10-28T02:30", "Europe/Madrid", Some("later")),
            Some(at("2035-10-28T01:30:00Z"))
        );
        assert_eq!(
            resolve_local_time("2035-10-28T02:30", "Europe/Madrid", None),
            None
        );
    }

    // tz 2025b (chrono-tz) still falls back on 2026-11-01 and gives each of
    // these an hour off; the backend resolves them the same way.
    #[test]
    fn zones_that_dropped_clock_changes_read_with_tz_2026e() {
        let at = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        for (zone, expected) in [
            ("America/Vancouver", "2026-12-15T17:00:00Z"),
            ("America/Edmonton", "2026-12-15T16:00:00Z"),
            ("America/Inuvik", "2026-12-15T16:00:00Z"),
            ("America/Winnipeg", "2026-12-15T15:00:00Z"),
            ("Africa/Casablanca", "2026-12-15T10:00:00Z"),
            ("America/Havana", "2026-12-15T14:00:00Z"),
            ("America/Los_Angeles", "2026-12-15T18:00:00Z"),
        ] {
            assert_eq!(
                resolve_local_time("2026-12-15T10:00", zone, None),
                Some(at(expected)),
                "{zone}"
            );
        }
        assert_eq!(
            zone_offset_minutes(at("2026-12-15T17:00:00Z"), "America/Vancouver"),
            Some(-420)
        );
        assert_eq!(
            time_zone_label("America/Vancouver", at("2026-12-15T17:00:00Z")),
            "Vancouver (GMT-7)"
        );
        // The old fall-back hour happens once now.
        assert_eq!(
            local_time_offsets("2027-11-07T01:30", "America/Vancouver"),
            [-420]
        );
        let vancouver = zone("America/Vancouver").unwrap();
        assert_eq!(
            default_planned_end_in("2027-11-07T00:30", &vancouver),
            "2027-11-07T02:30"
        );
    }

    #[test]
    fn a_scheduled_start_names_its_zone_as_en_us_does() {
        let now = "2035-01-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
        assert_eq!(
            format_scheduled_start("2035-07-01T16:00:00Z", "Europe/Madrid", now),
            "Sun, Jul 1, 6:00 PM GMT+2"
        );
        let last_year = "2034-12-31T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
        assert_eq!(
            format_scheduled_start("2035-07-01T16:00:00Z", "America/New_York", last_year),
            "Sun, Jul 1, 2035, 12:00 PM EDT"
        );
    }

    #[test]
    fn times_read_as_people_name_them() {
        assert_eq!(format_gmt_offset(120), "GMT+2");
        assert_eq!(format_gmt_offset(-330), "GMT-5:30");
        let summer = "2035-07-01T12:00:00Z".parse::<DateTime<Utc>>().unwrap();
        assert_eq!(time_zone_label("Europe/Madrid", summer), "Madrid (GMT+2)");
        assert_eq!(
            time_zone_label("America/New_York", summer),
            "New York (GMT-4)"
        );
        // Madrid's clocks go back at 03:00 on the last Sunday of October.
        assert_eq!(
            local_time_offsets("2035-10-28T02:30", "Europe/Madrid"),
            [120, 60]
        );
        assert_eq!(
            local_time_offsets("2035-03-25T02:30", "Europe/Madrid"),
            Vec::<i32>::new()
        );
        assert_eq!(
            default_planned_end("2035-01-01T23:30", "UTC"),
            "2035-01-02T01:30"
        );
        // The event's zone, not this computer's (CodeRabbit on #2669): a UTC
        // event gets two hours in UTC, and a name the rules don't know reads
        // as UTC, the zone `system_time_zone` sends then.
        assert_eq!(
            default_planned_end("2035-03-11T00:30", "UTC"),
            "2035-03-11T02:30"
        );
        assert_eq!(
            default_planned_end("2035-03-11T02:30", "America/New_York"),
            "2035-03-11T05:30"
        );
        assert_eq!(
            default_planned_end("2035-01-01T23:30", "Not/AZone"),
            "2035-01-02T01:30"
        );
        // New York's clocks go back at 02:00 on 2035-11-04 and forward on
        // 2035-03-11: two real hours, from the earlier 01:30 and from the 02:30
        // that doesn't exist (read as 03:30), as JavaScript's Date does.
        let ny = zone("America/New_York").unwrap();
        assert_eq!(
            default_planned_end_in("2035-11-04T01:30", &ny),
            "2035-11-04T02:30"
        );
        assert_eq!(
            default_planned_end_in("2035-03-11T02:30", &ny),
            "2035-03-11T05:30"
        );
        assert_eq!(
            default_planned_end_in("2035-03-11T00:30", &ny),
            "2035-03-11T03:30"
        );
        let at = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        // 01:30 EST on the spring night: an hour on is 03:30, not the 02:30
        // that doesn't exist.
        let fresh = fresh_metadata_in("x", at("2035-03-11T06:30:00Z"), "America/New_York", &ny);
        assert_eq!(fresh.local_start, "2035-03-11T03:30");
        assert_eq!(fresh.planned_end_local.as_deref(), Some("2035-03-11T05:30"));
        assert_eq!(fresh.offset_choice, None);
        // 05:30 UTC on the fall-back night in New York: an hour on is 06:30 UTC,
        // the second 01:30 (EST, UTC-5); two hours after that instant is 03:30 EST.
        let fold = fresh_metadata_in("x", at("2035-11-04T05:30:00Z"), "America/New_York", &ny);
        assert_eq!(fold.local_start, "2035-11-04T01:30");
        assert_eq!(fold.offset_choice.as_deref(), Some("later"));
        assert_eq!(fold.planned_end_local.as_deref(), Some("2035-11-04T03:30"));
        // 04:30 UTC -> 05:30 UTC, the first 01:30 (EDT, UTC-4); two hours on is 02:30 EST.
        let earlier = fresh_metadata_in("x", at("2035-11-04T04:30:00Z"), "America/New_York", &ny);
        assert_eq!(earlier.local_start, "2035-11-04T01:30");
        assert_eq!(earlier.offset_choice.as_deref(), Some("earlier"));
        assert_eq!(
            earlier.planned_end_local.as_deref(),
            Some("2035-11-04T02:30")
        );
        assert_eq!(
            planned_end_error("x", "2035-01-01T12:00", Some("2035-01-01T11:00")),
            Some("The planned end must be after the start.")
        );
        let form = ScheduleForm {
            provider: "youtube",
            account_id: "c",
            title: "",
            description: "",
            audience: "",
            planned_end_error: None,
            time_error: None,
            resolving: false,
        };
        assert_eq!(
            schedule_blocked_reason(&form).as_deref(),
            Some("Add a title.")
        );
        let form = ScheduleForm {
            title: "Launch",
            ..form
        };
        assert_eq!(
            schedule_blocked_reason(&form).as_deref(),
            Some("Choose whether it's made for kids.")
        );
    }

    #[test]
    fn using_an_event_puts_it_on_its_signed_in_destination() {
        let mut config = json!({
            "streamEnabled": false,
            "streaming": {
                "enabled": false,
                "targets": [
                    { "id": "youtube", "platform": "youtube", "authMode": "oauth", "accountId": "ch", "enabled": false, "streamKeyPresent": true, "streamKeySecretRef": "k" },
                    { "id": "twitch", "platform": "twitch", "authMode": "manual-rtmp", "enabled": true },
                ],
                "enabledTargetIds": ["twitch"],
            },
        });
        let mut picked = event("youtube", "scheduled");
        picked.account_id = Some("ch".into());
        assert!(select_for_target(&mut config, "twitch", &picked, "now").is_err());
        select_for_target(&mut config, "youtube", &picked, "now").unwrap();
        let youtube = &config["streaming"]["targets"][0];
        assert_eq!(youtube["scheduledEventId"], json!("youtube-scheduled"));
        assert_eq!(youtube["enabled"], json!(true));
        assert!(youtube.get("streamKeySecretRef").is_none());
        assert_eq!(
            config["streaming"]["enabledTargetIds"],
            json!(["youtube", "twitch"])
        );
        assert_eq!(config["streaming"]["mode"], json!("multi"));
    }

    fn stale(provider: &str) -> Event {
        Event {
            provider_event_id: Some("yt-1".into()),
            account_id: Some("channel".into()),
            revision: json!(3),
            times: Some(EventTimes {
                repair: Some(TimeRepair {
                    part: "start".into(),
                    platform_utc: "2026-12-15T18:00:00Z".into(),
                    corrected_utc: Some("2026-12-15T17:00:00Z".into()),
                }),
            }),
            requested: Requested {
                local_start: "2026-12-15T10:00".into(),
                time_zone: "America/Vancouver".into(),
                ..event(provider, "scheduled").requested
            },
            ..event(provider, "scheduled")
        }
    }

    #[test]
    fn a_start_sent_with_older_rules_says_how_far_off_and_resends_the_typed_time() {
        let repair = start_repair(&stale("youtube")).expect("a repair");
        assert_eq!(repair.line, "Time is an hour off on YouTube");
        assert_eq!(repair.action, RepairAction::Fix);
        assert_eq!(
            start_repair(&stale("x")).expect("x repair").line,
            "Time is an hour off on X"
        );
        let params = start_repair_params(&stale("youtube"));
        assert_eq!(params["eventId"], stale("youtube").id);
        assert_eq!(params["expectedRevision"], json!(3));
        assert_eq!(params["accountId"], "channel");
        assert_eq!(params["metadata"]["localStart"], "2026-12-15T10:00");
    }

    #[test]
    fn an_x_end_that_alone_is_off_and_a_time_that_no_longer_exists() {
        let mut end_only = stale("x");
        end_only.times = Some(EventTimes {
            repair: Some(TimeRepair {
                part: "end".into(),
                platform_utc: "2027-11-07T10:30:00Z".into(),
                corrected_utc: Some("2027-11-07T09:30:00Z".into()),
            }),
        });
        assert_eq!(
            start_repair(&end_only).expect("end").line,
            "End time is an hour off on X"
        );
        let mut gone = stale("youtube");
        gone.times = Some(EventTimes {
            repair: Some(TimeRepair {
                part: "start".into(),
                platform_utc: "2026-12-15T18:00:00Z".into(),
                corrected_utc: None,
            }),
        });
        let repair = start_repair(&gone).expect("gone");
        assert_eq!(
            repair.line,
            "Time is off on YouTube, and 2026-12-15 10:00 no longer exists there"
        );
        assert_eq!(repair.action, RepairAction::Edit);
    }

    #[test]
    fn the_repair_stays_quiet_when_the_time_is_right_or_the_event_is_busy_or_over() {
        assert!(start_repair(&event("youtube", "scheduled")).is_none());
        let mut draft = stale("youtube");
        draft.provider_event_id = None;
        draft.lifecycle = "draft".into();
        assert!(start_repair(&draft).is_none());
        let mut live = stale("youtube");
        live.lifecycle = "live".into();
        assert!(start_repair(&live).is_none());
        let mut uncertain = stale("youtube");
        uncertain.create_uncertain = true;
        assert!(start_repair(&uncertain).is_none());
        let mut reconciling = stale("youtube");
        reconciling.operation_state = Some("needs-reconciliation".into());
        assert!(start_repair(&reconciling).is_none());
    }

    #[test]
    fn a_platform_time_reads_as_a_local_date_time_and_other_text_is_kept() {
        let shown = local_date_time("2026-12-15T10:00:00Z");
        // en-US `toLocaleString()`: "12/15/2026, 11:00:00 AM" in some zone.
        assert!(
            shown.starts_with("12/15/2026, ")
                || shown.starts_with("12/14/2026, ")
                || shown.starts_with("12/16/2026, "),
            "{shown}"
        );
        assert!(shown.ends_with("AM") || shown.ends_with("PM"), "{shown}");
        assert_eq!(local_date_time("not a time"), "not a time");
    }

    fn session_with(
        state: videorc_protocol::RecordingState,
        replay_only: bool,
        start_pending: bool,
    ) -> crate::studio::SessionView {
        use crate::studio::session::initial_status;
        use crate::studio::test_support::{ready_snapshot, set_status};
        let mut snapshot = ready_snapshot();
        set_status(
            &mut snapshot,
            videorc_protocol::RecordingStatus {
                state,
                replay_only,
                session_id: Some("s".into()),
                ..initial_status()
            },
        );
        snapshot.session.start_pending = start_pending;
        snapshot.session
    }

    #[test]
    fn use_for_go_live_locks_for_a_take_a_start_in_flight_or_a_show_but_not_the_clips_ring() {
        use videorc_protocol::RecordingState;
        let idle = session_with(RecordingState::Idle, false, false);
        assert!(!use_for_go_live_locked(&idle, false));
        // The Clips ring alone: a replay-only recording session.
        let ring = session_with(RecordingState::Recording, true, false);
        assert!(!use_for_go_live_locked(&ring, false));
        let take = session_with(RecordingState::Recording, false, false);
        assert!(use_for_go_live_locked(&take, false));
        let starting = session_with(RecordingState::Idle, false, true);
        assert!(
            use_for_go_live_locked(&starting, false),
            "a start in flight"
        );
        assert!(use_for_go_live_locked(&idle, true), "a Show's room is open");
    }

    #[test]
    fn time_zone_list_starts_with_utc_and_filters_by_city_and_iana_id() {
        let now = Utc.with_ymd_and_hms(2035, 7, 1, 12, 0, 0).unwrap();
        let all = all_time_zones(now);
        assert_eq!(all[0], ("UTC".into(), "UTC".into()));
        assert!(all.len() > 200);
        let ny = filter_time_zones(&all, "new york");
        assert!(ny.iter().any(|(id, _)| id == "America/New_York"));
        let madrid = filter_time_zones(&all, "madrid");
        assert!(
            madrid
                .iter()
                .any(|(id, label)| id == "Europe/Madrid" && label == "Madrid (GMT+2)")
        );
        assert!(filter_time_zones(&all, "NoSuchCityXYZ").is_empty());
    }

    #[test]
    fn resolve_local_time_preview_handles_single_ambiguous_and_gap_times() {
        let single =
            resolve_local_time_preview("2035-01-01T12:00", "Europe/Madrid", None).expect("single");
        assert_eq!(single.start_utc.as_deref(), Some("2035-01-01T11:00:00Z"));
        assert_eq!(single.start_offset_minutes, Some(60));
        assert_eq!(single.repeated_hour_offsets, None);

        // New York falls back on 2035-11-04 at 02:00 (01:30 happens twice: -240, -300).
        let ambig =
            resolve_local_time_preview("2035-11-04T01:30", "America/New_York", None).expect("fold");
        assert_eq!(ambig.start_utc, None);
        assert_eq!(ambig.repeated_hour_offsets, Some([-240, -300]));

        let earlier =
            resolve_local_time_preview("2035-11-04T01:30", "America/New_York", Some("earlier"))
                .expect("earlier");
        assert_eq!(earlier.start_utc.as_deref(), Some("2035-11-04T05:30:00Z"));
        assert_eq!(earlier.repeated_hour_offsets, Some([-240, -300]));

        let later =
            resolve_local_time_preview("2035-11-04T01:30", "America/New_York", Some("later"))
                .expect("later");
        assert_eq!(later.start_utc.as_deref(), Some("2035-11-04T06:30:00Z"));

        // New York springs forward on 2035-03-11 at 02:00 (02:30 does not exist).
        assert!(resolve_local_time_preview("2035-03-11T02:30", "America/New_York", None).is_err());
    }

    #[test]
    fn save_params_and_submission_metadata_match_provider_contracts() {
        let mut req = Requested {
            title: "Show".into(),
            description: "Desc".into(),
            privacy: "unlisted".into(),
            made_for_kids: true,
            local_start: "2035-01-01T12:00".into(),
            time_zone: "UTC".into(),
            planned_end_local: Some("2035-01-01T14:00".into()),
            available_for_replay: Some(false),
            ..Requested::default()
        };
        let yt = submission_metadata("youtube", &req);
        assert!(yt["plannedEndLocal"].is_null());
        assert!(yt["availableForReplay"].is_null());
        assert_eq!(yt["madeForKids"], true);

        let x = submission_metadata("x", &req);
        assert_eq!(x["madeForKids"], false);
        assert_eq!(x["plannedEndLocal"], "2035-01-01T14:00");
        assert_eq!(x["availableForReplay"], false);

        req.available_for_replay = None;
        assert_eq!(submission_metadata("x", &req)["availableForReplay"], true);

        let (action, params) = save_params("youtube", "ch1", "ev1", 0, false, yt.clone());
        assert_eq!(action, "saveDraft");
        assert_eq!(params["provider"], "youtube");

        let (action2, params2) = save_params("youtube", "ch1", "ev1", 2, false, yt.clone());
        assert_eq!(action2, "saveDraft");
        assert!(params2.get("provider").is_none());

        let (action3, params3) = save_params("youtube", "ch1", "ev1", 2, true, yt);
        assert_eq!(action3, "update");
        assert!(params3.get("provider").is_none());
    }

    /// Issue 2663 (#2669): the backend's `EventMetadata` denies unknown fields
    /// and needs every one it names, so the dialog sends all of them, a real
    /// zone, and the privacy chosen (never a hard-coded "public").
    #[test]
    fn a_submission_carries_the_whole_metadata_in_its_zone() {
        let requested = Requested {
            title: "Launch".into(),
            privacy: "private".into(),
            local_start: "2035-01-01T12:00".into(),
            time_zone: "America/New_York".into(),
            planned_end_local: Some("2035-01-01T14:00".into()),
            available_for_replay: Some(true),
            ..Requested::default()
        };
        let youtube = submission_metadata("youtube", &requested);
        assert_eq!(youtube["privacy"], "private");
        assert_eq!(youtube["timeZone"], "America/New_York");
        assert_eq!(youtube["plannedEndLocal"], Value::Null);
        assert_eq!(youtube["availableForReplay"], Value::Null);
        let mut keys: Vec<_> = youtube.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "availableForReplay",
                "description",
                "localStart",
                "madeForKids",
                "offsetChoice",
                "plannedEndLocal",
                "privacy",
                "thumbnailAssetId",
                "timeZone",
                "title"
            ]
        );

        let x = submission_metadata(
            "x",
            &Requested {
                made_for_kids: true,
                local_start: "2035-01-01T15:00".into(),
                ..requested.clone()
            },
        );
        assert_eq!(x["madeForKids"], false);
        assert_eq!(
            x["plannedEndLocal"], "2035-01-01T17:00",
            "an end before the start moves"
        );
        assert_eq!(x["availableForReplay"], true);
        assert_eq!(
            submission_metadata("x", &requested)["plannedEndLocal"],
            "2035-01-01T14:00",
            "an end after the start stays"
        );
    }

    #[test]
    fn a_new_draft_names_its_provider_and_a_published_event_updates() {
        let (action, params) = save_params("youtube", "acc", "ev", 0, false, json!({}));
        assert_eq!(action, "saveDraft");
        assert_eq!(params["provider"], "youtube");
        assert_eq!(params["eventId"], "ev");
        assert_eq!(params["expectedRevision"], 0);
        assert!(params.get("requested").is_none());

        let (action, params) = save_params("youtube", "acc", "ev", 2, false, json!({}));
        assert_eq!(action, "saveDraft");
        assert!(
            params.get("provider").is_none(),
            "a saved draft keeps its provider"
        );

        let (action, params) = save_params("youtube", "acc", "ev", 3, true, json!({}));
        assert_eq!(action, "update");
        assert!(params.get("provider").is_none());
    }

    #[test]
    fn the_system_zone_is_one_the_bundled_rules_know() {
        let name = system_time_zone();
        assert!(name == "UTC" || zone(&name).is_some(), "{name}");
    }
}
