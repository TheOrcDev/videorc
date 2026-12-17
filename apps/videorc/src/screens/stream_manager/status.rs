//! The status bar (P1007-P1013): per-platform chat state, the Hidden from
//! your stream footer, and the Stream Manager's own controls: Search,
//! Sidekick, Hide screen, Keep on top, Hide from stream and Highlight
//! position, with the Narrow (<640 px) ⋯ menu holding the same six and the
//! stats bar's show and hide choices. Nothing else sits here (owner fix
//! list, 2026-12-17): clips, banners, sounds, chat commands, the Preview and
//! notifications live in the Studio.

use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, ClickEvent, FontWeight, IntoElement, Role, SharedString, Window, div,
    prelude::*, px,
};
use videorc_app_core::chat::model::LiveChatProviderState;
use videorc_app_core::chat::view::platform_label;
use videorc_app_core::desktop::capture_protection::HideMethod;
use videorc_app_core::stream_manager::copy::{
    CAPTURE_PROTECTION_UNSUPPORTED, HIDDEN_FROM_STREAM_FOOTER, HIDE_FROM_STREAM,
    HIGHLIGHT_POSITION, MORE_ACTIONS, SHOW_HIGHLIGHTS_IN, hide_from_stream_hint,
};
use videorc_app_core::stream_manager::send::{chat_state_label, waiting_provider_message};
use videorc_app_core::studio::families::StatsLayout;
use videorc_app_core::studio::sources::copy::{HIDE_SCREEN, SHOW_SCREEN};
use videorc_kit::{
    button::{Button, ButtonSize, ButtonVariant},
    dropdown_menu::{DropdownMenu, Menu, MenuItem, MenuShortcut},
    hover_card::HoverCard,
    icon::{IconName, icon},
    label::static_text_with_id,
    pin_window_button::{PIN_WINDOW_LABEL, PinWindowButton},
    platform_glyph::PlatformMark,
    shortcut_keys::ShortcutKeys,
    status_bar::{ACTION_ICON, StatusBar, StatusBarHint},
    status_bar_action::StatusBarAction,
    status_dot::{StatusDot, StatusTone},
    theme::hsla,
    tokens::Theme,
};

use super::layout::{Tier, wide_labels};

type ToggleClickAction = Rc<dyn Fn(bool, &ClickEvent, &mut Window, &mut App)>;
type ScreenAction = Rc<dyn Fn(bool, &mut Window, &mut App)>;
type AnchorAction = Rc<dyn Fn(super::chat::HighlightAnchor, &mut Window, &mut App)>;
type StatsLayoutAction = Rc<dyn Fn(StatsLayout, &mut App)>;

const SHOW_OR_HIDE_STATS: &str = "Show or hide stats";
const SEARCH: &str = "Search";
const SEARCH_CHAT: &str = "Search chat";
const SIDEKICK: &str = "Sidekick";

/// Room the chat states' clip leaves around each status dot, so its glow
/// fades out instead of ending at a hard edge: the dot's 8 px glow (kit
/// `badge::dot`, a blur of 8 that is visible for about 8 px) and its 2 px
/// halo, rounded up. Above and below it is taken back with a negative
/// margin, so the bar's height does not change; on the right it is real
/// room after the last dot.
const GLOW_ROOM: f32 = 10.0;

/// Synthetic keyboard click for Narrow menu checkboxes that forward to
/// `status_bar`'s `on_pin` / `on_hide` callbacks without changing `status_bar`'s signature.
fn menu_toggle_click_event() -> ClickEvent {
    ClickEvent::Keyboard(gpui::KeyboardClickEvent {
        button: gpui::KeyboardButton::Enter,
        bounds: Default::default(),
    })
}

const HIDE_SCREEN_HINT: &str =
    "Cover your screen with a frosted picture on the recording and every stream";
const SHOW_SCREEN_HINT: &str = "Show your screen to viewers again";

/// A status bar action's 14 px icon (`StatusBarAction`'s `icon`): muted,
/// in the foreground while its toggle is on, as Keep on top's pin.
fn action_icon(t: &Theme, name: IconName, on: bool) -> gpui::Svg {
    icon(
        name,
        ACTION_ICON,
        hsla(if on { t.foreground } else { t.muted_foreground }),
    )
}

fn highlight_anchor_menu(anchor: super::chat::HighlightAnchor, on_anchor: AnchorAction) -> Menu {
    let mut menu = Menu::new().label(SHOW_HIGHLIGHTS_IN);
    for corner in super::chat::HighlightAnchor::ALL {
        let on_anchor = on_anchor.clone();
        menu = menu.radio(corner.label(), corner == anchor, move |window, app| {
            on_anchor(corner, window, app)
        });
    }
    menu
}

/// The status bar under the panes: the chat states on the left, then
/// Search and Sidekick (their keys, the words from 1,040 px), Hide screen
/// (its words from 1,040 px), Keep on top, Hide from stream and Highlight
/// position. Below 640 px the six fold into one ⋯ menu.
#[allow(
    clippy::too_many_arguments,
    reason = "Explicit screen assembly inputs keep independent view state and callbacks visible"
)]
pub fn status_bar(
    t: &Theme,
    providers: &[LiveChatProviderState],
    pinned: bool,
    hidden: bool,
    hide_method: HideMethod,
    screen_hidden: bool,
    screen_blocked: Option<String>,
    width: f32,
    on_pin: impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static,
    on_hide: impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static,
    on_screen: impl Fn(bool, &mut Window, &mut App) + 'static,
    anchor: super::chat::HighlightAnchor,
    on_anchor: impl Fn(super::chat::HighlightAnchor, &mut Window, &mut App) + 'static,
    stats_layout: StatsLayout,
    on_stats_layout: impl Fn(StatsLayout, &mut App) + 'static,
) -> AnyElement {
    let tier = Tier::of(width);
    let wide = wide_labels(width);
    let unsupported = hide_method == HideMethod::Unsupported;
    let hide_hint = if unsupported {
        CAPTURE_PROTECTION_UNSUPPORTED.to_string()
    } else {
        hide_from_stream_hint(hide_method == HideMethod::ContentProtection)
    };
    let footer = if hidden && !unsupported && tier != Tier::Narrow {
        Some(HIDDEN_FROM_STREAM_FOOTER)
    } else {
        None
    };
    let mut bar = StatusBar::new();
    // `StreamManagerStatusBar` leading (`chat-states` + `hiddenFooter`): one
    // shrinking container so trailing status-bar actions are never pushed off
    // the right edge when both chat states and the hidden footer are shown.
    // Its clip is the dots' glow room larger than the row on every side but
    // the left, so a glow fades out instead of being cut square.
    if !providers.is_empty() || footer.is_some() {
        bar = bar.leading(
            div()
                .debug_selector(|| "stream-manager-chat-states-clip".into())
                .flex_1()
                .min_w(px(0.))
                .py(px(GLOW_ROOM))
                .my(px(-GLOW_ROOM))
                .pr(px(GLOW_ROOM))
                .flex()
                .items_center()
                .gap(px(12.))
                .overflow_hidden()
                .when(!providers.is_empty(), |row| {
                    row.child(chat_states(t, providers, tier))
                })
                .when_some(footer, |row, words| {
                    row.child(
                        div()
                            .id("stream-manager-capture-hidden")
                            .min_w(px(0.))
                            .truncate()
                            .child(static_text_with_id("stream-manager-hidden-footer", words)),
                    )
                }),
        );
    }

    let on_screen: ScreenAction = Rc::new(on_screen);
    let on_anchor: AnchorAction = Rc::new(on_anchor);
    let screen_label = if screen_hidden {
        SHOW_SCREEN
    } else {
        HIDE_SCREEN
    };
    let screen_hint = if screen_hidden {
        SHOW_SCREEN_HINT.to_string()
    } else {
        HIDE_SCREEN_HINT.to_string()
    };
    let screen_disabled = screen_blocked.is_some();
    let screen_hint = screen_blocked.unwrap_or(screen_hint);

    if tier == Tier::Narrow {
        return bar
            .child(narrow_more_menu(NarrowMore {
                pinned,
                hidden,
                hide_unsupported: unsupported,
                screen_item: screen_label.to_string(),
                screen_hidden,
                screen_disabled,
                anchor,
                stats_layout,
                on_pin: Rc::new(on_pin),
                on_hide: Rc::new(on_hide),
                on_screen,
                on_anchor,
                on_stats_layout: Rc::new(on_stats_layout),
            }))
            .into_any_element();
    }

    bar.child(
        StatusBarHint::new("search", SEARCH, ShortcutKeys::keystrokes("secondary-f"))
            .show_label(wide)
            .on_click(|_, window, app| {
                window.dispatch_action(Box::new(super::window::SearchChat), app);
            }),
    )
    .child(
        StatusBarHint::new(
            "sidekick",
            SIDEKICK,
            ShortcutKeys::keystrokes("secondary-j"),
        )
        .show_label(wide)
        .on_click(|_, window, app| {
            window.dispatch_action(Box::new(super::window::ShowSidekick), app);
        }),
    )
    .child(
        StatusBarAction::new("hide-screen", screen_label)
            .icon(action_icon(t, IconName::EyeSlash, screen_hidden))
            .when(wide, |action| action.text(screen_label))
            .hint(screen_hint)
            .pressed(screen_hidden)
            .disabled(screen_disabled)
            .on_click(move |_, window, app| on_screen(!screen_hidden, window, app)),
    )
    .child(
        PinWindowButton::new("keep-on-top")
            .status_bar()
            .pinned(pinned)
            .on_pinned_change(on_pin),
    )
    .child(
        StatusBarAction::new("hide-from-stream", HIDE_FROM_STREAM)
            .icon(action_icon(
                t,
                if hidden {
                    IconName::EyeClosedFill
                } else {
                    IconName::EyeClosed
                },
                hidden,
            ))
            .hint(hide_hint)
            .pressed(hidden)
            .disabled(unsupported)
            .on_click(move |ev, window, app| on_hide(!hidden, ev, window, app)),
    )
    .child(
        DropdownMenu::new("highlight-position-menu")
            .trigger(
                StatusBarAction::new("highlight-position", HIGHLIGHT_POSITION)
                    .icon(action_icon(t, IconName::FrameCorners, false))
                    .hint(format!("{HIGHLIGHT_POSITION}: {}", anchor.label())),
            )
            .menu(move |_, _| highlight_anchor_menu(anchor, on_anchor.clone())),
    )
    .into_any_element()
}

/// What the Narrow ⋯ menu needs: the six controls' state and callbacks,
/// and the stats bar's layout for its show and hide choices.
struct NarrowMore {
    pinned: bool,
    hidden: bool,
    hide_unsupported: bool,
    screen_item: String,
    screen_hidden: bool,
    screen_disabled: bool,
    anchor: super::chat::HighlightAnchor,
    stats_layout: StatsLayout,
    on_pin: ToggleClickAction,
    on_hide: ToggleClickAction,
    on_screen: ScreenAction,
    on_anchor: AnchorAction,
    on_stats_layout: StatsLayoutAction,
}

/// Below 640 px: "More Stream Manager actions", the same six controls and
/// the stats bar's show and hide choices.
fn narrow_more_menu(more: NarrowMore) -> impl IntoElement {
    let menu = DropdownMenu::new("more-actions-menu")
        .trigger(
            Button::new("more-actions")
                .icon(IconName::DotsThreeBold)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::IconXs)
                .accessibility_label(MORE_ACTIONS),
        )
        .menu(move |_, _| {
            let NarrowMore {
                pinned,
                hidden,
                hide_unsupported,
                screen_item,
                screen_hidden,
                screen_disabled,
                anchor,
                stats_layout,
                on_pin,
                on_hide,
                on_screen,
                on_anchor,
                on_stats_layout,
            } = &more;
            let (pinned, hidden, screen_hidden) = (*pinned, *hidden, *screen_hidden);
            let on_pin = on_pin.clone();
            let on_hide = on_hide.clone();
            let on_screen = on_screen.clone();
            let on_stats_layout = on_stats_layout.clone();
            Menu::new()
                .item(
                    MenuItem::new(SEARCH_CHAT)
                        .shortcut(MenuShortcut::Keys("secondary-f"))
                        .on_select(|window, app| {
                            window.dispatch_action(Box::new(super::window::SearchChat), app);
                        }),
                )
                .item(
                    MenuItem::new(SIDEKICK)
                        .shortcut(MenuShortcut::Keys("secondary-j"))
                        .on_select(|window, app| {
                            window.dispatch_action(Box::new(super::window::ShowSidekick), app);
                        }),
                )
                .separator()
                .item(
                    MenuItem::new(screen_item.clone())
                        .shortcut(MenuShortcut::Keys("ctrl-alt-h"))
                        .disabled(*screen_disabled)
                        .on_select(move |window, app| on_screen(!screen_hidden, window, app)),
                )
                .submenu(
                    HIGHLIGHT_POSITION,
                    highlight_anchor_menu(*anchor, on_anchor.clone()),
                )
                .checkbox(PIN_WINDOW_LABEL, pinned, move |next, window, app| {
                    let event = menu_toggle_click_event();
                    on_pin(next, &event, window, app);
                })
                .checkbox(HIDE_FROM_STREAM, hidden, move |next, window, app| {
                    let event = menu_toggle_click_event();
                    on_hide(next, &event, window, app);
                })
                .disabled(*hide_unsupported)
                .separator()
                .submenu(
                    SHOW_OR_HIDE_STATS,
                    super::stats::show_or_hide_stats_menu(
                        stats_layout.clone(),
                        move |next, app| on_stats_layout(next, app),
                    ),
                )
        });
    div()
        .debug_selector(|| "stream-manager-more-actions".into())
        .child(menu)
}

/// `providerTone`.
fn provider_tone(provider: &LiveChatProviderState) -> StatusTone {
    match provider.state.as_str() {
        "connected" => StatusTone::Good,
        "connecting" | "reconnecting" | "waiting" => StatusTone::Warn,
        "failed" => StatusTone::Error,
        _ => StatusTone::Neutral,
    }
}

/// `providerCapabilityLabel`: what chat can't do here, in a word or two
/// ("ended", "read-only"); empty while it reads and sends.
fn provider_capability_label(provider: &LiveChatProviderState) -> String {
    let label = chat_state_label(provider);
    if label == "Connected" {
        return String::new();
    }
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `providerProblem`: a stuck or stopped provider's own words.
fn provider_problem(provider: &LiveChatProviderState) -> Option<String> {
    if provider.state != "waiting" && provider.state != "failed" {
        return None;
    }
    waiting_provider_message(provider, chrono::Local::now())
        .or_else(|| Some(provider.message.trim().to_string()).filter(|m| !m.is_empty()))
}

/// Summary and detail lines for a chat state button's accessible label and
/// hover card (`providerCapabilityTitle`).
fn provider_capability_lines(provider: &LiveChatProviderState) -> Vec<String> {
    let platform = platform_label(&provider.platform);
    let state = chat_state_label(provider);
    let mut lines = vec![format!("{platform}: {state}")];
    if let Some(problem) = provider_problem(provider) {
        lines.push(problem);
    } else if provider.write != "ready" {
        lines.push("Read-only chat".into());
    }
    lines
}

/// Inline status words beside a provider's mark and dot.
fn provider_inline_words(provider: &LiveChatProviderState, tier: Tier) -> Option<String> {
    let tone = provider_tone(provider);
    let label = provider_capability_label(provider);
    if tier == Tier::Narrow {
        return (tone != StatusTone::Good && !label.is_empty()).then_some(label);
    }
    provider_problem(provider).or_else(|| {
        (!label.is_empty()).then(|| format!("{} {label}", platform_label(&provider.platform)))
    })
}

/// The leading chat states: mark, dot, then "{Platform} {label}" (or the
/// provider's problem), with a hover card on each platform (`P1007`).
fn chat_states(t: &Theme, providers: &[LiveChatProviderState], tier: Tier) -> AnyElement {
    let muted = hsla(t.muted_foreground);
    // Not clipped here: the leading clip around it leaves each dot its glow
    // room. Short of room, each provider's words truncate; its mark and dot
    // never shrink.
    div()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(12.))
        .children(providers.iter().map(|provider| {
            let lines = provider_capability_lines(provider);
            let accessible = lines
                .first()
                .cloned()
                .unwrap_or_else(|| platform_label(&provider.platform).to_string());
            let words = provider_inline_words(provider, tier);
            let provider_id = provider.id.clone();
            let trigger = div()
                .id(SharedString::from(format!("chat-state-item-{provider_id}")))
                .role(Role::Group)
                .aria_label(accessible)
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(PROVIDER_GAP))
                .child(
                    PlatformMark::new(super::rows::chat_platform(&provider.platform))
                        .id(SharedString::from(format!("chat-state-mark-{provider_id}"))),
                )
                .child(
                    div()
                        .flex_none()
                        .debug_selector({
                            let provider_id = provider_id.clone();
                            move || format!("chat-state-dot-{provider_id}")
                        })
                        .child(
                            StatusDot::new(SharedString::from(format!("chat-state-{provider_id}")))
                                .tone(provider_tone(provider)),
                        ),
                )
                .children(words.map(|words| {
                    div().min_w(px(0.)).truncate().child(static_text_with_id(
                        SharedString::from(format!("chat-state-label-{provider_id}")),
                        words,
                    ))
                }));
            let floor = provider_floor(super::rows::chat_platform(&provider.platform));
            // A block that can shrink to its mark and dot: the hover card's
            // own trigger box keeps the words' full width as its minimum, so
            // without it the words could never truncate (review of #3176).
            div().min_w(px(floor)).child(
                HoverCard::new(SharedString::from(format!("chat-state-card-{provider_id}")))
                    .anchor(Anchor::BottomLeft)
                    .width(256.0)
                    .padding(8.0)
                    .trigger(trigger)
                    .content(move |_, _| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .children(lines.iter().enumerate().map(|(ix, line)| {
                                let id = SharedString::from(format!(
                                    "chat-state-card-{provider_id}-{ix}"
                                ));
                                if ix == 0 {
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(static_text_with_id(id, line.clone()))
                                } else {
                                    div()
                                        .text_size(px(12.))
                                        .text_color(muted)
                                        .child(static_text_with_id(id, line.clone()))
                                }
                            }))
                    }),
            )
        }))
        .into_any_element()
}

/// Gap between a provider's mark, dot and words.
const PROVIDER_GAP: f32 = 6.0;
/// The status dot's side (kit `StatusDot`).
const DOT_SIDE: f32 = 6.0;
/// YouTube's mark at the status bar's 20 px floor, its width from the
/// official mark's aspect (kit `PlatformMark`); every other mark is 16 px.
const YOUTUBE_MARK_WIDTH: f32 = 28.6;
const MARK_SIDE: f32 = 16.0;

/// The narrowest a provider gets: its mark, the gap and its dot, whole.
fn provider_floor(platform: videorc_kit::chat_platform::ChatPlatform) -> f32 {
    let mark = if platform == videorc_kit::chat_platform::ChatPlatform::Youtube {
        YOUTUBE_MARK_WIDTH
    } else {
        MARK_SIDE
    };
    mark + PROVIDER_GAP + DOT_SIDE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(
        id: &str,
        platform: &str,
        state: &str,
        write: &str,
        message: &str,
    ) -> LiveChatProviderState {
        LiveChatProviderState {
            id: id.into(),
            platform: platform.into(),
            state: state.into(),
            read: "enabled".into(),
            write: write.into(),
            message: message.into(),
            ..LiveChatProviderState::default()
        }
    }

    use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext};
    use serde_json::Value;
    use videorc_kit::theme::Appearance;
    use videorc_kit::tokens::size;

    use super::super::chat::HighlightAnchor;

    struct Footer {
        width: f32,
        providers: Vec<LiveChatProviderState>,
    }

    impl Render for Footer {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Appearance::DARK.theme();
            div().w(px(self.width)).flex().flex_col().child(
                div()
                    .flex_none()
                    .debug_selector(|| "footer".into())
                    .child(status_bar(
                        t,
                        &self.providers,
                        false,
                        true,
                        HideMethod::ContentProtection,
                        false,
                        None,
                        self.width,
                        |_, _, _, _| {},
                        |_, _, _, _| {},
                        |_, _, _| {},
                        HighlightAnchor::default(),
                        |_, _, _| {},
                        StatsLayout::default(),
                        |_, _| {},
                    )),
            )
        }
    }

    fn footer(
        cx: &mut TestAppContext,
        width: f32,
        providers: Vec<LiveChatProviderState>,
    ) -> &mut VisualTestContext {
        cx.update(videorc_kit::init);
        let (_, window) = cx.add_window_view(|_, _| Footer { width, providers });
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        window
    }

    fn labels(window: &mut VisualTestContext) -> Vec<String> {
        window.run_until_parked();
        let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
        let dump: Value = serde_json::from_str(&dump).unwrap();
        dump["nodes"]
            .as_object()
            .unwrap()
            .values()
            .filter_map(|node| node["aria"]["label"].as_str().map(str::to_string))
            .collect()
    }

    /// What the owner kept in the Stream Manager's footer (2026-12-17).
    const KEPT: [&str; 6] = [
        SEARCH,
        SIDEKICK,
        HIDE_SCREEN,
        PIN_WINDOW_LABEL,
        HIDE_FROM_STREAM,
        HIGHLIGHT_POSITION,
    ];
    /// What left it for the Studio, by the names it went by.
    const GONE: [&str; 9] = [
        "Write",
        "Save a 30-second clip",
        "Save a 1-minute clip",
        "Banners",
        "Sounds",
        "Clear view",
        "Chat commands…",
        "Open Preview",
        "Notifications",
    ];

    fn gone_from(labels: &[String]) -> Vec<&'static str> {
        GONE.into_iter()
            .filter(|gone| {
                labels
                    .iter()
                    .any(|label| label == gone || label.starts_with(&format!("{gone},")))
            })
            .collect()
    }

    #[gpui::test]
    fn the_wide_footer_holds_only_the_six_kept_controls(cx: &mut TestAppContext) {
        let window = footer(cx, 1200., Vec::new());
        let labels = labels(window);
        for kept in KEPT {
            assert!(
                labels.iter().any(|label| label == kept),
                "{kept:?} is in the footer: {labels:?}"
            );
        }
        assert_eq!(gone_from(&labels), Vec::<&str>::new(), "{labels:?}");
    }

    #[gpui::test]
    fn the_narrow_more_menu_holds_the_same_six_and_the_stats_choices(cx: &mut TestAppContext) {
        let window = footer(cx, 480., Vec::new());
        let closed = labels(window);
        assert!(closed.iter().any(|label| label == MORE_ACTIONS));
        assert!(
            !closed.iter().any(|label| label == HIGHLIGHT_POSITION),
            "Narrow shows only the ⋯ menu: {closed:?}"
        );
        let more = window
            .debug_bounds("stream-manager-more-actions")
            .expect("the ⋯ menu");
        window.simulate_click(more.center(), Modifiers::default());
        let open = labels(window);
        for item in [
            SEARCH_CHAT,
            SIDEKICK,
            HIDE_SCREEN,
            HIGHLIGHT_POSITION,
            PIN_WINDOW_LABEL,
            HIDE_FROM_STREAM,
            SHOW_OR_HIDE_STATS,
        ] {
            assert!(
                open.iter().any(|label| label == item),
                "{item:?} is in the ⋯ menu: {open:?}"
            );
        }
        assert_eq!(gone_from(&open), Vec::<&str>::new(), "{open:?}");
    }

    /// Item 11: each dot's glow has room inside the chat states' clip (no
    /// square cut), the last one too, and the bar keeps its height.
    #[gpui::test]
    fn every_status_dot_keeps_its_glow_room_inside_the_clip(cx: &mut TestAppContext) {
        let providers = vec![
            provider("yt", "youtube", "connected", "ready", ""),
            provider("tw", "twitch", "connected", "ready", ""),
            provider("kk", "kick", "connected", "ready", ""),
            provider("x", "x", "connected", "ready", ""),
        ];
        let window = footer(cx, 1200., providers);
        let clip = window
            .debug_bounds("stream-manager-chat-states-clip")
            .expect("the chat states' clip");
        let bar = window.debug_bounds("footer").expect("the footer");
        assert_eq!(
            f32::from(bar.size.height),
            size::STATUS_BAR,
            "the bar's height"
        );
        for id in ["yt", "tw", "kk", "x"] {
            let selector: &'static str = Box::leak(format!("chat-state-dot-{id}").into_boxed_str());
            let dot = window.debug_bounds(selector).expect(selector);
            let room = |a: gpui::Pixels, b: gpui::Pixels| f32::from(a - b);
            assert!(room(dot.top(), clip.top()) >= GLOW_ROOM, "{id}: room above");
            assert!(
                room(clip.bottom(), dot.bottom()) >= GLOW_ROOM,
                "{id}: room below"
            );
            assert!(
                room(dot.left(), clip.left()) >= GLOW_ROOM,
                "{id}: room on the left"
            );
            assert!(
                room(clip.right(), dot.right()) >= GLOW_ROOM,
                "{id}: room on the right"
            );
        }
    }

    /// Review of #3176: at 640 px (the Medium tier's narrowest) five
    /// providers with words truncate their words, never their marks or dots,
    /// and the last dot keeps its glow room inside the clip, which stays
    /// inside the bar.
    #[gpui::test]
    fn at_640_px_worded_providers_truncate_and_every_dot_stays_whole(cx: &mut TestAppContext) {
        assert_eq!(Tier::of(640.), Tier::Medium);
        let ids = ["yt", "tw", "kk", "x", "fb"];
        let providers = vec![
            provider("yt", "youtube", "connected", "read-only", ""),
            provider("tw", "twitch", "connected", "read-only", ""),
            provider("kk", "kick", "connected", "read-only", ""),
            provider("x", "x", "connected", "read-only", ""),
            provider("fb", "facebook", "connected", "read-only", ""),
        ];
        let window = footer(cx, 640., providers);
        let bar = window.debug_bounds("footer").expect("the footer");
        let clip = window
            .debug_bounds("stream-manager-chat-states-clip")
            .expect("the chat states' clip");
        assert_eq!(
            f32::from(bar.size.height),
            size::STATUS_BAR,
            "the bar's height"
        );
        assert!(
            clip.right() <= bar.right(),
            "the clip stays inside the bar: {clip:?} in {bar:?}"
        );
        let room = |a: gpui::Pixels, b: gpui::Pixels| f32::from(a - b);
        let mut last_right = clip.left();
        for id in ids {
            let selector: &'static str = Box::leak(format!("chat-state-dot-{id}").into_boxed_str());
            let dot = window.debug_bounds(selector).expect(selector);
            assert_eq!(f32::from(dot.size.width), 6., "{id}: the dot is whole");
            assert!(dot.left() > last_right, "{id}: dots stay in order");
            last_right = dot.right();
            assert!(room(dot.top(), clip.top()) >= GLOW_ROOM, "{id}: room above");
            assert!(
                room(clip.bottom(), dot.bottom()) >= GLOW_ROOM,
                "{id}: room below"
            );
            assert!(
                room(clip.right(), dot.right()) >= GLOW_ROOM,
                "{id}: dot ends {} px from the clip's right edge, under its glow room",
                room(clip.right(), dot.right())
            );
        }
        // Every provider is still named, and the controls are all there.
        let labels = labels(window);
        for platform in ["YouTube", "Twitch", "Kick", "X", "Facebook"] {
            assert!(
                labels
                    .iter()
                    .any(|label| label.starts_with(&format!("{platform}: "))),
                "{platform} is named: {labels:?}"
            );
        }
        for kept in KEPT {
            assert!(
                labels.iter().any(|label| label == kept),
                "{kept:?}: {labels:?}"
            );
        }
    }

    #[test]
    fn provider_inline_words_and_lines_cover_connected_readonly_and_failed() {
        let ok = provider("tw", "twitch", "connected", "ready", "");
        assert_eq!(provider_tone(&ok), StatusTone::Good);
        assert_eq!(provider_inline_words(&ok, Tier::Wide), None);
        assert_eq!(provider_capability_lines(&ok), vec!["Twitch: Connected"]);

        let ro = provider("yt", "youtube", "connected", "read-only", "");
        assert_eq!(
            provider_inline_words(&ro, Tier::Wide).as_deref(),
            Some("YouTube read-only")
        );
        assert_eq!(provider_inline_words(&ro, Tier::Narrow), None);

        let err = provider("kk", "kick", "failed", "read-only", "Sign in again");
        assert_eq!(provider_tone(&err), StatusTone::Error);
        assert_eq!(
            provider_inline_words(&err, Tier::Wide).as_deref(),
            Some("Sign in again")
        );
        assert_eq!(
            provider_inline_words(&err, Tier::Narrow).as_deref(),
            Some("failed")
        );
        assert_eq!(
            provider_capability_lines(&err),
            vec!["Kick: Failed", "Sign in again"]
        );
    }
}
