//! The activity pane (P983-P989): live rows from chat events and the
//! dashboard's destination / audience facts, with platform and kind filters
//! (plus Narrow "Filters" menu), Auto-show switch, Power-ups banner, per-row
//! overflow menu, and empty states with Twitch reconnect.

use std::sync::Arc;

use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, IntoElement, SharedString, Window, div,
    prelude::*, px,
};
use tokio::sync::watch;
use videorc_app_core::chat::LiveChat;
use videorc_app_core::chat::model::{LiveChatMessage, LiveChatProviderState};
use videorc_app_core::chat::view::platform_label;
use videorc_app_core::stream_manager::activity::{
    ActivityFilter, ActivityItem, ActivityKind, activity_items,
};
use videorc_app_core::stream_manager::dashboard::{
    AudienceSnapshot, DestinationEvent, LiveDashboard,
};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dropdown_menu::{DropdownMenu, Menu};
use videorc_kit::empty::Empty;
use videorc_kit::icon::IconName;
use videorc_kit::kebab_menu::{KEBAB_HOST, KebabMenu, KebabMenuItem, KebabReveal};
use videorc_kit::label::static_text_with_id;
use videorc_kit::platform_glyph::PlatformMark;
use videorc_kit::switch::Switch;
use videorc_kit::theme::{self, hsla};
use videorc_kit::toggle_group::{ToggleGroup, ToggleItem};

use super::layout::MEDIUM_MIN;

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
    items: Vec<ActivityItem>,
    providers: Vec<LiveChatProviderState>,
    messages: Vec<Arc<LiveChatMessage>>,
    destination_events: Vec<DestinationEvent>,
    audience: Option<AudienceSnapshot>,
    /// `None` = All.
    filter: Option<ActivityFilter>,
    /// `PlatformFilter`'s choice; `None` = All.
    platform: Option<String>,
    auto_show: bool,
}

impl ActivityPane {
    pub fn new(
        mut live_chat: watch::Receiver<LiveChat>,
        mut dashboard: watch::Receiver<LiveDashboard>,
        cx: &mut Context<Self>,
    ) -> Self {
        let chat = live_chat.borrow().clone();
        let board = dashboard.borrow().clone();
        let providers = chat.providers.clone();
        let messages: Vec<Arc<LiveChatMessage>> = chat.messages.iter().cloned().collect();
        let destination_events = board.destination_events.clone();
        let audience = board.audience.clone();
        let items = activity_items(&messages, &destination_events, audience.as_ref());
        cx.spawn(async move |this, cx| {
            loop {
                tokio::select! {
                    changed = live_chat.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let chat = live_chat.borrow().clone();
                        let alive = this.update(cx, |pane, cx| {
                            pane.providers = chat.providers.clone();
                            pane.messages = chat.messages.iter().cloned().collect();
                            pane.rebuild(cx);
                        });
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
        })
        .detach();
        Self {
            items,
            providers,
            messages,
            destination_events,
            audience,
            filter: None,
            platform: None,
            auto_show: false,
        }
    }

    /// The platforms chat reads (providers, plus any event platform), in
    /// `PlatformFilter` order.
    fn platforms(&self) -> Vec<&'static str> {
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

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.items = activity_items(
            &self.messages,
            &self.destination_events,
            self.audience.as_ref(),
        );
        cx.notify();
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
            let trigger_label = if active_filter_count > 0 {
                format!("{FILTERS_LABEL} ({active_filter_count})")
            } else {
                FILTERS_LABEL.to_string()
            };
            let trigger = Button::new("activity-narrow-filters-trigger")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Xs)
                .label(trigger_label)
                .accessibility_label(ACTIVITY_FILTERS_TRIGGER)
                .icon_end(IconName::CaretDown);
            let menu_widget = DropdownMenu::new("activity-narrow-filters-menu")
                .trigger(trigger)
                .menu(move |_, _| {
                    let mut menu = Menu::new().label("Show");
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
                .gap(px(4.))
                .child(menu_widget)
                .when(active_filter_count > 0, |row| {
                    row.child(
                        Badge::new(active_filter_count.to_string()).variant(BadgeVariant::Outline),
                    )
                })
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
                    group = group.item(ToggleItem::new(
                        filter_id(filter),
                        format!("{label} {count}"),
                    ));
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
        let named = audience.is_some_and(|a| {
            a.platforms.iter().any(|entry| {
                entry.platform == "x"
                    && entry.named_follows_since.is_some()
                    && entry.named_follows_until.is_none()
            })
        });
        notes.push(if named {
            "X doesn't share tips."
        } else {
            "X doesn't share tips. New X followers show as a count."
        });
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
    ReconnectTwitch,
    Copy,
}

fn activity_row_action_specs(item: &ActivityItem) -> Vec<(ActivityRowActionKind, &'static str)> {
    let destination = matches!(
        item.kind,
        ActivityKind::DestinationFailed | ActivityKind::DestinationRecovered
    );
    let mut actions = Vec::new();
    if item.message_id.is_some() {
        actions.push((ActivityRowActionKind::ShowOnStream, "Show on stream"));
    }
    if !destination && item.kind != ActivityKind::Announcement {
        actions.push((ActivityRowActionKind::ThankInChat, "Thank in chat"));
    }
    if item.unnamed && item.platform == "twitch" {
        actions.push((
            ActivityRowActionKind::ReconnectTwitch,
            TWITCH_RECONNECT_LABEL,
        ));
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

fn activity_row(item: &ActivityItem, muted: gpui::Hsla, border: gpui::Hsla) -> AnyElement {
    let platform = platform_label(&item.platform);
    let short = if item.short.is_empty() {
        None
    } else {
        Some(item.short.clone())
    };
    let copy_payload = copy_activity_text(item);
    let kebab_items: Vec<KebabMenuItem> = activity_row_action_specs(item)
        .into_iter()
        .map(|(kind, label)| {
            let id = match kind {
                ActivityRowActionKind::ShowOnStream => "show",
                ActivityRowActionKind::ThankInChat => "thank",
                ActivityRowActionKind::ReconnectTwitch => "follow-names",
                ActivityRowActionKind::Copy => "copy",
            };
            let copy_payload = copy_payload.clone();
            KebabMenuItem::new(id, label, move |_, app| match kind {
                ActivityRowActionKind::Copy => {
                    app.write_to_clipboard(ClipboardItem::new_string(copy_payload.clone()));
                }
                ActivityRowActionKind::ReconnectTwitch => {
                    crate::app::shell::open_destination_in_main("twitch".to_string(), app);
                }
                ActivityRowActionKind::ShowOnStream | ActivityRowActionKind::ThankInChat => {}
            })
        })
        .collect();
    let row_id = item.id.clone();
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
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(static_text_with_id(
                                    SharedString::from(format!("activity-name-{row_id}")),
                                    item.name.clone(),
                                )),
                        )
                        .child(div().text_size(px(11.)).text_color(muted).child(platform))
                        .children(short.map(|short| {
                            div()
                                .text_size(px(11.))
                                .text_color(muted)
                                .child(static_text_with_id(
                                    SharedString::from(format!("activity-short-{row_id}")),
                                    short,
                                ))
                                .into_any_element()
                        })),
                )
                .child(div().text_size(px(12.)).child(static_text_with_id(
                    SharedString::from(format!("activity-line-{row_id}")),
                    item.line.clone(),
                )))
                .children(item.message.as_ref().map(|message| {
                    div()
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(static_text_with_id(
                            SharedString::from(format!("activity-msg-{row_id}")),
                            message.clone(),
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
        let platforms = self.platforms();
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
                        let mut list = div()
                            .id(ACTIVITY_LIST)
                            .flex()
                            .flex_col()
                            .w_full()
                            .overflow_y_scroll();
                        for item in &shown {
                            list = list.child(activity_row(item, muted, border));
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

    fn sample_item(kind: ActivityKind, platform: &str, unnamed: bool) -> ActivityItem {
        ActivityItem {
            id: "item-1".into(),
            kind,
            filter: Some(ActivityFilter::Follows),
            platform: platform.into(),
            name: "ViewerOne".into(),
            line: "Followed the channel".into(),
            short: "New follow".into(),
            message: Some("Love the stream!".into()),
            at: "2026-11-30T00:05:00Z".into(),
            message_id: Some("msg-1".into()),
            gift: false,
            unnamed,
        }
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
    }

    #[test]
    fn row_actions_and_copy_text_match_electron_contract() {
        let item = sample_item(ActivityKind::Follow, "twitch", true);
        let actions: Vec<&str> = activity_row_action_specs(&item)
            .into_iter()
            .map(|(_, label)| label)
            .collect();
        assert_eq!(
            actions,
            vec![
                "Show on stream",
                "Thank in chat",
                "Reconnect Twitch",
                "Copy"
            ]
        );
        assert_eq!(
            copy_activity_text(&item),
            "ViewerOne · Followed the channel · Love the stream!"
        );

        let dest = ActivityItem {
            message_id: None,
            ..sample_item(ActivityKind::DestinationFailed, "youtube", false)
        };
        let dest_actions: Vec<&str> = activity_row_action_specs(&dest)
            .into_iter()
            .map(|(_, label)| label)
            .collect();
        assert_eq!(dest_actions, vec!["Copy"]);
    }
}
