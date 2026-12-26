//! The stats bar (P945-P951): session chip, watchdog alert chip, Clock /
//! Viewers / Followers / Subs and members / Tips / Chat pace cells from
//! [`LiveDashboard`], Wide-only sparklines, drag-reorder, right-click "Stats"
//! menu, and Hide screen's chip at the trailing edge (P950).

use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, Context, DragMoveEvent, FontWeight, IntoElement, Role, SharedString,
    Window, div, prelude::*, px,
};
use videorc_app_core::buddy::community::currency_symbol;
use videorc_app_core::chat::view::platform_label;
use videorc_app_core::livestream::watchdog::{
    WatchdogAlert, WatchdogAlertFix, top_watchdog_alert as rank_top_watchdog_alert,
    watchdog_chip_label,
};
use videorc_app_core::stream_manager::activity::StreamFollows;
use videorc_app_core::stream_manager::copy::{
    HISTORY_CHIP, ON_AIR_CHIP, RECORDING_CHIP, STATS_REGION,
};
use videorc_app_core::stream_manager::dashboard::{
    LiveDashboard, PlatformAudience, SessionChatTotals, SessionState, TipTotal,
};
use videorc_app_core::stream_manager::format::{group_thousands, parse_time, plural};
use videorc_app_core::studio::families::{
    DEFAULT_STAT_ORDER, StatsLayout, arranged_stat_ids, move_stat, set_stat_hidden,
};
use videorc_app_core::studio::scene_on_stream::copy::SCREEN_HIDDEN;
use videorc_app_core::studio::screen_views::{CardTone, WatchdogCardView, watchdog_card};
use videorc_app_core::studio::timecode::format_timecode;
use videorc_kit::tabular_nums::TabularNums;
use videorc_kit::{
    badge::{Badge, BadgeVariant},
    button::{Button, ButtonSize, ButtonVariant},
    context_menu::ContextMenu,
    dropdown_menu::{Menu, MenuItem},
    hover_card::HoverCard,
    icon::{IconName, icon},
    label::static_text_with_id,
    theme::hsla,
    tokens::{Theme, radius},
};

use super::layout::WIDE_MIN;

/// `sessionItem` off air.
const OFF_AIR: &str = "Off air";
/// A stat with no reading (`NO_VALUE`).
const NO_VALUE: &str = "–";
/// Right-click "Stats" menu copy (`stats-bar.tsx`).
const STATS_MENU_LABEL: &str = "Stats";
const RESET_STATS_LABEL: &str = "Reset stats";
const DRAG_HINT_LABEL: &str = "Drag a stat to move it.";

/// Toggleable stats in the right-click menu (`DEFAULT_STAT_ORDER` minus
/// `LOCKED_STATS`, which keeps Clock and Viewers pinned).
const TOGGLEABLE_STATS: &[(&str, &str)] = &[
    ("followers", "Followers"),
    ("supporters", "Subs and members"),
    ("tips", "Tips"),
    ("chat", "Chat pace"),
];

/// The session chip Electron's stats bar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionChip {
    #[default]
    OffAir,
    OnAir,
    Recording,
    History,
}

impl SessionChip {
    fn from_session(session: SessionState) -> Self {
        match session {
            SessionState::OffAir => Self::OffAir,
            SessionState::Live => Self::OnAir,
            SessionState::Recording => Self::Recording,
        }
    }

    fn words(self) -> Option<&'static str> {
        match self {
            Self::OffAir => None,
            Self::OnAir => Some(ON_AIR_CHIP),
            Self::Recording => Some(RECORDING_CHIP),
            Self::History => Some(HISTORY_CHIP),
        }
    }

    fn badge(self) -> BadgeVariant {
        match self {
            Self::OnAir => BadgeVariant::Live,
            _ => BadgeVariant::Default,
        }
    }
}

/// One stats cell: id (layout key), label, value, optional Wide sparkline,
/// and hover-card detail rows.
#[derive(Clone, Debug, PartialEq)]
pub struct StatCell {
    pub id: &'static str,
    pub label: &'static str,
    pub value: String,
    /// A short muted word after the value: "followers", "subs".
    pub unit: Option<String>,
    /// A signed change after the unit: "+4".
    pub delta: Option<String>,
    pub spark: Vec<f32>,
    pub details: Vec<(String, String)>,
}

/// One cell's reading before it is placed.
#[derive(Clone, Debug, Default)]
struct Reading {
    value: String,
    unit: Option<String>,
    delta: Option<String>,
    spark: Vec<f32>,
    details: Vec<(String, String)>,
    shown: bool,
}

/// Top visible watchdog alert for the stats-bar chip and hover card (`P946`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatsAlert {
    pub raw: WatchdogAlert,
    pub card: WatchdogCardView,
    pub chip_label: String,
}

/// What the stats bar reads from the live dashboard.
#[derive(Clone, Debug, PartialEq)]
pub struct StatsView {
    pub chip: SessionChip,
    pub alert: Option<StatsAlert>,
    pub cells: Vec<StatCell>,
}

impl Default for StatsView {
    fn default() -> Self {
        Self::from_dashboard(
            &LiveDashboard::default(),
            &StreamFollows::default(),
            0,
            chrono::Utc::now().timestamp_millis(),
        )
    }
}

impl StatsView {
    /// Map the core's [`LiveDashboard`] at `now_ms` (for the ON AIR clock).
    /// `follows` is this stream's new followers, the followers' "+N"
    /// ([`videorc_app_core::stream_manager::activity::follows_this_stream`]). The
    /// board's audience should already carry the live follows
    /// (`with_live_follows`). `chat_per_minute` is the chat's last minute
    /// ([`videorc_app_core::stream_manager::activity::chat_per_minute`]).
    pub fn from_dashboard(
        board: &LiveDashboard,
        follows: &StreamFollows,
        chat_per_minute: u64,
        now_ms: i64,
    ) -> Self {
        let chip = SessionChip::from_session(board.session);
        let alert = top_watchdog_alert(board);
        let clock = Reading {
            value: clock_value(board, now_ms),
            shown: true,
            ..Reading::default()
        };
        // `statItems`: a stat with nothing measured yet isn't in the bar
        // (never a run of placeholders): viewers once counted or live,
        // followers once a platform reports, subs and tips once the
        // session's totals arrive. The clock ("Off air") and chat pace
        // always show.
        let totals = matches!(board.chat_totals, Some(SessionChatTotals::Available { .. }));
        let mut viewers = viewers_value(board);
        viewers.shown = board.latest_viewers.is_some()
            || !board.viewer_history.is_empty()
            || matches!(board.session, SessionState::Live);
        let followers = followers_value(board, follows);
        let mut subs = subs_value(board);
        subs.shown = totals;
        let mut tips = tips_value(board);
        tips.shown = totals;
        let mut pace = chat_pace_value(board, chat_per_minute);
        pace.shown = true;
        let by_id = [
            ("session", "Clock", clock),
            ("viewers", "Viewers", viewers),
            ("followers", "Followers", followers),
            ("supporters", "Subs and members", subs),
            ("tips", "Tips", tips),
            ("chat", "Chat pace", pace),
        ];
        let cells = DEFAULT_STAT_ORDER
            .iter()
            .filter_map(|id| by_id.iter().find(|(cell_id, _, _)| cell_id == id))
            .filter(|(_, _, reading)| reading.shown)
            .map(|(id, label, reading)| StatCell {
                id,
                label,
                value: reading.value.clone(),
                unit: reading.unit.clone(),
                delta: reading.delta.clone(),
                spark: reading.spark.clone(),
                details: reading.details.clone(),
            })
            .collect();
        Self { chip, alert, cells }
    }

    /// Switch the bar into History mode (`P945`): shows the History chip,
    /// clears live watchdog alerts, and sets the session cell to the past
    /// session's day (read from its stored start) and title detail.
    pub fn apply_history(&mut self, past: &PastSession) {
        self.chip = SessionChip::History;
        self.alert = None;
        if let Some(session) = self.cells.iter_mut().find(|cell| cell.id == "session") {
            // `sessionItem`'s history cell: "Session", never the live clock.
            session.label = "Session";
            session.value = history_date(&past.started_at);
            session.details = if past.title.is_empty() {
                Vec::new()
            } else {
                vec![("Title".into(), past.title.clone())]
            };
        }
    }

    /// Cells in the stored layout order, with hidden ones dropped.
    pub fn arranged(&self, layout: &StatsLayout) -> Vec<StatCell> {
        let by_id: std::collections::HashMap<&str, &StatCell> =
            self.cells.iter().map(|cell| (cell.id, cell)).collect();
        arranged_stat_ids(layout)
            .into_iter()
            .filter_map(|id| by_id.get(id.as_str()).cloned().cloned())
            .collect()
    }
}

fn top_watchdog_alert(board: &LiveDashboard) -> Option<StatsAlert> {
    let alerts: Vec<WatchdogAlert> = board
        .alerts
        .iter()
        .filter_map(|raw| serde_json::from_value::<WatchdogAlert>(raw.clone()).ok())
        .collect();
    let top = rank_top_watchdog_alert(&alerts)?;
    Some(StatsAlert {
        raw: top.clone(),
        card: watchdog_card(top, true),
        chip_label: watchdog_chip_label(top),
    })
}

/// A past session opened from the Library (⋯ → Open in Stream Manager).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PastSession {
    /// Its name; empty when nobody named it, so the start is said once.
    pub title: String,
    /// Its start, in the Library row's words.
    pub started: String,
    /// Its start as stored (ISO), for the Session cell's day.
    pub started_at: String,
}

impl PastSession {
    /// The history bar's words: "Weekly Dev Update · Dec 12, 6:49 PM", or
    /// the start alone for a take nobody named.
    pub fn bar_text(&self) -> String {
        if self.title.is_empty() {
            self.started.clone()
        } else {
            format!("{} · {}", self.title, self.started)
        }
    }
}

/// `formatHistoryDate`: a past session's day, as "Nov 28" (the start in
/// local time), or "History" when the start doesn't read as a time.
pub fn history_date(iso: &str) -> String {
    parse_time(iso).map_or_else(
        || "History".to_string(),
        |at| {
            at.with_timezone(&chrono::Local)
                .format("%b %-d")
                .to_string()
        },
    )
}

/// `sessionItem`: the session's clock, else "Off air".
fn clock_value(board: &LiveDashboard, now_ms: i64) -> String {
    let Some(started) = board.started_at.as_deref().and_then(parse_time) else {
        return OFF_AIR.into();
    };
    if matches!(board.session, SessionState::OffAir) {
        return OFF_AIR.into();
    }
    let elapsed = now_ms - started.timestamp_millis();
    format_timecode(elapsed.max(0))
}

fn viewers_value(board: &LiveDashboard) -> Reading {
    let spark: Vec<f32> = board
        .viewer_history
        .iter()
        .map(|(_, total)| *total as f32)
        .collect();
    let value = match &board.latest_viewers {
        Some(sample) => group_thousands(sample.total as i64),
        None => NO_VALUE.into(),
    };
    // "10 viewers" (audit U2): a number in the bar always says what it counts.
    let unit = if board.latest_viewers.as_ref().is_some_and(|s| s.total == 1) {
        "viewer"
    } else {
        "viewers"
    };
    let mut details = Vec::new();
    if let Some(sample) = &board.latest_viewers {
        for entry in &sample.platforms {
            details.push((
                platform_label(&entry.platform).to_string(),
                group_thousands(entry.count as i64),
            ));
        }
    }
    if let Some(peak) = board.peak_viewers {
        details.push(("Peak".into(), group_thousands(peak as i64)));
    }
    Reading {
        value,
        unit: Some(unit.into()),
        spark,
        details,
        ..Reading::default()
    }
}

fn signed(delta: i64) -> String {
    if delta < 0 {
        format!("−{}", group_thousands(-delta))
    } else {
        format!("+{}", group_thousands(delta))
    }
}

/// One platform's line in the Followers card: its total (or why there is
/// none) and what this stream added. A platform's follows are the rows
/// Activity lists; YouTube names no subscriber, so its change is the
/// rounded difference YouTube reports.
fn audience_detail(entry: &PlatformAudience, follows: &StreamFollows) -> (String, String) {
    let metric = if entry.metric == "subscribers" {
        "subscribers"
    } else {
        "followers"
    };
    let label = format!("{} {metric}", platform_label(&entry.platform));
    let total = entry.total.map_or_else(
        || NO_VALUE.to_string(),
        |total| group_thousands(total as i64),
    );
    let gained = follows.for_platform(&entry.platform);
    let note = match entry.capability.as_str() {
        "pending" => Some("Reading…".to_string()),
        "hidden" => Some("Hidden by the channel".to_string()),
        "needs-reconnect" | "unavailable" => entry.message.clone(),
        "delta-only" => Some(format!(
            "{} this stream",
            plural(gained as i64, "new follower", "new followers")
        )),
        _ if entry.metric == "subscribers" => entry
            .delta
            .filter(|delta| *delta != 0)
            .map(|delta| format!("{} this stream", signed(delta))),
        _ => (gained > 0).then(|| format!("{} this stream", signed(gained as i64))),
    };
    let value = match note {
        Some(note) if entry.capability == "delta-only" => note,
        Some(note) => format!("{total} · {note}"),
        None => total,
    };
    (label, value)
}

/// `followersItem`: the real total over every platform that reports one
/// (X, Twitch and Kick followers, YouTube subscribers), then "+N", the
/// follows Activity lists this stream. Kick shares no total, so a stream
/// with only Kick counts its new followers instead. Shown once any platform
/// reports, with "…" while the first reads are pending and "–" with the
/// reason when none can.
fn followers_value(board: &LiveDashboard, follows: &StreamFollows) -> Reading {
    let Some(audience) = &board.audience else {
        return Reading::default();
    };
    let reporting: Vec<&PlatformAudience> = audience
        .platforms
        .iter()
        .filter(|entry| entry.capability != "unavailable")
        .collect();
    if reporting.is_empty() {
        return Reading::default();
    }
    let details: Vec<(String, String)> = audience
        .platforms
        .iter()
        .map(|entry| audience_detail(entry, follows))
        .collect();
    let available: Vec<&&PlatformAudience> = reporting
        .iter()
        .filter(|entry| entry.capability == "available" && entry.total.is_some())
        .collect();
    let delta_only = reporting
        .iter()
        .any(|entry| entry.capability == "delta-only");
    let gained = follows.total;
    if available.is_empty() && delta_only {
        return Reading {
            value: group_thousands(gained as i64),
            unit: Some(
                if gained == 1 {
                    "new follower"
                } else {
                    "new followers"
                }
                .into(),
            ),
            details,
            shown: true,
            ..Reading::default()
        };
    }
    if available.is_empty() {
        let pending = reporting.iter().all(|entry| entry.capability == "pending");
        return Reading {
            value: if pending {
                "…".into()
            } else {
                NO_VALUE.into()
            },
            unit: Some("followers".into()),
            details,
            shown: true,
            ..Reading::default()
        };
    }
    let total: u64 = available.iter().filter_map(|entry| entry.total).sum();
    Reading {
        value: group_thousands(total as i64),
        unit: Some(if total == 1 { "follower" } else { "followers" }.into()),
        delta: (gained > 0).then(|| signed(gained as i64)),
        details,
        shown: true,
        ..Reading::default()
    }
}

/// `supportersUnit`: subs on Twitch, members on YouTube, supporters when
/// both are read.
fn supporters_unit(platforms: &[String], count: u64) -> &'static str {
    let twitch = platforms.iter().any(|platform| platform == "twitch");
    let youtube = platforms.iter().any(|platform| platform == "youtube");
    match (twitch, youtube, count == 1) {
        (false, true, true) => "member",
        (false, true, false) => "members",
        (true, true, true) => "supporter",
        (true, true, false) => "supporters",
        (_, _, true) => "sub",
        (_, _, false) => "subs",
    }
}

/// `supportersItem`: the subs and members this stream, from the session's
/// chat totals (never a platform's subscriber total: YouTube's subscriber
/// count is an audience size and sits under Followers), with Twitch's sub
/// count and points on hover.
fn subs_value(board: &LiveDashboard) -> Reading {
    let Some(SessionChatTotals::Available {
        supporters,
        platforms,
        ..
    }) = &board.chat_totals
    else {
        return Reading {
            value: NO_VALUE.into(),
            ..Reading::default()
        };
    };
    let mut details = vec![(
        "New this stream".to_string(),
        group_thousands(*supporters as i64),
    )];
    if let Some(twitch) = board.audience.as_ref().and_then(|audience| {
        audience
            .platforms
            .iter()
            .find(|entry| entry.platform == "twitch")
    }) && let Some(subscribers) = twitch.subscribers
    {
        details.push(("Twitch subs".into(), group_thousands(subscribers as i64)));
        details.push((
            "Sub points".into(),
            group_thousands(twitch.subscriber_points.unwrap_or(0) as i64),
        ));
    }
    Reading {
        value: group_thousands(*supporters as i64),
        unit: Some(supporters_unit(platforms, *supporters).into()),
        details,
        ..Reading::default()
    }
}

/// The currencies the Tips cell names; the rest are on hover, so a stream
/// tipped from many countries never pushes the other stats out of the bar.
const TIP_CURRENCIES_IN_CELL: usize = 2;

/// One total per currency, the largest number first. Amounts in different
/// currencies are never added up, and nothing is converted.
fn tips_value(board: &LiveDashboard) -> Reading {
    let tips = match &board.chat_totals {
        Some(SessionChatTotals::Available { tips, .. }) if !tips.is_empty() => tips,
        _ => {
            return Reading {
                value: NO_VALUE.into(),
                ..Reading::default()
            };
        }
    };
    let mut tips: Vec<&TipTotal> = tips.iter().collect();
    tips.sort_by_key(|tip| std::cmp::Reverse(tip.amount_micros));
    let details: Vec<(String, String)> = tips
        .iter()
        .map(|tip| {
            (
                tip.currency.clone(),
                format_currency_micros(&tip.currency, tip.amount_micros),
            )
        })
        .collect();
    let value = details
        .iter()
        .take(TIP_CURRENCIES_IN_CELL)
        .map(|(_, amount)| amount.as_str())
        .collect::<Vec<_>>()
        .join(" · ");
    // "$15.50 tips" (audit U2).
    let unit = match details.len().saturating_sub(TIP_CURRENCIES_IN_CELL) {
        0 => "tips".to_string(),
        more => format!(
            "tips · {}",
            plural(more as i64, "more currency", "more currencies")
        ),
    };
    Reading {
        value,
        unit: Some(unit),
        details,
        ..Reading::default()
    }
}

/// "$1,234", "€4.99", "20 SEK": whole amounts without cents.
fn format_currency_micros(currency: &str, micros: u64) -> String {
    let amount = if micros.is_multiple_of(1_000_000) {
        group_thousands((micros / 1_000_000) as i64)
    } else {
        format!("{:.2}", micros as f64 / 1_000_000.0)
    };
    match currency_symbol(currency) {
        Some(symbol) => format!("{symbol}{amount}"),
        None => format!("{amount} {currency}"),
    }
}

/// `chatItem`: the messages in the last minute, "22 msg/min" (audit U2;
/// it was the session's total), with that total and the chatters on hover.
fn chat_pace_value(board: &LiveDashboard, per_minute: u64) -> Reading {
    match &board.chat_totals {
        Some(SessionChatTotals::Available {
            message_count,
            chatters,
            ..
        }) => Reading {
            value: group_thousands(per_minute as i64),
            unit: Some("msg/min".into()),
            details: vec![
                (
                    "Messages in the last minute".into(),
                    group_thousands(per_minute as i64),
                ),
                (
                    "Messages this stream".into(),
                    group_thousands(*message_count as i64),
                ),
                ("Chatters".into(), group_thousands(*chatters as i64)),
            ],
            ..Reading::default()
        },
        _ => Reading {
            value: NO_VALUE.into(),
            ..Reading::default()
        },
    }
}

/// A cell's whole reading for assistive tech: "Followers: 1,204 followers,
/// +4 this stream".
fn cell_description(cell: &StatCell) -> String {
    let mut words = format!("{}: {}", cell.label, cell.value);
    if let Some(unit) = &cell.unit {
        words.push(' ');
        words.push_str(unit);
    }
    if let Some(delta) = &cell.delta {
        words.push_str(&format!(", {delta} this stream"));
    }
    words
}

/// Whether `layout` matches `StatsLayout::default()` (disables "Reset stats").
fn is_default_layout(layout: &StatsLayout) -> bool {
    let default = StatsLayout::default();
    layout.hidden.is_empty() && layout.order == default.order
}

/// Move `id` next to `neighbor` (before when `!after`, after when `after`).
fn placed_stat(layout: &StatsLayout, id: &str, neighbor: &str, after: bool) -> StatsLayout {
    let without: Vec<String> = layout
        .order
        .iter()
        .filter(|candidate| candidate.as_str() != id)
        .cloned()
        .collect();
    let Some(ix) = without.iter().position(|candidate| candidate == neighbor) else {
        return layout.clone();
    };
    move_stat(layout, id, ix + usize::from(after))
}

/// The sparkline's bars: always this many, so every bar has one width and
/// one gap whatever the history holds (an hour of samples is up to 120).
const SPARK_BARS: usize = 16;
const SPARK_BAR_WIDTH: f32 = 3.;
const SPARK_BAR_GAP: f32 = 1.;
/// The bars' height above the 1 px baseline.
const SPARK_BAR_HEIGHT: f32 = 15.;
/// A bar that measured anything stays visible over the baseline.
const SPARK_MIN_BAR: f32 = 2.;

/// `points` (oldest first) as `bars` heights from 0 to 1, oldest left. More
/// points than bars are averaged into equal runs; fewer sit at the right
/// edge (the newest is always last) with empty slots before them. Heights
/// are against the largest bar from zero, so a steady 10 viewers reads as
/// steady bars, not as noise stretched to fill the box.
fn spark_bars(points: &[f32], bars: usize) -> Vec<f32> {
    if bars == 0 {
        return Vec::new();
    }
    let n = points.len();
    let mut slots = vec![0.0f32; bars];
    if n <= bars {
        slots[bars - n..].copy_from_slice(points);
    } else {
        for (index, slot) in slots.iter_mut().enumerate() {
            let start = index * n / bars;
            let end = ((index + 1) * n / bars).max(start + 1);
            let run = &points[start..end];
            *slot = run.iter().sum::<f32>() / run.len() as f32;
        }
    }
    let max = slots.iter().copied().fold(0.0f32, f32::max);
    if max <= 0.0 || !max.is_finite() {
        return vec![0.0; bars];
    }
    slots
        .iter()
        .map(|value| (value.max(0.0) / max).clamp(0.0, 1.0))
        .collect()
}

/// The Wide stats bar's sparkline: [`SPARK_BARS`] even bars on a hairline
/// baseline, filling its width, in the muted ink with the newest bar full
/// strength (the shadcn chart's look, no axes: the number beside it is the
/// reading). Needs two points.
fn sparkline(id: &str, label: &str, points: &[f32], t: &Theme) -> Option<AnyElement> {
    if points.len() < 2 {
        return None;
    }
    let muted = hsla(t.muted_foreground);
    let heights = spark_bars(points, SPARK_BARS);
    let newest = heights.iter().rposition(|height| *height > 0.0);
    let bars = heights.into_iter().enumerate().map(move |(index, height)| {
        let px_height = if height > 0.0 {
            (height * SPARK_BAR_HEIGHT).round().max(SPARK_MIN_BAR)
        } else {
            0.0
        };
        let ink = if Some(index) == newest {
            muted
        } else {
            muted.opacity(0.55)
        };
        div()
            .flex_none()
            .w(px(SPARK_BAR_WIDTH))
            .h(px(px_height))
            .rounded_none()
            .bg(ink)
            .into_any_element()
    });
    let width = SPARK_BARS as f32 * SPARK_BAR_WIDTH + (SPARK_BARS - 1) as f32 * SPARK_BAR_GAP;
    Some(
        div()
            .id(SharedString::from(format!("sparkline-{id}")))
            .role(Role::Image)
            .aria_label(format!("{label} sparkline"))
            .flex_none()
            .w(px(width))
            .h(px(SPARK_BAR_HEIGHT + 1.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .h(px(SPARK_BAR_HEIGHT))
                    .w_full()
                    .flex()
                    .items_end()
                    .gap(px(SPARK_BAR_GAP))
                    .children(bars),
            )
            .child(div().flex_none().h(px(1.)).w_full().bg(hsla(t.border)))
            .into_any_element(),
    )
}

fn alert_fix_button(
    alert: &WatchdogAlert,
    fix: &WatchdogAlertFix,
    variant: ButtonVariant,
) -> Button {
    let raw = alert.clone();
    let target = fix.clone();
    Button::new(SharedString::from(format!("stats-alert-fix-{}", fix.kind)))
        .label(fix.label.clone())
        .variant(variant)
        .size(ButtonSize::Xs)
        .on_click(move |_, _, app| {
            crate::app::shell::run_watchdog_fix_in_main(raw.clone(), target.clone(), app);
        })
}

/// The alert card's first fix ("Switch scene"): the chip glass, which is
/// the dark glass on the dark popover, not the chrome primary's silver slab
/// (owner fix list 2026-12-17, item 8: a light button on a dark card).
/// The rest stay outline. The Studio's alert cards, its cloud Resume card
/// and the bell's list wear the same.
pub(crate) const PRIMARY_FIX_VARIANT: ButtonVariant = ButtonVariant::Secondary;

/// Compact watchdog alert chip beside ON AIR with hover card (P946).
fn alert_chip(alert: &StatsAlert, t: &Theme) -> AnyElement {
    let dot_color = match alert.card.tone {
        CardTone::Destructive => hsla(t.destructive),
        CardTone::Warning | CardTone::Default => hsla(t.warning),
    };
    let chip_label = alert.chip_label.clone();
    let title = alert.card.title.clone();
    let detail = alert.card.detail.clone();
    let source_line = alert.card.source_line;
    let primary_fix = alert.card.primary_fix.clone();
    let more_fixes = alert.card.more_fixes.clone();
    let raw = alert.raw.clone();
    let muted = hsla(t.muted_foreground);
    let dot = div().size(px(6.)).rounded_full().bg(dot_color);
    let trigger = div()
        .id("stats-session-alert")
        .role(Role::Status)
        .flex_none()
        .aria_label(chip_label.clone())
        .child(
            Badge::new(chip_label)
                .variant(BadgeVariant::Outline)
                .icon(dot),
        );
    HoverCard::new("stats-session-alert-card")
        .anchor(Anchor::TopLeft)
        .width(320.0)
        .padding(12.0)
        .trigger(trigger)
        .content(move |_, _| {
            let has_fixes = primary_fix.is_some() || !more_fixes.is_empty();
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(static_text_with_id(
                            "stats-session-alert-title",
                            title.clone(),
                        )),
                )
                .when(!detail.is_empty(), |card| {
                    card.child(div().text_size(px(12.)).text_color(muted).child(
                        static_text_with_id("stats-session-alert-detail", detail.clone()),
                    ))
                })
                .when_some(source_line, |card, line| {
                    card.child(
                        div()
                            .text_size(px(11.))
                            .text_color(muted)
                            .child(static_text_with_id("stats-session-alert-source", line)),
                    )
                })
                .when(has_fixes, |card| {
                    let mut row = div().flex().flex_wrap().gap(px(6.)).pt(px(6.));
                    if let Some(fix) = &primary_fix {
                        row = row.child(alert_fix_button(&raw, fix, PRIMARY_FIX_VARIANT));
                    }
                    for fix in &more_fixes {
                        row = row.child(alert_fix_button(&raw, fix, ButtonVariant::Outline));
                    }
                    card.child(row)
                })
        })
        .into_any_element()
}

/// Drag payload for reordering a stats cell.
#[derive(Clone)]
struct StatDrag {
    id: SharedString,
    label: SharedString,
}

impl Render for StatDrag {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        // A floating chip under the pointer: the popover's glass and ink.
        let t = videorc_kit::theme::resolve(None, window, cx);
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(radius::CHIP))
            .bg(hsla(t.popover))
            .border_1()
            .border_color(hsla(t.border))
            .text_color(hsla(t.popover_foreground))
            .text_size(px(12.))
            .child(self.label.clone())
    }
}

/// Active drag feedback for [`StatsBarElement`] (`P949`).
#[derive(Clone, Default, PartialEq, Eq)]
struct StatsDragState {
    dragging: Option<SharedString>,
    drop_target: Option<(SharedString, bool)>,
}

/// Build the right-click "Stats" menu for `cell_id` / `cell_label` (P951).
fn stats_context_menu(
    cell_id: SharedString,
    cell_label: &'static str,
    shown: Vec<SharedString>,
    index: usize,
    layout: StatsLayout,
    on_layout: impl Fn(StatsLayout, &mut App) + Clone + 'static,
) -> Menu {
    let position = shown
        .iter()
        .position(|candidate| candidate.as_ref() == cell_id.as_ref())
        .unwrap_or(index);
    let move_left = if position > 0 {
        placed_stat(
            &layout,
            cell_id.as_ref(),
            shown[position - 1].as_ref(),
            false,
        )
    } else {
        layout.clone()
    };
    let move_right = if position + 1 < shown.len() {
        placed_stat(
            &layout,
            cell_id.as_ref(),
            shown[position + 1].as_ref(),
            true,
        )
    } else {
        layout.clone()
    };
    let can_left = move_left != layout;
    let can_right = move_right != layout;
    let default_layout = is_default_layout(&layout);

    let mut menu = Menu::new().label(STATS_MENU_LABEL);
    for &(stat_id, stat_name) in TOGGLEABLE_STATS {
        let checked = !layout.hidden.iter().any(|hidden| hidden == stat_id);
        let current = layout.clone();
        let on_toggle = on_layout.clone();
        menu = menu.checkbox(stat_name, checked, move |next_checked, _, app| {
            let next = set_stat_hidden(&current, stat_id, !next_checked);
            if next != current {
                on_toggle(next, app);
            }
        });
    }
    let on_left = on_layout.clone();
    let on_right = on_layout.clone();
    let on_reset = on_layout;
    menu.separator()
        .item(
            MenuItem::new(format!("Move {cell_label} left"))
                .disabled(!can_left)
                .on_select(move |_, app| {
                    on_left(move_left.clone(), app);
                }),
        )
        .item(
            MenuItem::new(format!("Move {cell_label} right"))
                .disabled(!can_right)
                .on_select(move |_, app| {
                    on_right(move_right.clone(), app);
                }),
        )
        .separator()
        .item(
            MenuItem::new(RESET_STATS_LABEL)
                .disabled(default_layout)
                .on_select(move |_, app| {
                    on_reset(StatsLayout::default(), app);
                }),
        )
        .label(DRAG_HINT_LABEL)
}

/// Narrow More menu's `"Show or hide stats"` submenu (`stream-manager-status-bar.tsx:860`,
/// P1021): per-stat visibility checkboxes for all non-locked stats + `"Reset stats"`.
pub(super) fn show_or_hide_stats_menu(
    layout: StatsLayout,
    on_layout: impl Fn(StatsLayout, &mut App) + Clone + 'static,
) -> Menu {
    let default_layout = is_default_layout(&layout);
    let mut menu = Menu::new();
    for &(stat_id, stat_name) in TOGGLEABLE_STATS {
        let checked = !layout.hidden.iter().any(|hidden| hidden == stat_id);
        let current = layout.clone();
        let on_toggle = on_layout.clone();
        menu = menu.checkbox(stat_name, checked, move |next_checked, _, app| {
            let next = set_stat_hidden(&current, stat_id, !next_checked);
            if next != current {
                on_toggle(next, app);
            }
        });
    }
    menu.separator().item(
        MenuItem::new(RESET_STATS_LABEL)
            .disabled(default_layout)
            .on_select(move |_, app| {
                on_layout(StatsLayout::default(), app);
            }),
    )
}

type LayoutChange = Rc<dyn Fn(StatsLayout, &mut App)>;

#[derive(IntoElement)]
struct StatsBarElement {
    theme: Theme,
    view: StatsView,
    layout: StatsLayout,
    width: f32,
    screen_hidden: bool,
    on_layout: LayoutChange,
}

impl RenderOnce for StatsBarElement {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &self.theme;
        let wide = self.width >= WIDE_MIN;
        let muted = hsla(t.muted_foreground);
        let accent = hsla(t.accent);
        let chip = self.view.chip;
        let cells = self.view.arranged(&self.layout);
        let shown: Vec<SharedString> = cells
            .iter()
            .map(|cell| SharedString::from(cell.id))
            .collect();
        let drag_state =
            window.use_keyed_state("stats-bar-drag", cx, |_, _| StatsDragState::default());
        if !cx.has_active_drag() {
            let stale = drag_state.read(cx);
            if stale.dragging.is_some() || stale.drop_target.is_some() {
                drag_state.update(cx, |state, _| {
                    state.dragging = None;
                    state.drop_target = None;
                });
            }
        }
        let active_drag = drag_state.read(cx).clone();
        let on_layout = self.on_layout;

        div()
            .id("stream-stats")
            .flex_none()
            .w_full()
            .h(px(40.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(hsla(t.border))
            .aria_label(STATS_REGION)
            .when_some(chip.words(), |bar, words| {
                bar.child(
                    div()
                        .id("stats-session-chip")
                        .role(Role::Status)
                        .flex_none()
                        .aria_label(words)
                        .child(Badge::new(words).variant(chip.badge())),
                )
            })
            .when_some(self.view.alert.as_ref(), |bar, alert| {
                bar.child(alert_chip(alert, t))
            })
            .children(cells.into_iter().enumerate().map(|(index, cell)| {
                let spark = if wide {
                    sparkline(cell.id, cell.label, &cell.spark, t)
                } else {
                    None
                };
                let id = SharedString::from(cell.id);
                let drag = StatDrag {
                    id: id.clone(),
                    label: SharedString::from(cell.label),
                };
                let is_dragging = active_drag.dragging.as_ref() == Some(&id);
                let is_drop_target = active_drag
                    .drop_target
                    .as_ref()
                    .is_some_and(|(target, _)| target == &id)
                    && !is_dragging;
                let layout_for_drop = self.layout.clone();
                let on_drop = on_layout.clone();
                let shown_for_menu = shown.clone();
                let layout_for_menu = self.layout.clone();
                let on_menu = on_layout.clone();
                let cell_id = id.clone();
                let cell_id_move = id.clone();
                let drag_state_start = drag_state.clone();
                let drag_state_move = drag_state.clone();
                let drag_state_drop = drag_state.clone();
                let cell_label = cell.label;
                let description = cell_description(&cell);
                let details = cell.details;
                let body = div()
                    .id(SharedString::from(format!("stat-{}", cell.id)))
                    .role(Role::Image)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w(px(0.))
                    .px(px(4.))
                    .py(px(2.))
                    .rounded(px(radius::CHIP))
                    .cursor_move()
                    .when(is_dragging, |el| el.opacity(0.5))
                    .when(is_drop_target, |el| el.bg(accent))
                    // `StatCell`: the value alone (15 px semibold, `text-subtle`
                    // when there's no reading); the label names it for assistive
                    // tech and its details.
                    .aria_label(description)
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .tabular_nums()
                            .when(
                                cell.value == OFF_AIR
                                    || cell.value == NO_VALUE
                                    || cell.value == "…",
                                |value| value.text_color(muted),
                            )
                            .child(cell.value),
                    )
                    .children(cell.unit.map(|unit| {
                        div()
                            .text_size(px(12.))
                            .line_height(px(20.))
                            .text_color(muted)
                            .child(unit)
                    }))
                    .children(cell.delta.map(|delta| {
                        div()
                            .id(SharedString::from(format!("stat-delta-{}", cell.id)))
                            .text_size(px(12.))
                            .line_height(px(20.))
                            .text_color(muted)
                            .tabular_nums()
                            .child(delta)
                    }))
                    .children(spark)
                    .on_drag(drag, move |info: &StatDrag, _, _, cx| {
                        drag_state_start.update(cx, |state, cx| {
                            state.dragging = Some(info.id.clone());
                            state.drop_target = None;
                            cx.notify();
                        });
                        cx.new(|_| info.clone())
                    })
                    .on_drag_move(move |event: &DragMoveEvent<StatDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let dragged = event.drag(cx).id.clone();
                        if dragged == cell_id_move {
                            return;
                        }
                        let after = event.event.position.x > event.bounds.center().x;
                        drag_state_move.update(cx, |state, cx| {
                            let next_target = Some((cell_id_move.clone(), after));
                            if state.dragging.as_ref() != Some(&dragged)
                                || state.drop_target != next_target
                            {
                                state.dragging = Some(dragged);
                                state.drop_target = next_target;
                                cx.notify();
                            }
                        });
                    })
                    .on_drop(move |info: &StatDrag, _, app| {
                        let after = drag_state_drop.update(app, |state, cx| {
                            let after = state
                                .drop_target
                                .as_ref()
                                .filter(|(target, _)| target == &cell_id)
                                .map(|(_, after)| *after)
                                .unwrap_or(false);
                            state.dragging = None;
                            state.drop_target = None;
                            cx.notify();
                            after
                        });
                        if info.id.as_ref() == cell_id.as_ref() {
                            return;
                        }
                        let next = placed_stat(
                            &layout_for_drop,
                            info.id.as_ref(),
                            cell_id.as_ref(),
                            after,
                        );
                        if next != layout_for_drop {
                            on_drop(next, app);
                        }
                    });
                let trigger: AnyElement = if details.is_empty() {
                    body.into_any_element()
                } else {
                    let hover_id = SharedString::from(format!("stat-details-{}", cell.id));
                    let stat_id = cell.id;
                    HoverCard::new(hover_id)
                        .anchor(Anchor::TopLeft)
                        .width(240.0)
                        .padding(8.0)
                        .trigger(body)
                        .content(move |_, _| {
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(muted)
                                        .child(static_text_with_id(
                                            SharedString::from(format!(
                                                "stat-detail-heading-{stat_id}"
                                            )),
                                            cell_label,
                                        )),
                                )
                                .children(details.iter().enumerate().map(
                                    |(ix, (row_label, row_value))| {
                                        // The label keeps its width and the
                                        // value takes the rest, wrapping on
                                        // the right rather than running past
                                        // the card's edge ("Kick followers ·
                                        // 1 new follower this stream"), as
                                        // the Ready rows do.
                                        div()
                                            .flex()
                                            .items_start()
                                            .justify_between()
                                            .gap(px(8.))
                                            .text_size(px(12.))
                                            .child(div().flex_none().text_color(muted).child(
                                                static_text_with_id(
                                                    SharedString::from(format!(
                                                        "stat-detail-k-{stat_id}-{ix}"
                                                    )),
                                                    row_label.clone(),
                                                ),
                                            ))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_right()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .tabular_nums()
                                                    .child(static_text_with_id(
                                                        SharedString::from(format!(
                                                            "stat-detail-v-{stat_id}-{ix}"
                                                        )),
                                                        row_value.clone(),
                                                    )),
                                            )
                                    },
                                ))
                        })
                        .into_any_element()
                };
                ContextMenu::new(
                    SharedString::from(format!("stat-menu-{}", cell.id)),
                    trigger,
                )
                .menu(move |_, _| {
                    let on_menu_cb = on_menu.clone();
                    stats_context_menu(
                        id.clone(),
                        cell_label,
                        shown_for_menu.clone(),
                        index,
                        layout_for_menu.clone(),
                        move |next, app| on_menu_cb(next, app),
                    )
                })
                .into_any_element()
            }))
            // P950 (plan 210 D9): Hide screen's chip at the trailing edge. It is
            // never clipped and no stat moves when it comes or goes; a warn
            // badge whose EyeSlash takes the dot's place, as the Studio's.
            .when(self.screen_hidden, |bar| {
                bar.child(
                    div()
                        .id("stats-screen-hidden")
                        .role(Role::Status)
                        .aria_label(SCREEN_HIDDEN)
                        .ml_auto()
                        .flex_none()
                        .pl(px(12.))
                        .child(
                            Badge::new(SCREEN_HIDDEN)
                                .variant(BadgeVariant::Warning)
                                .icon(icon(IconName::EyeSlash, 14., hsla(t.warning))),
                        ),
                )
            })
    }
}

/// The bar under the header. `on_layout` persists a new order or visibility
/// after drag or right-click menu selection.
pub fn stats_bar(
    t: &Theme,
    view: &StatsView,
    layout: &StatsLayout,
    width: f32,
    screen_hidden: bool,
    on_layout: impl Fn(StatsLayout, &mut App) + Clone + 'static,
) -> AnyElement {
    StatsBarElement {
        theme: *t,
        view: view.clone(),
        layout: layout.clone(),
        width,
        screen_hidden,
        on_layout: Rc::new(on_layout),
    }
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use videorc_app_core::stream_manager::dashboard::{
        AudienceSnapshot, PlatformAudience, ViewerPlatformCount, ViewerSample,
    };

    /// Owner fix list 2026-12-17, item 8: "Switch scene" on the dark alert
    /// card is the dark chip glass, not the chrome primary. In dark the
    /// primary's ink is dark (its slab is light silver) and the chip glass's
    /// ink is light (its fill is dark).
    #[test]
    fn the_alert_cards_first_fix_is_dark_glass_on_the_dark_card() {
        use videorc_kit::theme::{Appearance, luminance};
        assert_eq!(PRIMARY_FIX_VARIANT, ButtonVariant::Secondary);
        for appearance in [Appearance::DARK, Appearance::DARK_INCREASE_CONTRAST] {
            let t = appearance.theme();
            assert!(
                luminance(t.chrome_fill_ink) < 0.5,
                "the primary is a light slab"
            );
            assert!(
                luminance(t.secondary_foreground) > 0.5,
                "the chip glass carries light ink on a dark fill"
            );
        }
    }

    #[test]
    fn from_dashboard_populates_chips_cells_sparklines_details_and_alert() {
        let board = LiveDashboard {
            session_id: Some("sess-1".into()),
            session: SessionState::Live,
            started_at: Some("2026-11-30T00:00:00Z".into()),
            latest_viewers: Some(ViewerSample {
                session_id: "sess-1".into(),
                platforms: vec![
                    ViewerPlatformCount {
                        platform: "twitch".into(),
                        count: 140,
                    },
                    ViewerPlatformCount {
                        platform: "youtube".into(),
                        count: 85,
                    },
                ],
                total: 225,
                at: "2026-11-30T00:15:00Z".into(),
            }),
            peak_viewers: Some(260),
            viewer_history: vec![
                ("2026-11-30T00:05:00Z".into(), 120),
                ("2026-11-30T00:10:00Z".into(), 190),
                ("2026-11-30T00:15:00Z".into(), 225),
            ],
            audience: Some(AudienceSnapshot {
                session_id: "sess-1".into(),
                platforms: vec![PlatformAudience {
                    platform: "twitch".into(),
                    metric: "followers".into(),
                    capability: "available".into(),
                    total: Some(1200),
                    delta: Some(14),
                    subscribers: Some(32),
                    ..PlatformAudience::default()
                }],
                updated_at: "2026-11-30T00:15:00Z".into(),
            }),
            chat_totals: Some(SessionChatTotals::Available {
                session_id: "sess-1".into(),
                revision: 4,
                message_count: 88,
                chatters: 29,
                follows: 14,
                supporters: 5,
                bits: 500,
                raids: 1,
                platforms: vec!["twitch".into(), "youtube".into()],
                tips: vec![TipTotal {
                    currency: "USD".into(),
                    amount_micros: 15_500_000,
                }],
            }),
            alerts: vec![json!({
                "id": "alert-1",
                "check": "bitrate-floor",
                "severity": "warning",
                "state": "open",
                "since": "2026-11-30T00:14:00Z",
                "title": "Bitrate dropped",
                "detail": "Upload fell below target.",
                "source": "desktop",
                "fixes": [
                    { "kind": "open-health", "label": "Open Health" }
                ]
            })],
            ..LiveDashboard::default()
        };
        let now = parse_time("2026-11-30T00:15:05Z")
            .unwrap()
            .timestamp_millis();
        // 22 messages in the last minute; 88 this stream.
        let view = StatsView::from_dashboard(&board, &StreamFollows::default(), 22, now);
        assert_eq!(view.chip, SessionChip::OnAir);
        assert_eq!(
            view.alert.as_ref().map(|a| a.card.title.as_str()),
            Some("Bitrate dropped")
        );
        assert_eq!(
            view.alert.as_ref().map(|a| a.chip_label.as_str()),
            Some("Connection too slow")
        );
        assert_eq!(
            view.alert
                .as_ref()
                .and_then(|a| a.card.primary_fix.as_ref())
                .map(|f| f.kind.as_str()),
            Some("open-health")
        );
        let ids: Vec<&str> = view.cells.iter().map(|c| c.id).collect();
        assert_eq!(
            ids,
            vec![
                "session",
                "viewers",
                "followers",
                "supporters",
                "tips",
                "chat"
            ]
        );
        // Audit U2: every number says what it counts.
        let viewers = view.cells.iter().find(|c| c.id == "viewers").unwrap();
        assert_eq!(viewers.value, "225");
        assert_eq!(viewers.unit.as_deref(), Some("viewers"));
        assert_eq!(viewers.spark, vec![120.0, 190.0, 225.0]);
        assert!(
            viewers
                .details
                .iter()
                .any(|(k, v)| k == "Peak" && v == "260")
        );
        let tips = view.cells.iter().find(|c| c.id == "tips").unwrap();
        assert_eq!(tips.value, "$15.50");
        assert_eq!(tips.unit.as_deref(), Some("tips"));
        // The pace is the last minute, never the session's total, which
        // stays on hover.
        let chat = view.cells.iter().find(|c| c.id == "chat").unwrap();
        assert_eq!(chat.value, "22");
        assert_eq!(chat.unit.as_deref(), Some("msg/min"));
        assert_eq!(
            chat.details,
            vec![
                ("Messages in the last minute".to_string(), "22".to_string()),
                ("Messages this stream".to_string(), "88".to_string()),
                ("Chatters".to_string(), "29".to_string()),
            ]
        );
        assert_eq!(cell_description(chat), "Chat pace: 22 msg/min");
    }

    #[test]
    fn placed_stat_and_default_layout_check_respect_order_and_hidden() {
        let default = StatsLayout::default();
        assert!(is_default_layout(&default));
        let hidden = set_stat_hidden(&default, "tips", true);
        assert!(!is_default_layout(&hidden));
        let moved = placed_stat(&default, "tips", "followers", false);
        assert!(!is_default_layout(&moved));
        let tips_ix = moved.order.iter().position(|id| id == "tips").unwrap();
        let followers_ix = moved.order.iter().position(|id| id == "followers").unwrap();
        assert!(tips_ix < followers_ix);
        let moved_after = placed_stat(&default, "followers", "tips", true);
        let followers_after_ix = moved_after
            .order
            .iter()
            .position(|id| id == "followers")
            .unwrap();
        let tips_after_ix = moved_after
            .order
            .iter()
            .position(|id| id == "tips")
            .unwrap();
        assert!(followers_after_ix > tips_after_ix);
    }

    #[test]
    fn watchdog_alert_ranks_worst_oldest_skips_snoozed_and_history_clears_alert() {
        let board = LiveDashboard {
            session_id: Some("sess-2".into()),
            session: SessionState::Live,
            started_at: Some("2026-11-30T00:00:00Z".into()),
            alerts: vec![
                json!({
                    "id": "snoozed-crit",
                    "check": "mic-muted",
                    "severity": "critical",
                    "state": "snoozed",
                    "since": "2026-11-30T00:01:00Z",
                    "title": "Your microphone is muted",
                    "detail": "Snoozed",
                    "source": "desktop",
                    "fixes": []
                }),
                json!({
                    "id": "warn-old",
                    "check": "destination-down",
                    "severity": "warning",
                    "state": "open",
                    "since": "2026-11-30T00:02:00Z",
                    "title": "YouTube has been down for 0:20",
                    "detail": "Check your stream.",
                    "source": "cloud",
                    "platform": "youtube",
                    "targetId": "yt-1",
                    "fixes": [{ "kind": "reconnect-destination", "label": "Reconnect" }]
                }),
                json!({
                    "id": "crit-new",
                    "check": "program-silent",
                    "severity": "critical",
                    "state": "acknowledged",
                    "since": "2026-11-30T00:05:00Z",
                    "title": "Viewers hear nothing",
                    "detail": "Program audio is silent.",
                    "source": "desktop",
                    "fixes": [{ "kind": "open-audio", "label": "Open Audio" }]
                }),
            ],
            ..LiveDashboard::default()
        };
        let mut view = StatsView::from_dashboard(
            &board,
            &StreamFollows::default(),
            0,
            parse_time("2026-11-30T00:10:00Z")
                .unwrap()
                .timestamp_millis(),
        );
        let alert = view.alert.as_ref().expect("top alert");
        assert_eq!(alert.raw.id, "crit-new");
        assert_eq!(alert.chip_label, "Viewers hear nothing");
        assert_eq!(
            alert.card.primary_fix.as_ref().map(|f| f.kind.as_str()),
            Some("open-audio")
        );

        view.apply_history(&PastSession {
            title: "Friday stream".into(),
            started: "Nov 30, 12:00 PM".into(),
            started_at: "2026-11-30T12:00:00Z".into(),
        });
        assert_eq!(view.chip, SessionChip::History);
        assert!(view.alert.is_none());
        let session = view.cells.iter().find(|c| c.id == "session").unwrap();
        assert_eq!(session.label, "Session");
        assert_eq!(session.value, history_date("2026-11-30T12:00:00Z"));
        assert_eq!(
            session.details,
            vec![("Title".to_string(), "Friday stream".to_string())]
        );
    }

    fn audience_entry(
        platform: &str,
        metric: &str,
        capability: &str,
        total: Option<u64>,
    ) -> PlatformAudience {
        PlatformAudience {
            platform: platform.into(),
            metric: metric.into(),
            capability: capability.into(),
            total,
            delta: total.map(|_| 0),
            ..PlatformAudience::default()
        }
    }

    fn board_with(platforms: Vec<PlatformAudience>) -> LiveDashboard {
        LiveDashboard {
            session_id: Some("s".into()),
            session: SessionState::Live,
            started_at: Some("2026-12-17T10:00:00Z".into()),
            audience: Some(AudienceSnapshot {
                session_id: "s".into(),
                platforms,
                updated_at: "2026-12-17T10:30:00Z".into(),
            }),
            ..LiveDashboard::default()
        }
    }

    fn cell<'a>(view: &'a StatsView, id: &str) -> &'a StatCell {
        view.cells.iter().find(|cell| cell.id == id).unwrap()
    }

    /// Item 9 of the owner's 17 Dec list: the real total from every
    /// platform, then "+N", the follows Activity lists this stream.
    #[test]
    fn followers_show_the_real_total_then_this_streams_follows() {
        let mut youtube = audience_entry("youtube", "subscribers", "available", Some(5_600));
        youtube.delta = Some(100);
        let board = board_with(vec![
            audience_entry("x", "followers", "available", Some(1_204)),
            audience_entry("twitch", "followers", "available", Some(300)),
            youtube,
            audience_entry("kick", "followers", "delta-only", None),
        ]);
        let follows = StreamFollows {
            total: 5,
            by_platform: vec![("x".into(), 4), ("kick".into(), 1)],
        };
        let view = StatsView::from_dashboard(&board, &follows, 0, 0);
        let followers = cell(&view, "followers");
        assert_eq!(followers.value, "7,104");
        assert_eq!(followers.unit.as_deref(), Some("followers"));
        assert_eq!(followers.delta.as_deref(), Some("+5"));
        assert_eq!(
            cell_description(followers),
            "Followers: 7,104 followers, +5 this stream"
        );
        assert_eq!(
            followers.details,
            vec![
                ("X followers".into(), "1,204 · +4 this stream".into()),
                ("Twitch followers".into(), "300".into()),
                (
                    "YouTube subscribers".into(),
                    "5,600 · +100 this stream".into()
                ),
                ("Kick followers".into(), "1 new follower this stream".into()),
            ]
        );

        // No follows yet: the total alone, never "+0".
        let quiet = StatsView::from_dashboard(&board, &StreamFollows::default(), 0, 0);
        assert_eq!(cell(&quiet, "followers").delta, None);

        // Kick alone shares no total: its new followers are the reading.
        let kick = board_with(vec![audience_entry(
            "kick",
            "followers",
            "delta-only",
            None,
        )]);
        let kick_view = StatsView::from_dashboard(
            &kick,
            &StreamFollows {
                total: 2,
                by_platform: vec![("kick".into(), 2)],
            },
            0,
            0,
        );
        let kick_cell = cell(&kick_view, "followers");
        assert_eq!(kick_cell.value, "2");
        assert_eq!(kick_cell.unit.as_deref(), Some("new followers"));

        // Pending reads hold the place; nothing reporting hides the stat.
        let pending = board_with(vec![audience_entry("x", "followers", "pending", None)]);
        let pending_view = StatsView::from_dashboard(&pending, &StreamFollows::default(), 0, 0);
        assert_eq!(cell(&pending_view, "followers").value, "…");
        let none = board_with(vec![audience_entry("x", "followers", "unavailable", None)]);
        let none_view = StatsView::from_dashboard(&none, &StreamFollows::default(), 0, 0);
        assert!(none_view.cells.iter().all(|cell| cell.id != "followers"));
    }

    /// Subs and members are this stream's supporters from the chat totals,
    /// never YouTube's subscriber total.
    #[test]
    fn subs_and_members_count_this_streams_supporters() {
        let mut twitch = audience_entry("twitch", "followers", "available", Some(300));
        twitch.subscribers = Some(32);
        twitch.subscriber_points = Some(40);
        let mut board = board_with(vec![
            twitch,
            audience_entry("youtube", "subscribers", "available", Some(5_600)),
        ]);
        board.chat_totals = Some(SessionChatTotals::Available {
            session_id: "s".into(),
            revision: 1,
            message_count: 10,
            chatters: 4,
            follows: 0,
            supporters: 3,
            bits: 0,
            raids: 0,
            platforms: vec!["twitch".into(), "youtube".into()],
            tips: vec![],
        });
        let view = StatsView::from_dashboard(&board, &StreamFollows::default(), 0, 0);
        let subs = cell(&view, "supporters");
        assert_eq!(subs.value, "3");
        assert_eq!(subs.unit.as_deref(), Some("supporters"));
        assert_eq!(
            subs.details,
            vec![
                ("New this stream".into(), "3".into()),
                ("Twitch subs".into(), "32".into()),
                ("Sub points".into(), "40".into()),
            ]
        );
        assert_eq!(supporters_unit(&["youtube".into()], 1), "member");
        assert_eq!(supporters_unit(&["twitch".into()], 2), "subs");
    }

    /// Tips in different currencies were added into one dollar figure.
    #[test]
    fn tips_keep_one_total_per_currency_largest_first() {
        let tipped = |tips: &[(&str, u64)]| {
            let mut board = board_with(vec![]);
            board.chat_totals = Some(SessionChatTotals::Available {
                session_id: "s".into(),
                revision: 1,
                message_count: 10,
                chatters: 4,
                follows: 0,
                supporters: 3,
                bits: 0,
                raids: 0,
                platforms: vec!["youtube".into()],
                tips: tips
                    .iter()
                    .map(|(currency, amount_micros)| TipTotal {
                        currency: (*currency).into(),
                        amount_micros: *amount_micros,
                    })
                    .collect(),
            });
            let view = StatsView::from_dashboard(&board, &StreamFollows::default(), 0, 0);
            cell(&view, "tips").clone()
        };

        let two = tipped(&[("EUR", 4_990_000), ("USD", 15_500_000)]);
        assert_eq!(two.value, "$15.50 · €4.99");
        assert_eq!(two.unit.as_deref(), Some("tips"));
        assert_eq!(
            two.details,
            vec![
                ("USD".into(), "$15.50".into()),
                ("EUR".into(), "€4.99".into()),
            ]
        );

        // One currency that isn't the dollar was shown with a dollar sign.
        assert_eq!(tipped(&[("EUR", 1_234_000_000)]).value, "€1,234");
        assert_eq!(tipped(&[("SEK", 20_000_000)]).value, "20 SEK");

        // The bar names two; every currency is on hover.
        let many = tipped(&[
            ("USD", 5_000_000),
            ("JPY", 1_500_000_000),
            ("GBP", 2_000_000),
            ("EUR", 10_000_000),
        ]);
        assert_eq!(many.value, "¥1,500 · €10");
        assert_eq!(many.unit.as_deref(), Some("tips · 2 more currencies"));
        assert_eq!(many.details.len(), 4);
        assert_eq!(
            tipped(&[("USD", 3), ("EUR", 2), ("GBP", 1)])
                .unit
                .as_deref(),
            Some("tips · 1 more currency")
        );
    }

    /// Item 4: an hour of samples is bucketed into a fixed row of even bars,
    /// a short history sits at the right edge, and a steady count reads as
    /// steady bars.
    #[test]
    fn sparkline_samples_bucket_into_a_fixed_row_of_bars() {
        let hour: Vec<f32> = (0..120).map(|index| index as f32).collect();
        let bars = spark_bars(&hour, SPARK_BARS);
        assert_eq!(bars.len(), SPARK_BARS);
        assert!(bars.windows(2).all(|pair| pair[0] <= pair[1]), "{bars:?}");
        assert_eq!(*bars.last().unwrap(), 1.0);
        // The first run of 7 or 8 samples (0..=6) averages to 3 of 115.5.
        assert!((bars[0] - 3.0 / 115.5).abs() < 1e-4, "{}", bars[0]);

        let short = spark_bars(&[5.0, 10.0, 10.0], SPARK_BARS);
        assert_eq!(short.len(), SPARK_BARS);
        assert!(short[..SPARK_BARS - 3].iter().all(|bar| *bar == 0.0));
        assert_eq!(&short[SPARK_BARS - 3..], &[0.5, 1.0, 1.0]);

        let steady = spark_bars(&[10.0; 40], SPARK_BARS);
        assert!(steady.iter().all(|bar| *bar == 1.0));
        assert!(
            spark_bars(&[0.0, 0.0], SPARK_BARS)
                .iter()
                .all(|bar| *bar == 0.0)
        );
        assert!(spark_bars(&[1.0, 2.0], 0).is_empty());
    }

    /// `formatHistoryDate`: the day of a past session, "History" when unreadable.
    #[test]
    fn a_past_session_reads_as_its_day() {
        let noon = "2026-11-28T12:00:00Z";
        let expected = parse_time(noon)
            .unwrap()
            .with_timezone(&chrono::Local)
            .format("%b %-d")
            .to_string();
        assert_eq!(history_date(noon), expected);
        assert!(expected.starts_with("Nov 2"));
        assert_eq!(history_date("not a time"), "History");
    }

    /// The history's Session cell reads the past session's day from its
    /// stored start, never "History" for a readable one, and a take nobody
    /// named says its start once.
    #[test]
    fn a_past_session_shows_its_day_and_its_start_once() {
        let named = PastSession {
            title: "Weekly Dev Update".into(),
            started: "Nov 28, 12:00 PM".into(),
            started_at: "2026-11-28T12:00:00Z".into(),
        };
        let mut stats = StatsView::default();
        stats.apply_history(&named);
        assert_eq!(stats.chip, SessionChip::History);
        let session = stats
            .cells
            .iter()
            .find(|cell| cell.id == "session")
            .expect("the session cell");
        assert_eq!(session.label, "Session");
        assert_eq!(session.value, history_date("2026-11-28T12:00:00Z"));
        assert_ne!(session.value, "History");
        assert_eq!(
            session.details,
            vec![("Title".to_string(), "Weekly Dev Update".to_string())]
        );
        assert_eq!(named.bar_text(), "Weekly Dev Update · Nov 28, 12:00 PM");

        let automatic = PastSession {
            title: String::new(),
            ..named
        };
        let mut stats = StatsView::default();
        stats.apply_history(&automatic);
        let session = stats
            .cells
            .iter()
            .find(|cell| cell.id == "session")
            .expect("the session cell");
        assert!(session.details.is_empty());
        assert_eq!(automatic.bar_text(), "Nov 28, 12:00 PM");
    }
}
