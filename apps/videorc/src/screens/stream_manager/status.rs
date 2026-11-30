//! The status bar (P1007-P1022): per-platform chat state, Hidden from your
//! stream footer, clickable shortcut hints, Hide screen, Keep on top, Hide
//! from stream, Highlight position, Clip 30 s / 1 min, Banners, Sounds, Clear,
//! Commands, Open Preview, notification bell, and Narrow (<640 px) More menu.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, Entity, FontWeight, IntoElement, Render, Role,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use videorc_app_core::chat::model::LiveChatProviderState;
use videorc_app_core::chat::view::platform_label;
use videorc_app_core::desktop::capture_protection::HideMethod;
use videorc_app_core::protocol::SoundVoice;
use videorc_app_core::soundboard::{copy as soundboard_words, voice_by_sound};
use videorc_app_core::stream_manager::copy::{
    CAPTURE_PROTECTION_UNSUPPORTED, HIDDEN_FROM_STREAM_FOOTER, HIDE_FROM_STREAM,
    HIGHLIGHT_POSITION, MORE_ACTIONS, SHOW_HIGHLIGHTS_IN, hide_from_stream_hint, open_preview,
};
use videorc_app_core::stream_manager::send::{chat_state_label, waiting_provider_message};
use videorc_app_core::studio::clips::clip_length_label;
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
    popover::Popover,
    shortcut_keys::ShortcutKeys,
    sound_pad::{SoundPad, SoundPadGrid, SoundPadMode, SoundPadSize},
    status_bar::{ACTION_ICON, StatusBar, StatusBarHint},
    status_bar_action::StatusBarAction,
    status_dot::{StatusDot, StatusTone},
    theme::{self, hsla},
    tokens::Theme,
};

use super::layout::{Tier, full_labels, wide_labels};
use crate::screens::studio::soundboard::{self, SoundboardSection};

type WindowAction = Rc<dyn Fn(&mut Window, &mut App)>;
type ToggleClickAction = Rc<dyn Fn(bool, &ClickEvent, &mut Window, &mut App)>;
type ClipAction = Rc<dyn Fn(u32, &mut Window, &mut App)>;
type ScreenAction = Rc<dyn Fn(bool, &mut Window, &mut App)>;
type BannerAction = Rc<dyn Fn(String, bool, &mut Window, &mut App)>;
type SoundAction = Rc<dyn Fn(String, &mut Window, &mut App)>;
type AnchorAction = Rc<dyn Fn(super::chat::HighlightAnchor, &mut Window, &mut App)>;
type StatsLayoutAction = Rc<dyn Fn(StatsLayout, &mut App)>;

const SHOW_OR_HIDE_STATS: &str = "Show or hide stats";

const CLEAR: &str = "Clear";
const CLEAR_VIEW: &str = "Clear view";
const BANNERS: &str = "Banners";
const SOUNDS: &str = "Sounds";
const COMMANDS: &str = "Commands";
const CHAT_COMMANDS_LABEL: &str = "Chat commands…";
const COMMANDS_HINT: &str = "Add or change the !commands viewers type";
const CLEAR_HINT: &str = "Clear view (keeps Library history)";
const BANNERS_HINT: &str = "Show or hide your banners (or type /banner)";
const SOUNDS_HINT: &str = "Play a sound (or type /sound)";
const HIDE_ALL_BANNERS: &str = "Hide all banners";
const LOADING_BANNERS: &str = "Loading banners…";
const IMPORT_BANNERS: &str = "Import banners in Images";
const LOADING_SOUNDS: &str = soundboard_words::LOADING;
const NO_SOUNDS_YET: &str = "No sounds yet. Add them in Sounds.";
const NOTIFICATIONS_LABEL: &str = "Notifications";
/// Electron `notificationsMenuLabel` (`stream-manager-status-bar.tsx:91`).
fn notifications_menu_label(unread: u32) -> String {
    if unread == 0 {
        NOTIFICATIONS_LABEL.to_string()
    } else if unread > 9 {
        format!("{NOTIFICATIONS_LABEL} (9+)")
    } else {
        format!("{NOTIFICATIONS_LABEL} ({unread})")
    }
}
/// Synthetic keyboard click for Narrow menu checkboxes that forward to
/// `status_bar`'s `on_pin` / `on_hide` callbacks without changing `status_bar`'s signature.
fn menu_toggle_click_event() -> ClickEvent {
    ClickEvent::Keyboard(gpui::KeyboardClickEvent {
        button: gpui::KeyboardButton::Enter,
        bounds: Default::default(),
    })
}
/// Electron `w-[26rem] max-w-[calc(100vw-1rem)]` (`stream-manager-status-bar.tsx:910`).
const SOUNDS_POPOVER_MAX_WIDTH: f32 = 416.0;
const SOUNDS_POPOVER_MIN_WIDTH: f32 = 200.0;

/// One banner row for the Banners menu (id, name, shown).
#[derive(Clone, Debug)]
pub struct BannerRow {
    pub id: String,
    pub name: String,
    pub shown: bool,
}

/// One sound row for the Sounds menu (id, name).
#[derive(Clone, Debug)]
pub struct SoundRow {
    pub id: String,
    pub name: String,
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

/// The status bar under the panes. The actions are Electron's
/// (`stream-manager-status-bar.tsx`): icons, with the words Hide screen and
/// Commands at Wide only (`WIDE_LABEL`) and Clip's scissors from 800 px
/// (`COMPACT_ICON`).
#[allow(
    clippy::too_many_arguments,
    reason = "Explicit screen assembly inputs keep independent view state and callbacks visible"
)]
pub fn status_bar(
    t: &Theme,
    notices: gpui::Entity<crate::screens::notifications::Centre>,
    providers: &[LiveChatProviderState],
    pinned: bool,
    hidden: bool,
    hide_method: HideMethod,
    screen_hidden: bool,
    screen_blocked: Option<String>,
    width: f32,
    clip_available: bool,
    on_pin: impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static,
    on_hide: impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static,
    on_clear: impl Fn(&mut Window, &mut App) + 'static,
    on_clip: impl Fn(u32, &mut Window, &mut App) + 'static,
    on_screen: impl Fn(bool, &mut Window, &mut App) + 'static,
    anchor: super::chat::HighlightAnchor,
    on_anchor: impl Fn(super::chat::HighlightAnchor, &mut Window, &mut App) + 'static,
    banners: Option<Vec<BannerRow>>,
    on_banner: impl Fn(String, bool, &mut Window, &mut App) + 'static,
    on_banner_hide_all: impl Fn(&mut Window, &mut App) + 'static,
    sounds: Option<Vec<SoundRow>>,
    on_sound: impl Fn(String, &mut Window, &mut App) + 'static,
    on_sound_stop_all: impl Fn(&mut Window, &mut App) + 'static,
    stats_layout: StatsLayout,
    on_stats_layout: impl Fn(StatsLayout, &mut App) + 'static,
) -> AnyElement {
    let tier = Tier::of(width);
    let labels = full_labels(width);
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
    if !providers.is_empty() || footer.is_some() {
        bar = bar.leading(
            div()
                .flex_1()
                .min_w(px(0.))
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

    let clip_short = format!("Clip {}", clip_length_label(30));
    let clip_long = clip_length_label(60);
    let preview = open_preview();
    let actions_wide = tier != Tier::Narrow;
    let on_clear = Rc::new(on_clear);
    let on_clip = Rc::new(on_clip);
    let on_screen = Rc::new(on_screen);
    let on_anchor: AnchorAction = Rc::new(on_anchor);
    let on_banner = Rc::new(on_banner);
    let on_banner_hide_all = Rc::new(on_banner_hide_all);
    let on_sound = Rc::new(on_sound);
    let on_sound_stop_all = Rc::new(on_sound_stop_all);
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

    if actions_wide {
        bar = bar
            .child(
                StatusBarHint::new("search", "Search", ShortcutKeys::keystrokes("secondary-f"))
                    .show_label(wide)
                    .on_click(|_, window, app| {
                        window.dispatch_action(Box::new(super::window::SearchChat), app);
                    }),
            )
            .child(
                StatusBarHint::new("write", "Write", ShortcutKeys::keystrokes("secondary-l"))
                    .show_label(wide)
                    .on_click(|_, window, app| {
                        window.dispatch_action(Box::new(super::window::WriteInChat), app);
                    }),
            )
            .child(
                StatusBarHint::new(
                    "sidekick",
                    "Sidekick",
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
                    .hint(screen_hint.clone())
                    .pressed(screen_hidden)
                    .disabled(screen_disabled)
                    .on_click({
                        let screen = on_screen.clone();
                        move |_, window, app| screen(!screen_hidden, window, app)
                    }),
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
                    .menu({
                        let on_anchor = on_anchor.clone();
                        move |_, _| highlight_anchor_menu(anchor, on_anchor.clone())
                    }),
            );
        // Electron draws Clip only while a clip can be saved (`onMarkClip`
        // is `clipAvailable`'s): on air, or the ring holds frames.
        if clip_available {
            bar = bar
                .child(
                    StatusBarAction::new("clip-30", "Save a 30-second clip")
                        .when(labels, |action| {
                            action.icon(action_icon(t, IconName::Scissors, false))
                        })
                        .text(clip_short)
                        .hint("Save the last 30 seconds as a clip")
                        .on_click({
                            let clip = on_clip.clone();
                            move |_, window, app| clip(30, window, app)
                        }),
                )
                .child(
                    StatusBarAction::new("clip-60", "Save a 1-minute clip")
                        .text(clip_long.clone())
                        .hint("Save the last minute as a clip")
                        .on_click({
                            let clip = on_clip.clone();
                            move |_, window, app| clip(60, window, app)
                        }),
                );
        }
        bar = bar
            .child(
                DropdownMenu::new("banners-menu")
                    .trigger(
                        StatusBarAction::new("banners", BANNERS)
                            .text(BANNERS)
                            .hint(BANNERS_HINT),
                    )
                    .menu({
                        let banners = banners.clone();
                        let on_banner = on_banner.clone();
                        let hide_all = on_banner_hide_all.clone();
                        move |_, _| {
                            banners_menu(banners.as_ref(), on_banner.clone(), hide_all.clone())
                        }
                    }),
            )
            .child(SoundsPopover {
                width,
                fallback_sounds: sounds.clone(),
                on_sound: on_sound.clone(),
                on_stop_all: on_sound_stop_all.clone(),
            })
            .child(
                StatusBarAction::new("clear-view", CLEAR_VIEW)
                    .text(CLEAR)
                    .hint(CLEAR_HINT)
                    .on_click({
                        let clear = on_clear.clone();
                        move |_, window, app| clear(window, app)
                    }),
            );
        if labels {
            bar = bar.child(
                StatusBarAction::new("chat-commands", CHAT_COMMANDS_LABEL)
                    .icon(action_icon(t, IconName::ChatCircleText, false))
                    .when(wide, |action| action.text(COMMANDS))
                    .hint(COMMANDS_HINT)
                    .on_click(|_, _, app| {
                        crate::app::shell::open_chat_commands_in_main(app);
                    }),
            );
        }
        bar = bar.child(
            StatusBarAction::new("open-preview", preview)
                .icon(action_icon(t, IconName::Eye, false))
                .hint(open_preview())
                .on_click(|_, _, app| {
                    crate::app::shell::open_preview_in_main(app);
                }),
        );
    } else {
        let clip_short_menu = format!("Clip {}", clip_length_label(30));
        let clip_long_menu = format!("Clip {}", clip_length_label(60));
        let preview_menu = open_preview();
        let notices_for_menu = notices.clone();
        let on_pin: ToggleClickAction = Rc::new(on_pin);
        let on_hide: ToggleClickAction = Rc::new(on_hide);
        let on_stats_layout: StatsLayoutAction = Rc::new(on_stats_layout);
        bar = bar.child(NarrowMoreAndSounds {
            width,
            pinned,
            hidden,
            hide_unsupported: unsupported,
            clip_available,
            clip_short_menu,
            clip_long_menu,
            preview_menu,
            screen_item: screen_label.to_string(),
            screen_hidden,
            screen_disabled,
            anchor,
            banners,
            sounds,
            notices: notices_for_menu,
            stats_layout,
            on_pin,
            on_hide,
            on_clear,
            on_clip,
            on_screen,
            on_anchor,
            on_banner,
            on_banner_hide_all,
            on_sound,
            on_sound_stop_all,
            on_stats_layout,
        });
    }

    bar.child(notices).into_any_element()
}

fn banners_menu(
    banners: Option<&Vec<BannerRow>>,
    on_banner: BannerAction,
    hide_all: WindowAction,
) -> Menu {
    let mut menu = Menu::new();
    match banners {
        None => {
            menu = menu.item(MenuItem::new(LOADING_BANNERS).disabled(true));
        }
        Some(list) if list.is_empty() => {
            menu = menu.item(MenuItem::new(IMPORT_BANNERS).on_select(|_, app| {
                app.dispatch_action(&crate::app::menus::ShowImages);
            }));
        }
        Some(list) => {
            let any_shown = list.iter().any(|b| b.shown);
            for banner in list {
                let id = banner.id.clone();
                let shown = banner.shown;
                let toggle = on_banner.clone();
                menu = menu.checkbox(banner.name.clone(), shown, move |next, window, app| {
                    toggle(id.clone(), next, window, app)
                });
            }
            menu = menu.separator().item(
                MenuItem::new(HIDE_ALL_BANNERS)
                    .disabled(!any_shown)
                    .on_select(move |window, app| hide_all(window, app)),
            );
        }
    }
    menu
}

fn sounds_popover_width(window_width: f32) -> f32 {
    (window_width - 16.0).clamp(SOUNDS_POPOVER_MIN_WIDTH, SOUNDS_POPOVER_MAX_WIDTH)
}

/// Live body of the Stream Manager Sounds popover (`sounds-popover.tsx`,
/// P1023–P1025). Observes Studio's `SoundboardSection` so playing rings,
/// progress, `"Stop all"`, loading, and empty states stay live without
/// duplicating backend subscriptions.
struct SoundsPopoverBody {
    soundboard: Option<Entity<SoundboardSection>>,
    _observe: Option<Subscription>,
    fallback_sounds: Option<Vec<SoundRow>>,
    on_sound: SoundAction,
    on_stop_all: WindowAction,
}

impl SoundsPopoverBody {
    fn new(
        fallback_sounds: Option<Vec<SoundRow>>,
        on_sound: SoundAction,
        on_stop_all: WindowAction,
        cx: &mut Context<Self>,
    ) -> Self {
        let soundboard = soundboard::shared(cx);
        let _observe = soundboard
            .as_ref()
            .map(|sb| cx.observe(sb, |_, _, cx| cx.notify()));
        Self {
            soundboard,
            _observe,
            fallback_sounds,
            on_sound,
            on_stop_all,
        }
    }

    fn sync_fallback(
        &mut self,
        fallback_sounds: Option<Vec<SoundRow>>,
        on_sound: SoundAction,
        on_stop_all: WindowAction,
        cx: &mut Context<Self>,
    ) {
        if self.soundboard.is_none()
            && let Some(sb) = soundboard::shared(cx)
        {
            self._observe = Some(cx.observe(&sb, |_, _, cx| cx.notify()));
            self.soundboard = Some(sb);
        }
        self.fallback_sounds = fallback_sounds;
        self.on_sound = on_sound;
        self.on_stop_all = on_stop_all;
    }
}

impl Render for SoundsPopoverBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::resolve(None, window, cx);
        let ink = hsla(t.foreground);
        let muted = hsla(t.muted_foreground);

        let (board_sounds, voices, disconnected, sb_entity) = match self.soundboard.as_ref() {
            Some(sb) => {
                let state = sb.read(cx);
                let sounds = state.board().map(|b| b.sounds.clone());
                let voices: BTreeMap<String, SoundVoice> = voice_by_sound(state.voices());
                let disconnected = state.disconnected();
                (sounds, voices, disconnected, Some(sb.clone()))
            }
            None => (None, BTreeMap::new(), None, None),
        };
        let playing = !voices.is_empty();
        let stop_tooltip = disconnected
            .filter(|_| playing)
            .unwrap_or(soundboard_words::STOP_ALL);
        let stop_sb = sb_entity.clone();
        let stop_fallback = self.on_stop_all.clone();
        let stop_button = Button::new("stream-manager-sounds-stop-all")
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Xs)
            .disabled(!playing || disconnected.is_some())
            .tooltip(stop_tooltip)
            .accessibility_label(soundboard_words::STOP_ALL)
            .child(icon(IconName::Stop, 14., ink))
            .child(soundboard_words::STOP_ALL)
            .on_click(move |_, window, cx| {
                if let Some(sb) = stop_sb.as_ref() {
                    sb.update(cx, |section, cx| section.stop_all(cx));
                } else {
                    stop_fallback(window, cx);
                }
            });
        // Keep header height stable when idle (`StopAllSoundsButton` invisible).
        let stop_slot = div()
            .opacity(if playing { 1. } else { 0. })
            .when(!playing, |el| el.invisible())
            .child(stop_button);

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child(static_text_with_id("stream-manager-sounds-title", SOUNDS)),
            )
            .child(stop_slot);

        let body: AnyElement = if let Some(sb) = sb_entity {
            match board_sounds {
                None => div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(muted)
                    .child(static_text_with_id(
                        "stream-manager-sounds-loading",
                        LOADING_SOUNDS,
                    ))
                    .into_any_element(),
                Some(sounds) if sounds.is_empty() => div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(muted)
                    .child(static_text_with_id(
                        "stream-manager-sounds-empty",
                        NO_SOUNDS_YET,
                    ))
                    .into_any_element(),
                Some(sounds) => soundboard::pads::popover_grid(
                    &sounds,
                    &voices,
                    disconnected.is_some(),
                    sb.downgrade(),
                ),
            }
        } else {
            fallback_sounds_body(self.fallback_sounds.as_ref(), self.on_sound.clone(), muted)
        };

        div()
            .id("stream-manager-sounds-body")
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(header)
            .child(body)
    }
}

/// Fallback when Studio's `SoundboardSection` global is absent (e.g. isolated tests).
fn fallback_sounds_body(
    sounds: Option<&Vec<SoundRow>>,
    on_sound: SoundAction,
    muted: gpui::Hsla,
) -> AnyElement {
    match sounds {
        None => div()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(muted)
            .child(static_text_with_id(
                "stream-manager-sounds-loading",
                LOADING_SOUNDS,
            ))
            .into_any_element(),
        Some(list) if list.is_empty() => div()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(muted)
            .child(static_text_with_id(
                "stream-manager-sounds-empty",
                NO_SOUNDS_YET,
            ))
            .into_any_element(),
        Some(list) => {
            let mut board = SoundPadGrid::new("stream-manager-sound-pad-board")
                .columns(soundboard::pads::POPOVER_COLUMNS);
            for row in list {
                let id = row.id.clone();
                let play = on_sound.clone();
                let label = videorc_app_core::soundboard::pad_label(&row.name, false);
                board = board.child(
                    SoundPad::new(
                        (
                            gpui::ElementId::from("stream-manager-sound-pad"),
                            row.id.clone(),
                        ),
                        row.name.clone(),
                    )
                    .mode(SoundPadMode::OneShot)
                    .size(SoundPadSize::Sm)
                    .accessibility_label(label)
                    .on_trigger(move |window, cx| play(id.clone(), window, cx)),
                );
            }
            board.into_any_element()
        }
    }
}

#[derive(IntoElement)]
struct SoundsPopover {
    width: f32,
    fallback_sounds: Option<Vec<SoundRow>>,
    on_sound: SoundAction,
    on_stop_all: WindowAction,
}

impl RenderOnce for SoundsPopover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let fallback = self.fallback_sounds;
        let on_sound = self.on_sound;
        let on_stop_all = self.on_stop_all;
        let body = window.use_keyed_state("stream-manager-sounds-body", cx, {
            let fallback = fallback.clone();
            let on_sound = on_sound.clone();
            let on_stop_all = on_stop_all.clone();
            move |_, cx| SoundsPopoverBody::new(fallback, on_sound, on_stop_all, cx)
        });
        body.update(cx, |view, cx| {
            view.sync_fallback(fallback, on_sound, on_stop_all, cx);
        });
        Popover::new("stream-manager-sounds")
            .anchor(Anchor::BottomRight)
            .width(sounds_popover_width(self.width))
            .trigger_with(|open, _, _| {
                StatusBarAction::new("sounds", SOUNDS)
                    .text(SOUNDS)
                    .hint(SOUNDS_HINT)
                    .pressed(open)
            })
            .content(move |_, _| body.clone())
    }
}

#[derive(IntoElement)]
struct NarrowMoreAndSounds {
    width: f32,
    pinned: bool,
    hidden: bool,
    hide_unsupported: bool,
    clip_available: bool,
    clip_short_menu: String,
    clip_long_menu: String,
    preview_menu: String,
    screen_item: String,
    screen_hidden: bool,
    screen_disabled: bool,
    anchor: super::chat::HighlightAnchor,
    banners: Option<Vec<BannerRow>>,
    sounds: Option<Vec<SoundRow>>,
    notices: Entity<crate::screens::notifications::Centre>,
    stats_layout: StatsLayout,
    on_pin: ToggleClickAction,
    on_hide: ToggleClickAction,
    on_clear: WindowAction,
    on_clip: ClipAction,
    on_screen: ScreenAction,
    on_anchor: AnchorAction,
    on_banner: BannerAction,
    on_banner_hide_all: WindowAction,
    on_sound: SoundAction,
    on_sound_stop_all: WindowAction,
    on_stats_layout: StatsLayoutAction,
}

impl RenderOnce for NarrowMoreAndSounds {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let sounds_open =
            window.use_keyed_state("stream-manager-sounds-narrow-open", cx, |_, _| false);
        let is_open = *sounds_open.read(cx);
        let body = window.use_keyed_state("stream-manager-sounds-narrow-body", cx, {
            let fallback = self.sounds.clone();
            let on_sound = self.on_sound.clone();
            let on_stop_all = self.on_sound_stop_all.clone();
            move |_, cx| SoundsPopoverBody::new(fallback, on_sound, on_stop_all, cx)
        });
        body.update(cx, |view, cx| {
            view.sync_fallback(
                self.sounds.clone(),
                self.on_sound.clone(),
                self.on_sound_stop_all.clone(),
                cx,
            );
        });

        let open_sounds = sounds_open.clone();
        let on_open_change = sounds_open.clone();
        let more = DropdownMenu::new("more-actions-menu")
            .trigger(
                Button::new("more-actions")
                    .icon(IconName::DotsThreeBold)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::IconXs)
                    .accessibility_label(MORE_ACTIONS),
            )
            .menu({
                let pinned = self.pinned;
                let hidden = self.hidden;
                let hide_unsupported = self.hide_unsupported;
                let on_pin = self.on_pin;
                let on_hide = self.on_hide;
                let clear = self.on_clear;
                let clip = self.on_clip;
                let screen = self.on_screen;
                let on_anchor = self.on_anchor;
                let banners = self.banners;
                let on_banner = self.on_banner;
                let hide_all = self.on_banner_hide_all;
                let notices_for_menu = self.notices;
                let stats_layout = self.stats_layout;
                let on_stats_layout = self.on_stats_layout;
                let screen_item = self.screen_item;
                let screen_off = self.screen_disabled;
                let screen_hidden = self.screen_hidden;
                let anchor = self.anchor;
                let clip_available = self.clip_available;
                let clip_short_menu = self.clip_short_menu;
                let clip_long_menu = self.clip_long_menu;
                let preview_menu = self.preview_menu;
                move |_, app| {
                    let on_pin = on_pin.clone();
                    let on_hide = on_hide.clone();
                    let clear = clear.clone();
                    let clip30 = clip.clone();
                    let clip60 = clip.clone();
                    let screen = screen.clone();
                    let notices_menu = notices_for_menu.clone();
                    let unread_notices = notices_for_menu.read(app).unread_count(app);
                    let open_sounds = open_sounds.clone();
                    let mut menu = Menu::new()
                        .item(
                            MenuItem::new("Search chat")
                                .shortcut(MenuShortcut::Keys("secondary-f"))
                                .on_select(|window, app| {
                                    window
                                        .dispatch_action(Box::new(super::window::SearchChat), app);
                                }),
                        )
                        .item(
                            MenuItem::new("Write in chat")
                                .shortcut(MenuShortcut::Keys("secondary-l"))
                                .on_select(|window, app| {
                                    window
                                        .dispatch_action(Box::new(super::window::WriteInChat), app);
                                }),
                        )
                        .item(
                            MenuItem::new("Sidekick")
                                .shortcut(MenuShortcut::Keys("secondary-j"))
                                .on_select(|window, app| {
                                    window.dispatch_action(
                                        Box::new(super::window::ShowSidekick),
                                        app,
                                    );
                                }),
                        )
                        .separator()
                        .item(
                            MenuItem::new(screen_item.clone())
                                .shortcut(MenuShortcut::Keys("ctrl-alt-h"))
                                .disabled(screen_off)
                                .on_select(move |window, app| screen(!screen_hidden, window, app)),
                        )
                        .submenu(
                            HIGHLIGHT_POSITION,
                            highlight_anchor_menu(anchor, on_anchor.clone()),
                        )
                        .checkbox(PIN_WINDOW_LABEL, pinned, move |next, window, app| {
                            let event = menu_toggle_click_event();
                            on_pin(next, &event, window, app);
                        })
                        .checkbox(HIDE_FROM_STREAM, hidden, move |next, window, app| {
                            let event = menu_toggle_click_event();
                            on_hide(next, &event, window, app);
                        })
                        .disabled(hide_unsupported);
                    if clip_available {
                        menu = menu
                            .item(
                                MenuItem::new(clip_short_menu.clone())
                                    .on_select(move |window, app| clip30(30, window, app)),
                            )
                            .item(
                                MenuItem::new(clip_long_menu.clone())
                                    .on_select(move |window, app| clip60(60, window, app)),
                            );
                    }
                    menu.submenu(
                        BANNERS,
                        banners_menu(banners.as_ref(), on_banner.clone(), hide_all.clone()),
                    )
                    .item(
                        MenuItem::new(format!("{SOUNDS}…")).on_select(move |window, app| {
                            let open_sounds = open_sounds.clone();
                            window.defer(app, move |_, app| {
                                open_sounds.update(app, |open, cx| {
                                    *open = true;
                                    cx.notify();
                                });
                            });
                        }),
                    )
                    .item(MenuItem::new(CHAT_COMMANDS_LABEL).on_select(|_, app| {
                        crate::app::shell::open_chat_commands_in_main(app);
                    }))
                    .item(MenuItem::new(preview_menu.clone()).on_select(|_, app| {
                        crate::app::shell::open_preview_in_main(app);
                    }))
                    .item(
                        MenuItem::new(notifications_menu_label(unread_notices))
                            .shortcut(MenuShortcut::Keys("secondary-shift-b"))
                            .on_select(move |_, app| {
                                notices_menu.update(app, |centre, cx| centre.toggle(cx));
                            }),
                    )
                    .submenu(
                        SHOW_OR_HIDE_STATS,
                        super::stats::show_or_hide_stats_menu(stats_layout.clone(), {
                            let on_stats_layout = on_stats_layout.clone();
                            move |next, app| on_stats_layout(next, app)
                        }),
                    )
                    .separator()
                    .item(
                        MenuItem::new(CLEAR_VIEW).on_select(move |window, app| clear(window, app)),
                    )
                }
            });

        let popover = Popover::new("stream-manager-sounds-narrow")
            .open(is_open)
            .anchor(Anchor::BottomRight)
            .width(sounds_popover_width(self.width))
            .on_open_change(move |now_open, _, cx| {
                on_open_change.update(cx, |open, cx| {
                    *open = now_open;
                    cx.notify();
                });
            })
            .trigger_with(|_, _, _| div().w(px(0.)).h(px(24.)))
            .content(move |_, _| body.clone());

        div().flex().items_center().child(more).child(popover)
    }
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
    div()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(12.))
        .overflow_hidden()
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
                .gap(px(6.))
                .child(
                    PlatformMark::new(super::rows::chat_platform(&provider.platform))
                        .id(SharedString::from(format!("chat-state-mark-{provider_id}"))),
                )
                .child(
                    StatusDot::new(SharedString::from(format!("chat-state-{provider_id}")))
                        .tone(provider_tone(provider)),
                )
                .children(words.map(|words| {
                    div().truncate().child(static_text_with_id(
                        SharedString::from(format!("chat-state-label-{provider_id}")),
                        words,
                    ))
                }));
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
                            let id =
                                SharedString::from(format!("chat-state-card-{provider_id}-{ix}"));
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
                })
        }))
        .into_any_element()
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

    #[test]
    fn sounds_popover_width_clamps_to_electron_range() {
        assert_eq!(sounds_popover_width(1200.0), 416.0);
        assert_eq!(sounds_popover_width(400.0), 384.0);
        assert_eq!(sounds_popover_width(180.0), 200.0);
    }

    #[test]
    fn notifications_menu_label_matches_electron_counts() {
        assert_eq!(notifications_menu_label(0), "Notifications");
        assert_eq!(notifications_menu_label(1), "Notifications (1)");
        assert_eq!(notifications_menu_label(9), "Notifications (9)");
        assert_eq!(notifications_menu_label(10), "Notifications (9+)");
    }
}
