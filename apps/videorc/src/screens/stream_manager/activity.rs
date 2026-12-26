//! The activity pane (P983-P989): live rows from chat events and the
//! dashboard's destination / audience facts, with platform and kind filters
//! (plus Narrow "Filters" menu), Auto-show switch, Power-ups banner, per-row
//! overflow menu, and empty states with Twitch reconnect.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, ClipboardItem, Context, EventEmitter, FontWeight, IntoElement, SharedString, Task,
    WeakEntity, Window, div, prelude::*, px, relative,
};
use serde_json::Value;
use tokio::sync::watch;
use videorc_app_core::chat::LiveChat;
use videorc_app_core::chat::highlight::{
    FAILURE_SHOWN_FOR, RowHighlight, RowPhase, copy as hl_copy,
    presentation as highlight_presentation,
};
use videorc_app_core::chat::highlight_driver::{self as driver, ChatHighlight};
use videorc_app_core::chat::model::{
    CommentHighlightState, LiveChatMessage, LiveChatProviderState,
};
use videorc_app_core::chat::view::platform_label;
use videorc_app_core::client::BackendEvent;
use videorc_app_core::stream_manager::activity::{
    ActivityFilter, ActivityItem, ActivityKind, activity_items, thank_you_draft,
};
use videorc_app_core::stream_manager::dashboard::{
    AudienceSnapshot, DestinationEvent, LiveDashboard,
};
use videorc_app_core::stream_manager::format::{relative_time, relative_time_changes_in};
use videorc_app_core::studio::screen_views::talk_show_room_in;
use videorc_app_core::{BackendClient, Studio};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dropdown_menu::{DropdownMenu, Menu};
use videorc_kit::empty::Empty;
use videorc_kit::icon::{IconName, icon};
use videorc_kit::kebab_menu::{KEBAB_HOST, KebabMenu, KebabMenuItem, KebabReveal};
use videorc_kit::label::static_text_with_id;
use videorc_kit::platform_glyph::PlatformMark;
use videorc_kit::switch::Switch;
use videorc_kit::tabular_nums::TabularNums;
use videorc_kit::theme::{self, hsla};
use videorc_kit::toggle_group::{ToggleGroup, ToggleItem};
use videorc_kit::tooltip::tooltip;

use super::chat::HighlightAnchor;
use super::chat_rows::moved_on;
use super::layout::MEDIUM_MIN;

const OVERLAY_LAYOUT_EVENT: &str = "overlays.layout";

/// Events emitted by [`ActivityPane`] for the Stream Manager window.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ActivityEvent {
    /// "Thank in chat" (`P988`): prefill the chat composer with this draft and focus it.
    PrefillChat(String),
}

/// Electron's empty copy (`activity-pane.tsx`).
const ACTIVITY_EMPTY: &str = "Follows, subs, gifts, tips and raids appear here as they happen.";
const ACTIVITY_FILTERED_EMPTY: &str = "Nothing matches this filter.";
const ACTIVITY_PANE: &str = "Activity";
const ACTIVITY_LIST: &str = "Activity";
const AUTO_SHOW: &str = "Auto-show";
/// The switch's name (`aria-label`).
const AUTO_SHOW_NAME: &str =
    "Automatically show new follows, subs, gifts, tips, rewards, raids and streaks on stream";
const FILTER_ACTIVITY: &str = "Filter activity";
const ACTIVITY_FILTERS_TRIGGER: &str = "Activity filters";
const FILTERS_LABEL: &str = "Filters";
const EVERYTHING_LABEL: &str = "Everything";
const EVERY_PLATFORM_LABEL: &str = "Every platform";
const TWITCH_RECONNECT_LABEL: &str = "Reconnect Twitch";
const BITS_POINTS_BANNER: &str = "Power-ups and channel points need one more Twitch permission.";
/// `PlatformFilter`'s order.
const PLATFORM_ORDER: &[&str] = &[
    "youtube",
    "twitch",
    "kick",
    "x",
    "facebook",
    "tiktok",
    "instagram",
    "custom",
];
const SHOW_FROM: &str = "Show activity from";

const FILTERS: &[(ActivityFilter, &str)] = &[
    (ActivityFilter::Follows, "Follows"),
    (ActivityFilter::Support, "Subs"),
    (ActivityFilter::Tips, "Tips"),
    (ActivityFilter::Rewards, "Rewards"),
    (ActivityFilter::Raids, "Raids"),
    (ActivityFilter::Streaks, "Streaks"),
    (ActivityFilter::Destinations, "Destinations"),
];

/// The activity pane: rows from live chat + dashboard destination events.
pub struct ActivityPane {
    studio: Option<Arc<Studio<BackendClient>>>,
    runtime: Option<tokio::runtime::Handle>,
    session_id: Option<String>,
    items: Vec<ActivityItem>,
    /// The platforms the filter offers ([`ActivityPane::platforms_now`]).
    platforms: Vec<&'static str>,
    providers: Vec<LiveChatProviderState>,
    messages: Vec<Arc<LiveChatMessage>>,
    destination_events: Vec<DestinationEvent>,
    audience: Option<AudienceSnapshot>,
    /// `None` = All.
    filter: Option<ActivityFilter>,
    /// `PlatformFilter`'s choice; `None` = All.
    platform: Option<String>,
    auto_show: bool,
    highlight: ChatHighlight,
    overlay_layout: Option<Value>,
    /// The rows' relative-time timer ([`ActivityPane::schedule_time_tick`]).
    time_tick: Option<Task<()>>,
    /// What the pane listens to. It ends with the pane: detached, each
    /// opening of the window left its listeners behind, reading every
    /// backend event until one they wanted came.
    _follows: Vec<Task<()>>,
}

impl EventEmitter<ActivityEvent> for ActivityPane {}

impl ActivityPane {
    pub fn new(
        mut live_chat: watch::Receiver<LiveChat>,
        mut dashboard: watch::Receiver<LiveDashboard>,
        cx: &mut Context<Self>,
    ) -> Self {
        let shared = cx
            .try_global::<crate::app::accounts::Shared>()
            .map(|s| (s.studio.clone(), s.runtime.clone()));
        let (studio, runtime) = match shared {
            Some((studio, runtime)) => (Some(studio), Some(runtime)),
            None => (None, None),
        };
        let chat = live_chat.borrow().clone();
        let board = dashboard.borrow().clone();
        let session_id = chat.session_id.clone();
        let providers = chat.providers.clone();
        let messages: Vec<Arc<LiveChatMessage>> = chat.messages.iter().cloned().collect();
        let destination_events = board.destination_events.clone();
        let audience = board.audience.clone();
        let items = activity_items(&messages, &destination_events);
        let mut follows = Vec::new();
        if let Some(studio) = studio.as_ref() {
            let mut events = studio.backend().subscribe();
            follows.push(cx.spawn(async move |this, cx| {
                loop {
                    let event = match events.recv().await {
                        Ok(event) => event,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                            BackendEvent::ClientLagged { skipped }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    };
                    // Only what `on_event` reads hops to the UI thread.
                    if !crate::app::backend_events::wants(
                        &event,
                        &[driver::STATUS_EVENT, OVERLAY_LAYOUT_EVENT],
                    ) {
                        continue;
                    }
                    if this
                        .update(cx, |pane, cx| pane.on_event(event, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            }));
            #[cfg(debug_assertions)]
            {
                let mut smoke_highlight = studio.smoke_chat_highlight();
                follows.push(cx.spawn(async move |this, cx| {
                    while smoke_highlight.changed().await.is_ok() {
                        let seed = smoke_highlight.borrow_and_update().clone();
                        if this
                            .update(cx, |pane, cx| pane.apply_smoke_highlight(seed, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                }));
            }
        }
        follows.push(cx.spawn(async move |this, cx| {
            loop {
                tokio::select! {
                    changed = live_chat.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let chat = live_chat.borrow().clone();
                        let alive = this.update(cx, |pane, cx| pane.apply_chat(&chat, cx));
                        if alive.is_err() {
                            break;
                        }
                    }
                    changed = dashboard.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let board = dashboard.borrow().clone();
                        let alive = this.update(cx, |pane, cx| {
                            pane.destination_events = board.destination_events.clone();
                            pane.audience = board.audience.clone();
                            pane.rebuild(cx);
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                }
            }
        }));
        let mut pane = Self {
            studio,
            runtime,
            session_id,
            items,
            platforms: Vec::new(),
            providers,
            messages,
            destination_events,
            audience,
            filter: None,
            platform: None,
            auto_show: false,
            highlight: ChatHighlight::default(),
            overlay_layout: None,
            time_tick: None,
            _follows: follows,
        };
        pane.platforms = pane.platforms_now();
        pane.read_backend(cx);
        pane.schedule_time_tick(cx);
        pane
    }

    fn on_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::Untyped { event, payload } => match event.as_str() {
                driver::STATUS_EVENT => {
                    if let Ok(state) = serde_json::from_value::<CommentHighlightState>(payload) {
                        self.highlight.status(state);
                        cx.notify();
                    }
                }
                OVERLAY_LAYOUT_EVENT => self.overlay_layout = Some(payload),
                _ => {}
            },
            BackendEvent::Ready(_)
            | BackendEvent::EventsLagged(_)
            | BackendEvent::ClientLagged { .. } => self.read_backend(cx),
            _ => {}
        }
    }

    fn read_backend(&mut self, cx: &mut Context<Self>) {
        let (Some(studio), Some(runtime)) = (self.studio.clone(), self.runtime.clone()) else {
            return;
        };
        let job = runtime.spawn(async move {
            let status = driver::read_status(&**studio.backend()).await;
            let layout = studio.overlay_layout().await.ok();
            (status, layout)
        });
        cx.spawn(async move |this, cx| {
            let Ok((status, layout)) = job.await else {
                return;
            };
            let _ = this.update(cx, |pane, cx| {
                if layout.is_some() {
                    pane.overlay_layout = layout;
                }
                if let Some(state) = status {
                    pane.highlight.authoritative(state);
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(debug_assertions)]
    fn apply_smoke_highlight(
        &mut self,
        seed: Option<videorc_app_core::studio::live_chat::SmokeChatHighlightSeed>,
        cx: &mut Context<Self>,
    ) {
        match seed {
            None => self.highlight = ChatHighlight::default(),
            Some(seed) => {
                self.highlight.state = seed.state.unwrap_or_default();
                self.highlight.applying_id = None;
                self.highlight.failure =
                    seed.failure
                        .map(|failure| videorc_app_core::chat::HighlightFailure {
                            message_id: failure.message_id,
                            reason: failure.reason,
                        });
            }
        }
        cx.notify();
    }

    fn expire_later(&self, mark: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FAILURE_SHOWN_FOR).await;
            let _ = this.update(cx, |pane, cx| {
                if pane.highlight.expire_failure(mark) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Toggle "Show on stream" / "Take off stream" for an Activity row backed
    /// by a chat message (`P988`).
    fn press_highlight(&mut self, message_id: &str, cx: &mut Context<Self>) {
        let (Some(studio), Some(runtime)) = (self.studio.clone(), self.runtime.clone()) else {
            return;
        };
        let Some(message) = self
            .messages
            .iter()
            .find(|message| message.id == message_id)
            .cloned()
        else {
            return;
        };
        let snapshot = studio.snapshot();
        let room_open = talk_show_room_in(&studio.cloud_now()).open;
        let canvas = driver::highlight_canvas(
            &snapshot.settings.capture_doc,
            room_open,
            self.overlay_layout.as_ref(),
        );
        let click = match self.highlight.click(
            &message,
            self.session_id.as_deref(),
            &canvas,
            HighlightAnchor::default().id(),
        ) {
            Ok(click) => click,
            Err(mark) => {
                self.expire_later(mark, cx);
                self.read_backend(cx);
                cx.notify();
                return;
            }
        };
        cx.notify();
        let backend = studio.backend().clone();
        let sent = click.clone();
        let job = runtime.spawn(async move {
            let outcome = driver::send(&*backend, &sent).await;
            let status = if outcome.is_err() {
                driver::read_status(&*backend).await
            } else {
                None
            };
            (outcome, status)
        });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |pane, cx| {
                if let Ok((outcome, status)) = answer {
                    if let Some(mark) =
                        pane.highlight
                            .settle(click.intent, &click.message_id, outcome)
                    {
                        pane.expire_later(mark, cx);
                    }
                    if let Some(state) = status {
                        pane.highlight.authoritative(state);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn row_highlight(&self, item: &ActivityItem) -> RowHighlight {
        let Some(message_id) = item.message_id.as_deref() else {
            return RowHighlight::default();
        };
        highlight_presentation(
            message_id,
            &self.highlight.state,
            self.highlight.applying_id.as_deref(),
            self.highlight.failure.as_ref(),
        )
    }

    /// The platforms chat reads (providers, plus any event platform), in
    /// `PlatformFilter` order.
    fn platforms_now(&self) -> Vec<&'static str> {
        PLATFORM_ORDER
            .iter()
            .copied()
            .filter(|platform| {
                self.providers.iter().any(|p| p.platform == *platform)
                    || self.messages.iter().any(|m| m.platform == *platform)
                    || self
                        .destination_events
                        .iter()
                        .any(|e| e.platform == *platform)
                    || self
                        .audience
                        .as_ref()
                        .is_some_and(|a| a.platforms.iter().any(|p| p.platform == *platform))
            })
            .collect()
    }

    /// A chat update. Most are one viewer's message, which is no row here:
    /// the pane then has nothing new to draw. Anything but new messages (a
    /// removal, a destination's state) redraws whatever the rows say: the
    /// window reads those too.
    fn apply_chat(&mut self, chat: &LiveChat, cx: &mut Context<Self>) {
        let only_new = moved_on(self.messages.iter(), &chat.messages).is_some()
            && self.providers == chat.providers
            && self.session_id == chat.session_id;
        self.session_id = chat.session_id.clone();
        self.providers = chat.providers.clone();
        self.messages = chat.messages.iter().cloned().collect();
        if self.read_rows(cx) || !only_new {
            cx.notify();
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.read_rows(cx);
        cx.notify();
    }

    /// The rows and the filter's platforms, from what the pane was last told.
    /// True when either changed. Rows that stay keep their timer.
    fn read_rows(&mut self, cx: &mut Context<Self>) -> bool {
        let items = activity_items(&self.messages, &self.destination_events);
        let platforms = self.platforms_now();
        let rows_changed = self.items != items;
        let changed = rows_changed || self.platforms != platforms;
        self.items = items;
        self.platforms = platforms;
        if rows_changed {
            self.schedule_time_tick(cx);
        }
        changed
    }

    /// One timer for the rows' "N min ago": it sleeps until the soonest
    /// row's words change (never sooner than [`TIME_TICK_FLOOR`]), redraws
    /// this pane, and sleeps again. With no row whose words can change it
    /// doesn't run at all, so the window is never redrawn on a clock.
    fn schedule_time_tick(&mut self, cx: &mut Context<Self>) {
        // Replacing the task drops (cancels) the one for the old rows.
        self.time_tick = Some(cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |pane, _| {
                    next_time_tick_ms(&pane.items, chrono::Utc::now().timestamp_millis())
                });
                let Ok(Some(next)) = next else {
                    break;
                };
                cx.background_executor()
                    .timer(Duration::from_millis(next))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
    }

    /// Clear view: empty the activity list in this window.
    pub fn clear_view(&mut self, cx: &mut Context<Self>) {
        self.messages.clear();
        self.destination_events.clear();
        self.audience = None;
        self.rebuild(cx);
    }

    fn shown(&self) -> Vec<&ActivityItem> {
        self.items
            .iter()
            .filter(|item| match self.filter {
                None => true,
                Some(want) => item.filter == Some(want),
            })
            .filter(|item| {
                self.platform
                    .as_deref()
                    .is_none_or(|platform| item.platform == platform)
            })
            .collect()
    }

    /// Kind counts for the currently selected platform (matching
    /// `activityFilterCounts(filterActivity(items, 'all', platform))`).
    fn kind_rows(&self) -> Vec<(ActivityFilter, &'static str, usize)> {
        FILTERS
            .iter()
            .map(|(filter, label)| {
                let count = self
                    .items
                    .iter()
                    .filter(|item| {
                        self.platform
                            .as_deref()
                            .is_none_or(|platform| item.platform == platform)
                    })
                    .filter(|item| item.filter == Some(*filter))
                    .count();
                (*filter, *label, count)
            })
            .filter(|(filter, _, count)| *count > 0 || self.filter == Some(*filter))
            .collect()
    }

    /// `ActivityPane`'s header: Wide/Medium inline platform + kind chips, or
    /// Narrow (<640 px) "Filters" dropdown menu, plus Auto-show with its words.
    fn filters_bar(
        &self,
        narrow: bool,
        platforms: &[&'static str],
        muted: gpui::Hsla,
        border: gpui::Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        let with_rows = self.kind_rows();
        let active_filter_count =
            usize::from(self.filter.is_some()) + usize::from(self.platform.is_some());

        let leading: AnyElement = if narrow {
            let current_filter = self.filter;
            let current_platform = self.platform.clone();
            let menu_platforms: Vec<&'static str> = platforms.to_vec();
            let this_menu = this.clone();
            let trigger = Button::new("activity-narrow-filters-trigger")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Xs)
                .label(FILTERS_LABEL)
                .accessibility_label(ACTIVITY_FILTERS_TRIGGER)
                .when(active_filter_count > 0, |btn| {
                    btn.child(
                        Badge::new(active_filter_count.to_string()).variant(BadgeVariant::Outline),
                    )
                })
                .icon_end(IconName::CaretDown);
            let menu_widget = DropdownMenu::new("activity-narrow-filters-menu")
                .trigger(trigger)
                .menu(move |_, _| {
                    let mut menu = Menu::new().width(208.0).tabular_nums().label("Show");
                    let this_all = this_menu.clone();
                    menu = menu.radio(EVERYTHING_LABEL, current_filter.is_none(), move |_, app| {
                        let _ = this_all.update(app, |pane, cx| {
                            pane.filter = None;
                            cx.notify();
                        });
                    });
                    for &(filter, label, count) in &with_rows {
                        let this_kind = this_menu.clone();
                        menu = menu.radio(
                            format!("{label} {count}"),
                            current_filter == Some(filter),
                            move |_, app| {
                                let _ = this_kind.update(app, |pane, cx| {
                                    pane.filter = Some(filter);
                                    cx.notify();
                                });
                            },
                        );
                    }
                    if menu_platforms.len() > 1 {
                        let this_any = this_menu.clone();
                        menu = menu.separator().label(SHOW_FROM).radio(
                            EVERY_PLATFORM_LABEL,
                            current_platform.is_none(),
                            move |_, app| {
                                let _ = this_any.update(app, |pane, cx| {
                                    pane.platform = None;
                                    cx.notify();
                                });
                            },
                        );
                        for &platform in &menu_platforms {
                            let this_plat = this_menu.clone();
                            menu = menu.radio(
                                platform_label(platform),
                                current_platform.as_deref() == Some(platform),
                                move |_, app| {
                                    let _ = this_plat.update(app, |pane, cx| {
                                        pane.platform = Some(platform.to_string());
                                        cx.notify();
                                    });
                                },
                            );
                        }
                    }
                    menu
                });
            div()
                .flex()
                .flex_1()
                .min_w(px(0.))
                .items_center()
                .child(menu_widget)
                .into_any_element()
        } else {
            let platform_group = (platforms.len() > 1).then(|| {
                let mut group = ToggleGroup::new("activity-platform-filter")
                    .xs(true)
                    .accessibility_label(SHOW_FROM)
                    .item(ToggleItem::new("all", "All"))
                    .value(vec![SharedString::from(
                        self.platform.clone().unwrap_or_else(|| "all".into()),
                    )])
                    .on_change({
                        let this = this.clone();
                        move |values, _, app| {
                            let next = values.first().map(|v| v.to_string()).filter(|v| v != "all");
                            let _ = this.update(app, |pane, cx| {
                                pane.platform = next;
                                cx.notify();
                            });
                        }
                    });
                for &platform in platforms {
                    group = group.item(
                        ToggleItem::new(platform, platform_label(platform))
                            .child(
                                PlatformMark::new(chat_platform(platform))
                                    .id(SharedString::from(format!(
                                        "activity-filter-mark-{platform}"
                                    )))
                                    .size(20.),
                            )
                            .chip(true),
                    );
                }
                group
            });
            let kinds = (!with_rows.is_empty()).then(|| {
                let mut group = ToggleGroup::new("activity-kind-filters")
                    .xs(true)
                    .accessibility_label(FILTER_ACTIVITY)
                    .value(
                        self.filter
                            .map(|filter| vec![SharedString::from(filter_id(filter))])
                            .unwrap_or_default(),
                    )
                    .on_change({
                        let this = this.clone();
                        move |values, _, app| {
                            let next = values.first().map(|v| v.as_ref()).and_then(parse_filter);
                            let _ = this.update(app, |pane, cx| {
                                pane.filter = next;
                                cx.notify();
                            });
                        }
                    });
                for (filter, label, count) in with_rows {
                    group = group.item(
                        ToggleItem::new(filter_id(filter), format!("{label} {count}"))
                            .tabular_nums(),
                    );
                }
                group
            });
            div()
                .flex()
                .flex_1()
                .min_w(px(0.))
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .children(platform_group)
                .children(kinds)
                .into_any_element()
        };

        let auto_show = self.auto_show;
        div()
            .id("activity-filters")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .py(px(6.))
            .border_b_1()
            .border_color(border)
            .child(leading)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(static_text_with_id("activity-auto-show-label", AUTO_SHOW))
                    .child(
                        Switch::new("activity-auto-show")
                            .small(true)
                            .accessibility_label(AUTO_SHOW_NAME)
                            .checked(auto_show)
                            .on_change(move |value, _, app| {
                                let _ = this.update(app, |pane, cx| {
                                    pane.auto_show = value;
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .into_any_element()
    }

    /// `activityCapabilityNote`: what this stream's platforms don't share.
    fn capability_note(&self, platforms: &[&'static str]) -> Option<String> {
        activity_capability_note(platforms, self.audience.as_ref())
    }
}

/// The time tick never wakes more often than this, however many rows cross
/// a minute at different moments: a label is at most this late.
const TIME_TICK_FLOOR: Duration = Duration::from_secs(5);

/// Milliseconds until the soonest row's relative time changes (a little
/// after, so the new words are already true), floored at
/// [`TIME_TICK_FLOOR`]; none when no row's words will change.
fn next_time_tick_ms(items: &[ActivityItem], now_ms: i64) -> Option<u64> {
    let soonest = items
        .iter()
        .filter_map(|item| relative_time_changes_in(&item.at, now_ms))
        .min()?;
    let floor = TIME_TICK_FLOOR.as_millis() as u64;
    Some((soonest.max(0) as u64 + 50).max(floor))
}

/// Twitch counts followers without naming them until the account allows the
/// follow permission (plan 071, S2).
fn twitch_needs_follow_names(platforms: &[&str], audience: Option<&AudienceSnapshot>) -> bool {
    platforms.contains(&"twitch")
        && audience.is_some_and(|a| {
            a.platforms
                .iter()
                .any(|entry| entry.platform == "twitch" && entry.audience_scopes == Some(false))
        })
}

/// Twitch sends Power-ups and channel point redemptions only once the account
/// allows them (plan 162, P987).
fn twitch_needs_bits_points(platforms: &[&str], audience: Option<&AudienceSnapshot>) -> bool {
    platforms.contains(&"twitch")
        && audience.is_some_and(|a| {
            a.platforms
                .iter()
                .any(|entry| entry.platform == "twitch" && entry.bits_points_scopes == Some(false))
        })
}

fn activity_capability_note(
    platforms: &[&str],
    audience: Option<&AudienceSnapshot>,
) -> Option<String> {
    let mut notes: Vec<&str> = Vec::new();
    if platforms.contains(&"x") {
        notes.push("X doesn't share tips.");
    }
    if platforms.contains(&"kick") {
        notes.push("Kick shows each new follow but doesn't share a follower total.");
    }
    if twitch_needs_follow_names(platforms, audience) {
        notes.push("Twitch names each follower once you allow it.");
    }
    if platforms
        .iter()
        .any(|p| matches!(*p, "facebook" | "tiktok" | "instagram" | "custom"))
    {
        notes.push(
            "Facebook with a stream key, TikTok, Instagram and custom RTMP don't share comments or viewers.",
        );
    }
    (!notes.is_empty()).then(|| notes.join(" "))
}

/// Copy payload for an Activity row (`activity-pane.tsx:239`).
fn copy_activity_text(item: &ActivityItem) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if !item.name.is_empty() {
        parts.push(item.name.as_str());
    }
    if !item.line.is_empty() {
        parts.push(item.line.as_str());
    }
    if let Some(message) = item.message.as_deref().filter(|m| !m.is_empty()) {
        parts.push(message);
    }
    parts.join(" · ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivityRowActionKind {
    ShowOnStream,
    ThankInChat,
    Copy,
}

fn activity_row_action_specs(
    item: &ActivityItem,
    phase: RowPhase,
) -> Vec<(ActivityRowActionKind, &'static str)> {
    let destination = matches!(
        item.kind,
        ActivityKind::DestinationFailed | ActivityKind::DestinationRecovered
    );
    let mut actions = Vec::new();
    if item.message_id.is_some() {
        let label = if phase == RowPhase::Live {
            "Take off stream"
        } else {
            "Show on stream"
        };
        actions.push((ActivityRowActionKind::ShowOnStream, label));
    }
    if !destination && item.kind != ActivityKind::Announcement {
        actions.push((ActivityRowActionKind::ThankInChat, "Thank in chat"));
    }
    actions.push((ActivityRowActionKind::Copy, "Copy"));
    actions
}

/// `ChatPlatformIcon`'s platform: the backend's id, anything else custom.
fn chat_platform(platform: &str) -> videorc_kit::ChatPlatform {
    use videorc_kit::ChatPlatform;
    match platform {
        "youtube" => ChatPlatform::Youtube,
        "twitch" => ChatPlatform::Twitch,
        "kick" => ChatPlatform::Kick,
        "x" => ChatPlatform::X,
        "facebook" => ChatPlatform::Facebook,
        "tiktok" => ChatPlatform::Tiktok,
        "instagram" => ChatPlatform::Instagram,
        _ => ChatPlatform::Custom,
    }
}

fn filter_id(filter: ActivityFilter) -> &'static str {
    match filter {
        ActivityFilter::Follows => "follows",
        ActivityFilter::Support => "support",
        ActivityFilter::Tips => "tips",
        ActivityFilter::Rewards => "rewards",
        ActivityFilter::Raids => "raids",
        ActivityFilter::Streaks => "streaks",
        ActivityFilter::Destinations => "destinations",
    }
}

fn parse_filter(id: &str) -> Option<ActivityFilter> {
    match id {
        "follows" => Some(ActivityFilter::Follows),
        "support" => Some(ActivityFilter::Support),
        "tips" => Some(ActivityFilter::Tips),
        "rewards" => Some(ActivityFilter::Rewards),
        "raids" => Some(ActivityFilter::Raids),
        "streaks" => Some(ActivityFilter::Streaks),
        "destinations" => Some(ActivityFilter::Destinations),
        _ => None,
    }
}

/// Where a row's sentence goes. The short fact ("Hydrate the Orc · 500 Orc
/// Gold") is the row's one line; its sentence ("Redeemed Hydrate the Orc ·
/// 500 Orc Gold") says the same thing again, so it is the fact's tooltip
/// and never a second line (coordinator call, owner list item 5). A row
/// with no short fact shows its sentence under the name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RowTextLayout {
    body: Option<String>,
    hint: Option<String>,
}

fn row_text_layout(item: &ActivityItem) -> RowTextLayout {
    if item.short.is_empty() {
        return RowTextLayout {
            body: (!item.line.is_empty()).then(|| item.line.clone()),
            hint: None,
        };
    }
    RowTextLayout {
        body: None,
        hint: (item.line != item.short && !item.line.is_empty()).then(|| item.line.clone()),
    }
}

/// The row's words for assistive tech: who, the whole sentence, when, and
/// where.
fn row_words(item: &ActivityItem, time: &str) -> String {
    let mut words = vec![item.name.as_str()];
    if !item.line.is_empty() {
        words.push(item.line.as_str());
    }
    if !time.is_empty() {
        words.push(time);
    }
    words.push(platform_label(&item.platform));
    words.join(", ")
}

fn activity_row(
    item: &ActivityItem,
    highlight: &RowHighlight,
    pane: WeakEntity<ActivityPane>,
    now_ms: i64,
    muted: gpui::Hsla,
    border: gpui::Hsla,
    on_stream_fill: gpui::Hsla,
) -> AnyElement {
    let short = if item.short.is_empty() {
        None
    } else {
        Some(item.short.clone())
    };
    let copy_payload = copy_activity_text(item);
    let thank_draft = thank_you_draft(item);
    let message_id = item.message_id.clone();
    let phase = highlight.phase;
    let kebab_items: Vec<KebabMenuItem> = activity_row_action_specs(item, phase)
        .into_iter()
        .map(|(kind, label)| {
            let (id, icon_name) = match kind {
                ActivityRowActionKind::ShowOnStream => ("show", IconName::Broadcast),
                ActivityRowActionKind::ThankInChat => ("thank", IconName::PaperPlaneRight),
                ActivityRowActionKind::Copy => ("copy", IconName::Copy),
            };
            let copy_payload = copy_payload.clone();
            let thank_draft = thank_draft.clone();
            let message_id = message_id.clone();
            let pane = pane.clone();
            let disabled =
                kind == ActivityRowActionKind::ShowOnStream && phase == RowPhase::Applying;
            KebabMenuItem::new(id, label, move |_, app| match kind {
                ActivityRowActionKind::Copy => {
                    app.write_to_clipboard(ClipboardItem::new_string(copy_payload.clone()));
                }
                ActivityRowActionKind::ShowOnStream => {
                    if let Some(msg_id) = message_id.as_deref() {
                        let _ = pane.update(app, |pane, cx| pane.press_highlight(msg_id, cx));
                    }
                }
                ActivityRowActionKind::ThankInChat => {
                    if !thank_draft.is_empty() {
                        let _ = pane.update(app, |_, cx| {
                            cx.emit(ActivityEvent::PrefillChat(thank_draft.clone()));
                        });
                    }
                }
            })
            .icon(move |color| icon(icon_name, 14., color))
            .disabled(disabled)
        })
        .collect();
    let status_badge: Option<AnyElement> = match phase {
        RowPhase::Live => Some(
            Badge::new(hl_copy::ON_STREAM)
                .variant(BadgeVariant::Success)
                .into_any_element(),
        ),
        RowPhase::Applying => Some(
            Badge::new(hl_copy::APPLYING)
                .variant(BadgeVariant::Outline)
                .into_any_element(),
        ),
        RowPhase::Failed => Some(
            Badge::new(hl_copy::FAILED)
                .variant(BadgeVariant::Destructive)
                .into_any_element(),
        ),
        RowPhase::Idle => None,
    };
    let failure_reason = (phase == RowPhase::Failed)
        .then(|| highlight.reason.clone())
        .flatten();
    let row_id = item.id.clone();
    let layout = row_text_layout(item);
    let time = relative_time(&item.at, now_ms);
    div()
        .id(SharedString::from(format!("activity-{row_id}")))
        .group(KEBAB_HOST)
        .w_full()
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(12.))
        .py(px(8.))
        .border_b_1()
        .border_color(border)
        .aria_label(row_words(item, &time))
        // On stream: the kit's muted fill, as in chat (owner fix list,
        // 2026-12-17).
        .when(phase == RowPhase::Live, |row| row.bg(on_stream_fill))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    // Facts, not sentences (`ActivityRow`): who and the short
                    // fact on one line, the time, then the platform mark
                    // closing the line on the far right (plan 165).
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .min_w(px(0.))
                        .child(
                            div()
                                .flex_none()
                                .max_w(relative(0.6))
                                .truncate()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(static_text_with_id(
                                    SharedString::from(format!("activity-name-{row_id}")),
                                    item.name.clone(),
                                )),
                        )
                        .children(short.map(|short| {
                            let hint = layout.hint.clone();
                            div()
                                .id(SharedString::from(format!("activity-fact-{row_id}")))
                                .min_w(px(0.))
                                .truncate()
                                .text_size(px(12.))
                                .text_color(muted)
                                .when_some(hint, |fact, hint| fact.tooltip(tooltip(hint)))
                                .child(static_text_with_id(
                                    SharedString::from(format!("activity-short-{row_id}")),
                                    short,
                                ))
                                .into_any_element()
                        }))
                        .children(status_badge)
                        .child(div().flex_1())
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(muted)
                                .tabular_nums()
                                .child(static_text_with_id(
                                    SharedString::from(format!("activity-time-{row_id}")),
                                    time,
                                )),
                        )
                        .child(
                            div().flex_none().child(
                                PlatformMark::new(chat_platform(&item.platform))
                                    .id(SharedString::from(format!("activity-mark-{row_id}")))
                                    .size(20.),
                            ),
                        ),
                )
                .children(layout.body.map(|line| {
                    div()
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(static_text_with_id(
                            SharedString::from(format!("activity-line-{row_id}")),
                            line,
                        ))
                }))
                .children(item.message.as_ref().map(|message| {
                    div()
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(static_text_with_id(
                            SharedString::from(format!("activity-msg-{row_id}")),
                            message.clone(),
                        ))
                        .into_any_element()
                }))
                .children(failure_reason.map(|reason| {
                    div()
                        .text_size(px(11.))
                        .text_color(muted)
                        .child(static_text_with_id(
                            SharedString::from(format!("activity-hl-error-{row_id}")),
                            reason,
                        ))
                        .into_any_element()
                })),
        )
        .child(
            KebabMenu::new(
                SharedString::from(format!("activity-row-menu-{row_id}")),
                kebab_items,
            )
            .label(format!("Actions for {}", item.name))
            .reveal(KebabReveal::Hover),
        )
        .into_any_element()
}

impl Render for ActivityPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::resolve(None, window, cx);
        let muted = hsla(t.muted_foreground);
        let border = hsla(t.border);
        let narrow = f32::from(window.viewport_size().width) < MEDIUM_MIN;
        let platforms = self.platforms.clone();
        let shown = self.shown();
        let filtering = self.filter.is_some() || self.platform.is_some();
        let needs_bits_points = twitch_needs_bits_points(&platforms, self.audience.as_ref());
        let needs_follow_names = twitch_needs_follow_names(&platforms, self.audience.as_ref());
        let empty: String = if filtering {
            ACTIVITY_FILTERED_EMPTY.into()
        } else {
            match self.capability_note(&platforms) {
                Some(note) => format!("{ACTIVITY_EMPTY} {note}"),
                None => ACTIVITY_EMPTY.into(),
            }
        };
        div()
            .id("activity-pane")
            .size_full()
            .flex()
            .flex_col()
            .aria_label(ACTIVITY_PANE)
            .child(self.filters_bar(narrow, &platforms, muted, border, cx))
            .when(needs_bits_points, |pane| {
                pane.child(
                    div()
                        .id("activity-bits-points")
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(6.))
                        .border_b_1()
                        .border_color(border)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(12.))
                                .text_color(muted)
                                .child(static_text_with_id(
                                    "activity-bits-points-text",
                                    BITS_POINTS_BANNER,
                                )),
                        )
                        .child(
                            div().flex_none().child(
                                Button::new("activity-bits-points-reconnect")
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Xs)
                                    .label(TWITCH_RECONNECT_LABEL)
                                    .on_click(|_, _, app| {
                                        crate::app::shell::open_destination_in_main(
                                            "twitch".to_string(),
                                            app,
                                        );
                                    }),
                            ),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .when(shown.is_empty(), |body| {
                        let mut empty_view = Empty::new().description(empty.clone());
                        if needs_follow_names {
                            empty_view = empty_view.child(
                                Button::new("activity-follow-names-reconnect")
                                    .variant(ButtonVariant::Outline)
                                    .label(TWITCH_RECONNECT_LABEL)
                                    .on_click(|_, _, app| {
                                        crate::app::shell::open_destination_in_main(
                                            "twitch".to_string(),
                                            app,
                                        );
                                    }),
                            );
                        }
                        body.items_center().justify_center().px(px(16.)).child(
                            div()
                                .id("activity-empty")
                                .aria_label(empty)
                                .flex()
                                .flex_col()
                                .items_center()
                                .child(empty_view),
                        )
                    })
                    .when(!shown.is_empty(), |body| {
                        let pane = cx.entity().downgrade();
                        let now_ms = chrono::Utc::now().timestamp_millis();
                        let mut list = div()
                            .id(ACTIVITY_LIST)
                            .flex()
                            .flex_col()
                            .w_full()
                            .overflow_y_scroll();
                        for item in &shown {
                            let highlight = self.row_highlight(item);
                            list = list.child(activity_row(
                                item,
                                &highlight,
                                pane.clone(),
                                now_ms,
                                muted,
                                border,
                                hsla(t.muted),
                            ));
                        }
                        body.child(list)
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_app_core::stream_manager::dashboard::PlatformAudience;

    fn sample_item(kind: ActivityKind, platform: &str) -> ActivityItem {
        ActivityItem {
            id: "item-1".into(),
            kind,
            filter: Some(ActivityFilter::Follows),
            platform: platform.into(),
            name: "ViewerOne".into(),
            handle: None,
            streak: None,
            line: "Followed the channel".into(),
            short: "New follow".into(),
            message: Some("Love the stream!".into()),
            at: "2026-11-30T00:05:00Z".into(),
            message_id: Some("msg-1".into()),
            gift: false,
        }
    }

    /// Item 5: a redeem says its reward and cost once; the sentence that
    /// repeats them is the fact's tooltip.
    #[test]
    fn a_row_says_its_fact_once() {
        let redeem = ActivityItem {
            kind: ActivityKind::Redemption,
            short: "Hydrate the Orc · 500 Orc Gold".into(),
            line: "Redeemed Hydrate the Orc · 500 Orc Gold".into(),
            ..sample_item(ActivityKind::Redemption, "twitch")
        };
        assert_eq!(
            row_text_layout(&redeem),
            RowTextLayout {
                body: None,
                hint: Some("Redeemed Hydrate the Orc · 500 Orc Gold".into()),
            }
        );
        let same = ActivityItem {
            short: "Announcement".into(),
            line: "Announcement".into(),
            ..sample_item(ActivityKind::Announcement, "twitch")
        };
        assert_eq!(row_text_layout(&same).hint, None);
        assert_eq!(
            row_words(&redeem, "2 min ago"),
            "ViewerOne, Redeemed Hydrate the Orc · 500 Orc Gold, 2 min ago, Twitch"
        );
    }

    /// The relative-time timer sleeps until the soonest row's words change,
    /// never sooner than its floor, and not at all with no rows.
    #[test]
    fn the_time_tick_sleeps_until_the_soonest_label_changes() {
        let at = |at: &str| ActivityItem {
            at: at.into(),
            ..sample_item(ActivityKind::Follow, "twitch")
        };
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-17T10:00:30Z")
            .unwrap()
            .timestamp_millis();
        // 30 s old: "just now" turns into "1 min ago" in 30 s.
        assert_eq!(
            next_time_tick_ms(&[at("2026-12-17T10:00:00Z")], now),
            Some(30_050)
        );
        // A row about to cross is floored, so many rows can't spin the timer.
        assert_eq!(
            next_time_tick_ms(
                &[at("2026-12-17T09:59:31Z"), at("2026-12-17T10:00:00Z")],
                now
            ),
            Some(5_000)
        );
        assert_eq!(next_time_tick_ms(&[], now), None);
        assert_eq!(next_time_tick_ms(&[at("not a time")], now), None);
    }

    #[test]
    fn twitch_scope_helpers_match_electron_conditions() {
        let audience = AudienceSnapshot {
            session_id: "sess-1".into(),
            platforms: vec![PlatformAudience {
                platform: "twitch".into(),
                audience_scopes: Some(false),
                bits_points_scopes: Some(false),
                ..PlatformAudience::default()
            }],
            updated_at: "2026-11-30T00:00:00Z".into(),
        };
        assert!(twitch_needs_follow_names(&["twitch"], Some(&audience)));
        assert!(twitch_needs_bits_points(&["twitch"], Some(&audience)));
        assert!(!twitch_needs_follow_names(&["youtube"], Some(&audience)));
        assert!(!twitch_needs_bits_points(&["youtube"], Some(&audience)));
        let note = activity_capability_note(&["twitch"], Some(&audience)).unwrap();
        assert!(note.contains("Twitch names each follower once you allow it."));
        assert_eq!(
            activity_capability_note(&["x"], None).as_deref(),
            Some("X doesn't share tips.")
        );
    }

    #[test]
    fn row_actions_and_copy_text_match_electron_contract() {
        let item = sample_item(ActivityKind::Follow, "twitch");
        let actions: Vec<&str> = activity_row_action_specs(&item, RowPhase::Idle)
            .into_iter()
            .map(|(_, label)| label)
            .collect();
        assert_eq!(actions, vec!["Show on stream", "Thank in chat", "Copy"]);
        let live_actions: Vec<&str> = activity_row_action_specs(&item, RowPhase::Live)
            .into_iter()
            .map(|(_, label)| label)
            .collect();
        assert_eq!(live_actions[0], "Take off stream");
        assert_eq!(
            copy_activity_text(&item),
            "ViewerOne · Followed the channel · Love the stream!"
        );

        let dest = ActivityItem {
            message_id: None,
            ..sample_item(ActivityKind::DestinationFailed, "youtube")
        };
        let dest_actions: Vec<&str> = activity_row_action_specs(&dest, RowPhase::Idle)
            .into_iter()
            .map(|(_, label)| label)
            .collect();
        assert_eq!(dest_actions, vec!["Copy"]);
    }

    /// A viewer's message is no row here: it redrew the window all the same
    /// before W207. What the pane or the window around it says still does.
    #[gpui::test]
    fn only_what_the_pane_shows_redraws_it(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        let runtime = crate::test_backend::runtime();
        let _entered = runtime.enter();
        cx.update(videorc_kit::init);
        let (_backend, studio) = crate::test_backend::studio_alone();
        let made = studio.clone();
        let (pane, window) = cx.add_window_view(move |_, cx| {
            ActivityPane::new(made.live_chat(), made.dashboard(), cx)
        });
        let redraws = std::rc::Rc::new(std::cell::Cell::new(0));
        window.update(|_, cx| {
            let redraws = redraws.clone();
            cx.observe(&pane, move |_, _| redraws.set(redraws.get() + 1))
                .detach();
        });
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let say = |id: usize, extra: Value| {
            let mut message = json!({
                "id": format!("m{id}"),
                "platform": "twitch",
                "sessionId": "s",
                "authorName": "Ada",
                "messageText": "hello",
                "eventType": "message",
                "receivedAt": now,
            });
            for (key, value) in extra.as_object().unwrap() {
                message[key] = value.clone();
            }
            ("liveChat.message", message)
        };
        let land = |(event, payload): (&str, Value)| {
            let event = BackendEvent::Untyped {
                event: event.into(),
                payload,
            };
            crate::test_backend::land(&studio, event);
            window.run_until_parked();
            redraws.replace(0)
        };
        land((
            "liveChat.snapshot",
            json!({ "sessionId": "s", "providers": [], "messages": [] }),
        ));
        land(say(1, json!({})));
        assert_eq!(land(say(2, json!({}))), 0);
        let follow = json!({ "eventType": "follow", "details": { "kind": "follow" } });
        assert_eq!(land(say(3, follow)), 1);
        assert_eq!(land(say(4, json!({}))), 0);
        // Its platform joins the filter.
        assert_eq!(land(say(5, json!({ "platform": "kick" }))), 1);
        // Neither is a row, but the status bar and Sidekick's cards read them.
        let removed = json!({ "isDeleted": true, "eventType": "deleted" });
        assert_eq!(land(say(4, removed)), 1);
        let provider = json!({
            "id": "tw", "platform": "twitch", "state": "connected",
            "read": "ready", "write": "ready", "message": ""
        });
        assert_eq!(land(("liveChat.providerStatus", provider)), 1);
        assert_eq!(land(say(6, json!({}))), 0);
        assert_eq!(
            pane.read_with(window, |pane, _| (pane.items.len(), pane.messages.len())),
            (1, 6)
        );
        // The follow's "just now" still turns into "1 min ago".
        window.executor().advance_clock(Duration::from_secs(61));
        window.run_until_parked();
        assert!(redraws.get() >= 1);
    }
}
