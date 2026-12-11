//! The stats bar (P945-P951): session chip, watchdog alert chip, Clock /
//! Viewers / Followers / Subs and members / Tips / Chat pace cells from
//! [`LiveDashboard`], Wide-only sparklines, drag-reorder, right-click "Stats"
//! menu, and Hide screen's chip at the trailing edge (P950).

use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, Context, DragMoveEvent, FontWeight, IntoElement, Role, SharedString,
    Window, div, prelude::*, px,
};
use videorc_app_core::chat::view::platform_label;
use videorc_app_core::livestream::watchdog::{
    WatchdogAlert, WatchdogAlertFix, top_watchdog_alert as rank_top_watchdog_alert,
    watchdog_chip_label,
};
use videorc_app_core::stream_manager::copy::{
    HISTORY_CHIP, ON_AIR_CHIP, RECORDING_CHIP, STATS_REGION,
};
use videorc_app_core::stream_manager::dashboard::{LiveDashboard, SessionChatTotals, SessionState};
use videorc_app_core::stream_manager::format::{group_thousands, parse_time};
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
    pub spark: Vec<f32>,
    pub details: Vec<(String, String)>,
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
            chrono::Utc::now().timestamp_millis(),
        )
    }
}

impl StatsView {
    /// Map the core's [`LiveDashboard`] at `now_ms` (for the ON AIR clock).
    pub fn from_dashboard(board: &LiveDashboard, now_ms: i64) -> Self {
        let chip = SessionChip::from_session(board.session);
        let alert = top_watchdog_alert(board);
        let clock = clock_value(board, now_ms);
        let (viewers, viewer_spark, viewer_details) = viewers_value(board);
        let (followers, follower_details) = followers_value(board);
        let (subs, sub_details) = subs_value(board);
        let (tips, tip_details) = tips_value(board);
        let (pace, pace_spark, pace_details) = chat_pace_value(board);
        let by_id = [
            ("session", "Clock", clock, Vec::new(), Vec::new()),
            ("viewers", "Viewers", viewers, viewer_spark, viewer_details),
            (
                "followers",
                "Followers",
                followers,
                Vec::new(),
                follower_details,
            ),
            (
                "supporters",
                "Subs and members",
                subs,
                Vec::new(),
                sub_details,
            ),
            ("tips", "Tips", tips, Vec::new(), tip_details),
            ("chat", "Chat pace", pace, pace_spark, pace_details),
        ];
        // `statItems`: a stat with nothing measured yet isn't in the bar
        // (never a run of placeholders): viewers once counted or live,
        // followers once reported, subs and tips once the session's totals
        // arrive. The clock ("Off air") and chat pace always show.
        let totals = matches!(board.chat_totals, Some(SessionChatTotals::Available { .. }));
        let viewers_known = board.latest_viewers.is_some()
            || !board.viewer_history.is_empty()
            || matches!(board.session, SessionState::Live);
        let shows = |id: &str, value: &str| match id {
            "viewers" => viewers_known,
            "followers" => value != NO_VALUE,
            "supporters" | "tips" => totals,
            _ => true,
        };
        let cells = DEFAULT_STAT_ORDER
            .iter()
            .filter(|id| {
                by_id
                    .iter()
                    .any(|(cell_id, _, value, _, _)| cell_id == *id && shows(cell_id, value))
            })
            .filter_map(|id| {
                by_id
                    .iter()
                    .find(|(cell_id, _, _, _, _)| cell_id == id)
                    .map(|(id, label, value, spark, details)| StatCell {
                        id,
                        label,
                        value: value.clone(),
                        spark: spark.clone(),
                        details: details.clone(),
                    })
            })
            .collect();
        Self { chip, alert, cells }
    }

    /// Switch the bar into History mode (`P945`): shows the History chip,
    /// clears live watchdog alerts, and sets the session cell to the past
    /// session's date and title detail.
    #[allow(dead_code)]
    pub fn apply_history(&mut self, title: &str, started: &str) {
        self.chip = SessionChip::History;
        self.alert = None;
        if let Some(session) = self.cells.iter_mut().find(|cell| cell.id == "session") {
            // `sessionItem`'s history cell: "Session", never the live clock.
            session.label = "Session";
            session.value = started.to_string();
            session.details = if title.is_empty() {
                Vec::new()
            } else {
                vec![("Title".into(), title.to_string())]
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

fn viewers_value(board: &LiveDashboard) -> (String, Vec<f32>, Vec<(String, String)>) {
    let spark: Vec<f32> = board
        .viewer_history
        .iter()
        .map(|(_, total)| *total as f32)
        .collect();
    let value = match &board.latest_viewers {
        Some(sample) => group_thousands(sample.total as i64),
        None => NO_VALUE.into(),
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
    (value, spark, details)
}

fn followers_value(board: &LiveDashboard) -> (String, Vec<(String, String)>) {
    let Some(audience) = &board.audience else {
        return (NO_VALUE.into(), Vec::new());
    };
    let mut details = Vec::new();
    let mut delta: i64 = 0;
    let mut any_delta = false;
    for p in audience
        .platforms
        .iter()
        .filter(|p| p.metric == "followers")
    {
        if let Some(d) = p.delta {
            delta += d;
            any_delta = true;
            let formatted = if d > 0 {
                format!("+{}", group_thousands(d))
            } else if d < 0 {
                format!("−{}", group_thousands(-d))
            } else {
                "0".into()
            };
            details.push((platform_label(&p.platform).to_string(), formatted));
        } else if let Some(total) = p.total {
            details.push((
                platform_label(&p.platform).to_string(),
                group_thousands(total as i64),
            ));
        }
    }
    if !any_delta {
        return (NO_VALUE.into(), details);
    }
    let value = if delta > 0 {
        format!("+{}", group_thousands(delta))
    } else if delta < 0 {
        format!("−{}", group_thousands(-delta))
    } else {
        "0".into()
    };
    (value, details)
}

fn subs_value(board: &LiveDashboard) -> (String, Vec<(String, String)>) {
    let Some(audience) = &board.audience else {
        return (NO_VALUE.into(), Vec::new());
    };
    let mut details = Vec::new();
    let mut total: u64 = 0;
    for p in &audience.platforms {
        if let Some(count) = p
            .subscribers
            .or(p.total.filter(|_| p.metric == "subscribers"))
        {
            total += count;
            details.push((
                platform_label(&p.platform).to_string(),
                group_thousands(count as i64),
            ));
        }
    }
    let value = if total == 0 {
        NO_VALUE.into()
    } else {
        group_thousands(total as i64)
    };
    (value, details)
}

fn tips_value(board: &LiveDashboard) -> (String, Vec<(String, String)>) {
    match &board.chat_totals {
        Some(SessionChatTotals::Available { tips, .. }) if !tips.is_empty() => {
            let mut details = Vec::new();
            let mut micros: u64 = 0;
            for tip in tips {
                micros += tip.amount_micros;
                details.push((
                    tip.currency.clone(),
                    format_currency_micros(tip.amount_micros),
                ));
            }
            (format_currency_micros(micros), details)
        }
        _ => (NO_VALUE.into(), Vec::new()),
    }
}

fn format_currency_micros(micros: u64) -> String {
    let amount = micros as f64 / 1_000_000.0;
    if micros.is_multiple_of(1_000_000) {
        format!("${}", group_thousands(amount as i64))
    } else {
        format!("${amount:.2}")
    }
}

fn chat_pace_value(board: &LiveDashboard) -> (String, Vec<f32>, Vec<(String, String)>) {
    match &board.chat_totals {
        Some(SessionChatTotals::Available {
            message_count,
            chatters,
            ..
        }) => (
            group_thousands(*message_count as i64),
            Vec::new(),
            vec![
                ("Messages".into(), group_thousands(*message_count as i64)),
                ("Chatters".into(), group_thousands(*chatters as i64)),
            ],
        ),
        _ => (NO_VALUE.into(), Vec::new(), Vec::new()),
    }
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

/// A 48×16 bar sparkline (Wide only). Needs ≥2 points.
fn sparkline(id: &str, label: &str, points: &[f32], ink: gpui::Hsla) -> Option<AnyElement> {
    if points.len() < 2 {
        return None;
    }
    let min = points.iter().cloned().fold(f32::INFINITY, f32::min);
    let max = points.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let span = (max - min).max(1.0);
    let bars = points.iter().map(move |value| {
        let t = (value - min) / span;
        let height = (2.0 + t * 14.0).round();
        div()
            .w(px(3.))
            .h(px(height))
            .rounded_none()
            .bg(ink)
            .into_any_element()
    });
    Some(
        div()
            .id(SharedString::from(format!("sparkline-{id}")))
            .role(Role::Image)
            .aria_label(format!("{label} sparkline"))
            .flex_none()
            .w(px(48.))
            .h(px(16.))
            .flex()
            .items_end()
            .gap(px(1.))
            .children(bars)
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
                        row = row.child(alert_fix_button(&raw, fix, ButtonVariant::Default));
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
                    sparkline(cell.id, cell.label, &cell.spark, muted)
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
                    .aria_label(format!("{}: {}", cell.label, cell.value))
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .tabular_nums()
                            .when(cell.value == OFF_AIR || cell.value == NO_VALUE, |value| {
                                value.text_color(muted)
                            })
                            .child(cell.value),
                    )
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
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.))
                                            .text_size(px(12.))
                                            .child(div().text_color(muted).child(
                                                static_text_with_id(
                                                    SharedString::from(format!(
                                                        "stat-detail-k-{stat_id}-{ix}"
                                                    )),
                                                    row_label.clone(),
                                                ),
                                            ))
                                            .child(
                                                div()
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
        AudienceSnapshot, PlatformAudience, TipTotal, ViewerPlatformCount, ViewerSample,
    };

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
        let view = StatsView::from_dashboard(&board, now);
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
        let viewers = view.cells.iter().find(|c| c.id == "viewers").unwrap();
        assert_eq!(viewers.value, "225");
        assert_eq!(viewers.spark, vec![120.0, 190.0, 225.0]);
        assert!(
            viewers
                .details
                .iter()
                .any(|(k, v)| k == "Peak" && v == "260")
        );
        let tips = view.cells.iter().find(|c| c.id == "tips").unwrap();
        assert_eq!(tips.value, "$15.50");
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

        view.apply_history("Friday stream", "Nov 30");
        assert_eq!(view.chip, SessionChip::History);
        assert!(view.alert.is_none());
        let session = view.cells.iter().find(|c| c.id == "session").unwrap();
        assert_eq!(session.label, "Session");
        assert_eq!(session.value, "Nov 30");
        assert_eq!(
            session.details,
            vec![("Title".to_string(), "Friday stream".to_string())]
        );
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
}
