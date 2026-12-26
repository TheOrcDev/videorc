//! The Stream Manager window (`openCommentsWindow`): one window, opened,
//! shown and toggled from the Window menu (⇧⌘J), back at launch when it was
//! open at the last quit, at least 320 × 360, at its saved frame.
//!
//! The view holds the tier layout and the window's keys (⌘J Sidekick, ⌘F
//! search chat, ⌘L write in chat, in the `StreamManager` key context). The
//! header, stats bar, panes and status bar are the kit's (`videorc-kit`).

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext, ColorSpace, Context, FocusHandle, FontWeight, Global, KeyBinding,
    SharedString, Subscription, Window, WindowHandle, actions, div, linear_color_stop,
    linear_gradient, prelude::*, px, size,
};
use serde_json::{Value, json};
use tokio::sync::watch;
use videorc_app_core::desktop::capture_protection::{
    HideMethod, WindowRole, stream_manager_hide_method,
};
use videorc_app_core::desktop::permissions::PermissionPlatform;
use videorc_app_core::protocol::{Banner, RecordingState, ScreenPrivacy, SoundboardState};
use videorc_app_core::stream_manager::completions::{BannerRef, DEFAULT_CLIP_SECONDS, SoundRef};
use videorc_app_core::stream_manager::copy::WINDOW_NAME;
use videorc_app_core::stream_manager::dashboard::{LiveDashboard, SessionState};
use videorc_app_core::studio::StudioBackend;
use videorc_app_core::studio::families::{self, StatsLayout};
use videorc_app_core::studio::remote::RemoteStreamManager;
use videorc_app_core::studio::remote_app::{HoldAction, stream_manager_hold_action};
use videorc_app_core::studio::scene_on_stream::HeardScreenPrivacy;
use videorc_app_core::studio::screen_privacy_press::ScreenPrivacyPress;
use videorc_app_core::studio::transport::StatusTone as CoreStatusTone;
use videorc_kit::badge::{Badge, BadgeVariant, plate_shadows};
use videorc_kit::button::{Button, ButtonVariant};
use videorc_kit::chrome::box_shadow;
use videorc_kit::status_dot::{StatusDot, StatusTone};
use videorc_kit::{
    theme::{self, hsla, with_alpha},
    toast::{ToastData, ToastKind},
    tokens::{Shadow, Theme, radius, size as token_size},
    window,
    window_frame::{WindowFrame, WindowHeader},
};

use super::activity::{ActivityEvent, ActivityPane};
use super::chat::{self, ChatPane, MarkerContextState};
use super::cohost::{self, SidekickEvent};
use super::frame::{DEFAULT_HEIGHT, DEFAULT_WIDTH, StreamManagerFrame};
use super::layout::{
    MIN_HEIGHT, MIN_WIDTH, Pane, RightPane, SidekickStatus, Slot, Tier, Unseen, activity_on_stream,
    right_pane_width, sidekick_dot, sidekick_dot_label, slot, tabs, unseen_badge,
};
use super::panes::{PaneKey, Panes, composer_available, key_runs};
use super::person_card::{PersonCardHost, PersonCardTarget};
use super::rows::OnPerson;
use videorc_app_core::stream_manager::activity::{
    ActivityItem, StreamFollows, activity_items, chat_per_minute, follows_this_stream,
    with_live_follows,
};
use videorc_app_core::stream_manager::cards::KeyFocus;

use super::sidekick::SidekickPane;
use super::stats::{PastSession, StatsView, stats_bar};
use super::status::status_bar;
use crate::app::hide::HideFromStream;
use crate::app::menus::ToggleStreamManager;
use crate::platform;
use crate::screens::screen_privacy::{self, ShowsScreenPrivacy};
use crate::screens::stream_manager::SharedStudio;

actions!(stream_manager, [ShowSidekick, SearchChat, WriteInChat]);

/// The dashboard with the named follows that arrived after each platform's
/// last read already in its total (`withLiveFollows`), the Activity rows, and
/// the followers' "+N".
fn board_and_activity(
    board: &LiveDashboard,
    studio: &SharedStudio,
) -> (LiveDashboard, Vec<ActivityItem>, StreamFollows) {
    let chat = studio.live_chat_now();
    let messages: Vec<_> = chat.messages.iter().cloned().collect();
    let mut board = board.clone();
    if let Some(audience) = board.audience.as_ref() {
        board.audience = Some(with_live_follows(audience, &messages));
    }
    let items = activity_items(&messages, &board.destination_events);
    let follows = follows_this_stream(&items, board.audience.as_ref(), board.started_at.as_deref());
    (board, items, follows)
}

pub const KEY_CONTEXT: &str = "StreamManager";
/// `WINDOW_NAMES.streamManager`.
pub const TITLE: &str = WINDOW_NAME;

/// The one window, its frame file, dashboard store, and whether the quit
/// is closing it.
struct Open {
    frame: StreamManagerFrame,
    app_id: &'static str,
    dashboard: watch::Receiver<LiveDashboard>,
    studio: SharedStudio,
    runtime: tokio::runtime::Handle,
    window: Option<WindowHandle<StreamManager>>,
    quitting: bool,
    /// Viewers really don't see the open window (the remotes' Hidden
    /// title, `streamManagerHiddenFromViewers`).
    hidden_from_viewers: bool,
    /// Hide from stream, remembered while the window is closed too (main's
    /// `commentsWindowHiddenFromStream`): read from the frame file at launch,
    /// kept here so it holds when the file is off (a smoke run).
    hidden_from_stream: bool,
    place: RemoteStreamManager,
}

impl Global for Open {}

/// The window's keys and menu command, and the window itself when it was
/// open at the last quit. Call once the main window is up.
pub fn install(
    cx: &mut App,
    frame: StreamManagerFrame,
    app_id: &'static str,
    dashboard: watch::Receiver<LiveDashboard>,
    studio: SharedStudio,
    runtime: tokio::runtime::Handle,
) {
    cx.bind_keys([
        KeyBinding::new(secondary!("j"), ShowSidekick, Some(KEY_CONTEXT)),
        KeyBinding::new(secondary!("f"), SearchChat, Some(KEY_CONTEXT)),
        KeyBinding::new(secondary!("l"), WriteInChat, Some(KEY_CONTEXT)),
    ]);
    cohost::bind_keys(cx);
    chat::bind_list_keys(cx);
    let reopens = frame.reopens();
    let hidden_from_stream = frame.hidden_from_stream();
    cx.set_global(Open {
        frame,
        app_id,
        dashboard,
        studio,
        runtime,
        window: None,
        quitting: false,
        hidden_from_viewers: false,
        hidden_from_stream,
        place: RemoteStreamManager::default(),
    });
    cx.on_action(|_: &ToggleStreamManager, cx| cx.defer(toggle));
    cx.on_window_closed(|cx, id| {
        let open = cx.global_mut::<Open>();
        if open.window.is_some_and(|window| window.window_id() == id) {
            open.window = None;
            open.frame.closed(open.quitting);
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        let open = cx.global_mut::<Open>();
        if open.window.is_some() && !open.quitting {
            open.quitting = true;
            open.frame.closed(true);
        }
        async {}
    })
    .detach();
    if reopens {
        show(cx);
    }
}

/// The open window's view, for the smoke window commands.
pub fn view(cx: &App) -> Option<WindowHandle<StreamManager>> {
    cx.try_global::<Open>().and_then(|open| open.window)
}

/// The open window, for the smoke driver; `None` while it is closed.
pub fn handle(cx: &App) -> Option<gpui::AnyWindowHandle> {
    cx.try_global::<Open>()
        .and_then(|open| open.window)
        .map(Into::into)
}

/// Hide from stream as ⌘K reads it (P100, plan 215 D6): the remembered
/// switch, with the window open or closed, and how this platform hides a
/// window. None before [`install`].
pub fn hidden_from_stream(cx: &App) -> Option<(bool, HideMethod)> {
    let open = cx.try_global::<Open>()?;
    Some((
        open.hidden_from_stream,
        stream_manager_hide_method(PermissionPlatform::current().as_str()),
    ))
}

/// ⌘K's Hide/Show Stream Manager from stream
/// (`setCommentsWindowHiddenFromStream`): the open window's own switch, or,
/// while it is closed, the remembered one its next opening applies. Nothing
/// where a window can't be hidden.
pub fn set_hidden_from_stream(hidden: bool, cx: &mut App) {
    let Some(open) = cx.try_global::<Open>() else {
        return;
    };
    if stream_manager_hide_method(PermissionPlatform::current().as_str()) == HideMethod::Unsupported
    {
        return;
    }
    match open.window {
        Some(window) => {
            let _ = window.update(cx, |sm, window, cx| sm.set_hidden(hidden, window, cx));
        }
        None => {
            open.frame.set_hidden_from_stream(hidden);
            cx.global_mut::<Open>().hidden_from_stream = hidden;
        }
    }
}

/// Closes the window when it is open, opens it otherwise
/// (`toggleCommentsWindow`).
pub fn toggle(cx: &mut App) {
    let open = cx.global::<Open>().window;
    match open {
        Some(window) => {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
        None => show(cx),
    }
}

/// Brings the window forward, opening it first when it is closed.
pub fn show(cx: &mut App) {
    show_at(None, true, cx);
}

/// About a viewer, from the Studio's chat: the window comes forward with
/// their card open, on "Same person as…" when `start_in_link`.
pub fn show_person(target: PersonCardTarget, start_in_link: bool, cx: &mut App) {
    show(cx);
    let Some(window) = cx.global::<Open>().window else {
        return;
    };
    let _ = window.update(cx, |sm, window, cx| {
        sm.person_card
            .update(cx, |card, cx| card.open(target, start_in_link, window, cx));
    });
}

fn show_at(target: Option<gpui::Bounds<gpui::Pixels>>, focus: bool, cx: &mut App) {
    let open = cx.global::<Open>().window;
    if let Some(window) = open {
        let _ = window.update(cx, |_, window, _| {
            if focus {
                window.activate_window();
            }
        });
        return;
    }
    let (frame, app_id, dashboard, studio, runtime) = {
        let open = cx.global::<Open>();
        (
            open.frame.clone(),
            open.app_id,
            open.dashboard.clone(),
            open.studio.clone(),
            open.runtime.clone(),
        )
    };
    let saved = frame.opening(cx);
    let (bounds, min_size) = crate::app::frames::clamp_opening_bounds(
        target.or(saved),
        (DEFAULT_WIDTH, DEFAULT_HEIGHT),
        (f64::from(MIN_WIDTH), f64::from(MIN_HEIGHT)),
        cx,
    );
    let mut options = window::options(TITLE, bounds);
    options.focus = focus;
    options.show = target.is_none();
    options.window_min_size = Some(min_size);
    options.app_id = Some(app_id.into());
    let opened = cx.open_window(options, move |window, cx| {
        crate::platform::install_title_bar_appearance_sync(window, cx);
        cx.new(|cx| StreamManager::new(frame, dashboard, studio, runtime, window, cx))
    });
    match opened {
        Ok(window) => cx.global_mut::<Open>().window = Some(window),
        Err(error) => eprintln!("[videorc-app] the Stream Manager did not open: {error:#}"),
    }
    refresh_remote_place(cx);
    crate::app::remote_keys::report(cx);
}

/// The Stream Manager Screen key held (`frontOrCloseCommentsWindow`): the
/// window the streamer is using closes, else it comes to the front, opened
/// when it is closed. False when the window isn't installed.
pub fn front_or_close(cx: &mut App) -> bool {
    let Some(window) = cx.try_global::<Open>().map(|open| open.window) else {
        return false;
    };
    // GPUI can't tell a minimized window; a focused one is showing.
    let focused = window
        .and_then(|window| {
            window
                .update(cx, |_, window, _| window.is_window_active())
                .ok()
        })
        .unwrap_or(false);
    let open = window.is_some();
    match stream_manager_hold_action(open, open, focused) {
        HoldAction::Close => toggle(cx),
        HoldAction::Front => show(cx),
    }
    true
}

/// Where the remotes see the Stream Manager. Updated on placement and native
/// window events; geometry and application identifiers never leave the app.
pub fn remote_place(cx: &App) -> RemoteStreamManager {
    let Some(open) = cx.try_global::<Open>() else {
        return RemoteStreamManager::default();
    };
    if open.window.is_none() {
        return RemoteStreamManager::default();
    }
    let mut place = open.place.clone();
    place.hidden_from_stream = place.visible && open.hidden_from_viewers;
    place
}

/// Whether the streamer can see the window (`commentsWindow.open &&
/// commentsWindow.visible`), as its last placement or native event said.
pub fn showing(cx: &App) -> bool {
    cx.try_global::<Open>()
        .is_some_and(|open| open.window.is_some() && open.place.visible)
}

/// Calls `then` whenever what [`showing`] reads may have changed.
pub fn on_showing<T: 'static>(
    cx: &mut Context<T>,
    then: impl FnMut(&mut T, &mut Context<T>) + 'static,
) {
    cx.observe_global::<Open>(then).detach();
}

fn current_screen_frame(
    window: &Window,
    cx: &App,
) -> Option<(String, videorc_app_core::desktop::window_frames::Rect)> {
    let frame = platform::current().window_frame(window).ok()?;
    let displays = crate::app::frames::remote_displays(cx);
    let screen_id = videorc_app_core::studio::remote_screens::screen_for_frame(frame, &displays)?;
    Some((screen_id.to_owned(), frame))
}

fn note_place(window: &Window, cx: &mut App) {
    let place = RemoteStreamManager {
        screen_id: current_screen_frame(window, cx).map(|(id, _)| id),
        visible: platform::current().window_shown(window),
        hidden_from_stream: false,
    };
    cx.global_mut::<Open>().place = place;
    cx.defer(|cx| crate::app::remote_keys::report(cx));
}

fn refresh_remote_place(cx: &mut App) {
    if let Some(handle) = handle(cx) {
        let _ = handle.update(cx, |_, window, cx| note_place(window, cx));
    }
}

/// Electron's tap: revalidate live displays, place before showing, and only
/// acknowledge when the native frame is on the chosen display.
pub fn screen_swap(
    presenting: &str,
    monitor: &str,
    cx: &mut App,
) -> videorc_app_core::studio::remote::IntentOutcome {
    use crate::app::frames::{bounds_of, remote_displays};
    use videorc_app_core::studio::remote::{accepted, copy, refused};
    use videorc_app_core::studio::remote_app::screen_swap_refusal;
    use videorc_app_core::studio::remote_screens::{destination, frame_on_screen, screen_options};
    let displays = remote_displays(cx);
    if let Some(reason) = screen_swap_refusal(
        &json!({"presentingScreen": presenting, "monitorScreen": monitor}),
        &screen_options(&displays),
        crate::app::remote_keys::screen_moves(),
    ) {
        return refused(reason);
    }
    if !cx.has_global::<Open>() {
        return refused(copy::WINDOW_MISSING);
    }
    refresh_remote_place(cx);
    let (id, focus) = destination(&remote_place(cx), presenting, monitor);
    let Some(display) = displays.iter().find(|d| d.id == id) else {
        return refused(copy::SCREEN_MISSING);
    };
    let frame_store = cx.global::<Open>().frame.clone();
    let current = handle(cx)
        .and_then(|handle| {
            handle
                .update(cx, |_, window, _| platform::current().window_frame(window))
                .ok()
                .and_then(Result::ok)
        })
        .or_else(|| frame_store.last_frame())
        .unwrap_or_else(|| {
            videorc_app_core::desktop::window_frames::Rect::new(
                0.,
                0.,
                DEFAULT_WIDTH,
                DEFAULT_HEIGHT,
            )
        });
    if let Some(previous) = remote_place(cx).screen_id {
        frame_store.remember_screen(&previous, current);
    }
    let frame = frame_on_screen(current, frame_store.on_screen(id), display.work_area);
    let existing = handle(cx);
    let own_before = cx
        .active_window()
        .filter(|active| existing.is_some_and(|own| own.window_id() != active.window_id()));
    let restore_focus = existing
        .and_then(|handle| {
            handle
                .update(cx, |_, window, _| {
                    window.is_window_active() || !platform::current().window_shown(window)
                })
                .ok()
        })
        .unwrap_or(false);
    show_at(Some(bounds_of(frame)), false, cx);
    let Some(handle) = handle(cx) else {
        return refused(copy::WINDOW_MISSING);
    };
    let moved = handle.update(cx, |_, window, cx| {
        let scale = if cfg!(target_os = "windows") {
            f64::from(window.scale_factor())
        } else {
            1.
        };
        window.resize(size(
            px((frame.width / scale) as f32),
            px((frame.height / scale) as f32),
        ));
        let target = platform::ScreenFrame {
            x: frame.x,
            y: frame.y,
            width: frame.width,
            height: frame.height,
        };
        platform::current().set_remote_window_frame(window, target)?;
        // AppKit's setFrame and Windows' SetWindowPos call GPUI's resize
        // callback synchronously, and that callback drops the resize while
        // this update holds the app. Without this, GPUI keeps the old screen's
        // viewport size and scale and draws them into the new frame (a
        // portrait layout stretched over a landscape screen). X11 reports
        // later through ConfigureNotify; reading the bounds now is harmless.
        window.bounds_changed(cx);
        platform::current().show_window(window, focus)?;
        if focus {
            window.activate_window();
        }
        // Native bounds are synchronous, unlike GPUI's cached display ID.
        let actual = platform::current().window_frame(window)?;
        let center_x = actual.x + actual.width / 2.;
        let center_y = actual.y + actual.height / 2.;
        let bounds = display.bounds;
        if center_x < bounds.x
            || center_x >= bounds.x + bounds.width
            || center_y < bounds.y
            || center_y >= bounds.y + bounds.height
        {
            return Err(copy::STREAM_MANAGER_NOT_MOVED.to_string());
        }
        cx.global_mut::<Open>().place = RemoteStreamManager {
            screen_id: Some(id.to_string()),
            visible: true,
            hidden_from_stream: false,
        };
        frame_store.remember_screen(id, actual);
        Ok(())
    });
    match moved {
        Ok(Ok(())) => {
            if !focus && restore_focus {
                if let Some(own) = own_before {
                    let _ = own.update(cx, |_, window, _| window.activate_window());
                } else {
                    let _ = handle.update(cx, |_, window, _| {
                        platform::current().return_screen_key_focus(window)
                    });
                }
            }
            accepted()
        }
        error => {
            eprintln!("[remote-control] Stream Manager placement failed: {error:?}");
            refused(copy::STREAM_MANAGER_NOT_MOVED)
        }
    }
}

/// Notes whether viewers don't see the window, for the remotes.
fn note_hidden_from_viewers(hidden: bool, method: HideMethod, cx: &mut App) {
    if cx.has_global::<Open>() {
        cx.global_mut::<Open>().hidden_from_viewers = hidden && method != HideMethod::Unsupported;
    }
    crate::app::remote_keys::report(cx);
}

/// What the keys' gates read. The chat driver fills the chat's half and
/// Sidekick's pane its own; until then ⌘L and ⌘J stay off.
#[derive(Debug, Clone, Copy, Default)]
struct Facts {
    sidekick_present: bool,
    in_history: bool,
    can_send: bool,
    live: bool,
    marker: bool,
}

impl Facts {
    fn composer_available(self) -> bool {
        composer_available(self.in_history, self.can_send, self.live, self.marker)
    }
}

pub struct StreamManager {
    frame: StreamManagerFrame,
    studio: SharedStudio,
    runtime: tokio::runtime::Handle,
    notices: gpui::Entity<crate::screens::notifications::Centre>,
    chat: gpui::Entity<ChatPane>,
    activity: gpui::Entity<ActivityPane>,
    sidekick: gpui::Entity<SidekickPane>,
    person_card: gpui::Entity<PersonCardHost>,
    panes: Panes,
    facts: Facts,
    /// The past session on the history bar while viewing one (P943).
    history: Option<PastSession>,
    stats: StatsView,
    stats_layout: StatsLayout,
    /// Activity tab unseen tracking owned by `window.rs` (leaves `activity.rs` untouched, P954).
    activity_seen_count: usize,
    activity_unseen: usize,
    activity_total: usize,
    #[cfg(debug_assertions)]
    seed_activity_on_stream: Option<bool>,
    #[cfg(debug_assertions)]
    seed_activity_unseen: Option<usize>,
    pinned: bool,
    hidden: bool,
    hide_method: HideMethod,
    /// Hide screen (frost) state from `screen.privacy.*`.
    privacy: HeardScreenPrivacy,
    /// Hears Hide screen for as long as the window lives.
    _privacy_follow: Option<gpui::Task<()>>,
    /// `None` while loading; empty when Images has none.
    banners: Option<Vec<BannerRow>>,
    /// `None` while loading; empty when Sounds has none.
    sounds: Option<Vec<SoundRow>>,
    /// The invisibility smoke's marker: the window painted edge to edge in
    /// one colour the artifact gate looks for (`comments-window-set-smoke-marker`).
    smoke_marker: Option<gpui::Hsla>,
    /// How often this window was drawn since it opened: its root view renders
    /// once a draw. `comments-window-state` reports it, as
    /// `main-window-state` reports `shellRenders` for the main window.
    renders: u64,
    focus: FocusHandle,
    _tab_focus: Subscription,
    _bounds: Subscription,
    /// Debounces per-screen `screenFrames` writes after a manual move/resize
    /// (Electron's `SCREEN_FRAME_SETTLE_MS = 400`, P1551).
    _screen_frame_settle: Option<gpui::Task<()>>,
    /// Sidekick's Reply, recap, Show on stream and Jump to message.
    _sidekick: Subscription,
    /// Activity's Thank in chat prefill (P988).
    _activity: Subscription,
}

impl ShowsScreenPrivacy for StreamManager {
    fn heard_privacy(&mut self) -> &mut HeardScreenPrivacy {
        &mut self.privacy
    }

    fn privacy_moved(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }
}

impl StreamManager {
    fn new(
        frame: StreamManagerFrame,
        mut dashboard: watch::Receiver<LiveDashboard>,
        studio: SharedStudio,
        runtime: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hub = cx
            .global::<crate::screens::notifications::Shared>()
            .0
            .clone();
        let notices = cx.new(|cx| {
            crate::screens::notifications::Centre::new(hub, "stream-manager", window, cx)
        });
        let toaster = notices.read(cx).toasts();
        let live = matches!(dashboard.borrow().session, SessionState::Live);
        let person_card =
            cx.new(|cx| PersonCardHost::new(studio.clone(), runtime.clone(), window, cx));
        let on_person: OnPerson = {
            let person_card = person_card.clone();
            Rc::new(move |target, start_in_link, window, app| {
                person_card.update(app, |host, cx| host.open(target, start_in_link, window, cx));
            })
        };
        let initial_marker = marker_context_from_studio(&studio);
        let chat = cx.new(|cx| {
            let mut pane = ChatPane::new(
                studio.clone(),
                runtime.clone(),
                studio.live_chat(),
                studio.moderation_operations(),
                toaster,
                live,
                on_person,
                window,
                cx,
            );
            pane.set_marker_context(initial_marker, cx);
            pane
        });
        let activity = cx.new(|cx| ActivityPane::new(studio.live_chat(), dashboard.clone(), cx));
        let activity_events = cx.subscribe_in(
            &activity,
            window,
            |sm, _, event: &ActivityEvent, window, cx| {
                let ActivityEvent::PrefillChat(text) = event;
                sm.panes.prefill();
                let text = text.clone();
                sm.chat.update(cx, |chat, cx| {
                    chat.prefill_draft(text, cx);
                    chat.focus_composer(window, cx);
                });
                cx.notify();
            },
        );
        let focus = cx.focus_handle();
        let user_data_dir = frame.user_data_dir();
        let sidekick = cx.new(|cx| {
            SidekickPane::new(
                studio.clone(),
                runtime.clone(),
                user_data_dir,
                focus.clone(),
                window,
                cx,
            )
        });
        let sidekick_events = cx.subscribe_in(
            &sidekick,
            window,
            |sm, _, event: &SidekickEvent, window, cx| sm.on_sidekick(event, window, cx),
        );
        window.focus(&focus, cx);
        frame.moved(window);
        if let Some((screen_id, rect)) = current_screen_frame(window, cx) {
            frame.note_screen(screen_id, rect);
        }
        let bounds = cx.observe_window_bounds(window, {
            let frame = frame.clone();
            move |this, window, cx| {
                frame.moved(window);
                if let Some((screen_id, rect)) = current_screen_frame(window, cx) {
                    frame.note_screen(screen_id, rect);
                }
                this.schedule_screen_frame_persist(cx);
                note_place(window, cx);
            }
        });
        window
            .observe_window_visibility(|_, window, cx| note_place(window, cx))
            .detach();
        window
            .observe_window_display(|window, cx| note_place(window, cx))
            .detach();
        let pinned = frame.always_on_top();
        let hidden = cx.try_global::<Open>().map_or_else(
            || frame.hidden_from_stream(),
            |open| open.hidden_from_stream,
        );
        let hide_method = stream_manager_hide_method(PermissionPlatform::current().as_str());
        let _ = platform::current().set_keep_on_top(window, pinned);
        if hide_method != HideMethod::Unsupported {
            let _ = HideFromStream::apply(window, WindowRole::Comments, hidden, cx);
        }
        note_hidden_from_viewers(hidden, hide_method, cx);
        let now = chrono::Utc::now().timestamp_millis();
        let stats = {
            let (board, _, follows) = board_and_activity(&dashboard.borrow(), &studio);
            let pace = chat_per_minute(studio.live_chat_now().messages.as_slice(), now);
            StatsView::from_dashboard(&board, &follows, pace, now)
        };
        let stats_layout = studio.read_ui_settings(families::stats_layout);
        cx.spawn(async move |this, cx| {
            loop {
                tokio::select! {
                    changed = dashboard.changed() => {
                        if changed.is_err() {
                            break;
                        }
                    }
                    _ = cx.background_executor().timer(Duration::from_secs(1)) => {}
                }
                let board = dashboard.borrow().clone();
                let now = chrono::Utc::now().timestamp_millis();
                let live = matches!(board.session, SessionState::Live);
                let alive = this.update(cx, |sm, cx| {
                    let (board, items, follows) = board_and_activity(&board, &sm.studio);
                    let pace = chat_per_minute(sm.studio.live_chat_now().messages.as_slice(), now);
                    let next = StatsView::from_dashboard(&board, &follows, pace, now);
                    let mut changed = sm.stats != next || sm.facts.live != live;
                    sm.stats = next;
                    sm.facts.live = live;
                    sm.facts.marker = !sm.facts.in_history;
                    let activity_total = items.len();
                    if activity_total != sm.activity_total {
                        sm.activity_total = activity_total;
                        // The tab's count: no pane redraws for it.
                        changed = true;
                        if activity_total > sm.activity_seen_count {
                            sm.activity_unseen = activity_total - sm.activity_seen_count;
                        }
                    }
                    let marker_ctx = marker_context_from_studio(&sm.studio);
                    sm.chat.update(cx, |chat, cx| {
                        chat.set_live(live, cx);
                        chat.set_marker_context(marker_ctx, cx);
                    });
                    sm.facts.can_send = true;
                    if changed {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        // Banners menu: seed from `banners.list`.
        {
            let studio = studio.clone();
            let runtime = runtime.clone();
            cx.spawn(async move |this, cx| {
                let answer = runtime.spawn(async move { studio.banners().await }).await;
                let rows = match answer {
                    Ok(Ok(value)) => Some(parse_banner_rows(value)),
                    _ => Some(Vec::new()),
                };
                let _ = this.update(cx, |sm, cx| {
                    sm.banners = rows;
                    sm.sync_composer_refs(cx);
                    cx.notify();
                });
            })
            .detach();
        }
        // Sounds menu: seed from `sounds.list`.
        {
            let studio = studio.clone();
            let runtime = runtime.clone();
            cx.spawn(async move |this, cx| {
                let answer = runtime
                    .spawn(async move { studio.backend().sounds_list().await })
                    .await;
                let rows = match answer {
                    Ok(Ok(board)) => Some(sound_rows(&board)),
                    _ => Some(Vec::new()),
                };
                let _ = this.update(cx, |sm, cx| {
                    sm.sounds = rows;
                    sm.sync_composer_refs(cx);
                    cx.notify();
                });
            })
            .detach();
        }
        let mut manager = Self {
            _tab_focus: crate::app::tab_focus::install(window, cx),
            frame,
            studio,
            runtime,
            notices,
            chat,
            activity,
            sidekick,
            person_card,
            panes: Panes::default(),
            facts: Facts {
                can_send: true,
                marker: true,
                live,
                sidekick_present: true,
                ..Facts::default()
            },
            history: None,
            stats,
            stats_layout,
            activity_seen_count: 0,
            activity_unseen: 0,
            activity_total: 0,
            #[cfg(debug_assertions)]
            seed_activity_on_stream: None,
            #[cfg(debug_assertions)]
            seed_activity_unseen: None,
            pinned,
            hidden,
            hide_method,
            privacy: HeardScreenPrivacy::default(),
            _privacy_follow: None,
            banners: None,
            sounds: None,
            smoke_marker: None,
            renders: 0,
            focus,
            _bounds: bounds,
            _screen_frame_settle: None,
            _sidekick: sidekick_events,
            _activity: activity_events,
        };
        let (studio, runtime) = (manager.studio.clone(), manager.runtime.clone());
        manager._privacy_follow = Some(screen_privacy::watch(&mut manager, studio, runtime, cx));
        manager
    }

    fn schedule_screen_frame_persist(&mut self, cx: &mut Context<Self>) {
        self._screen_frame_settle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let _ = this.update(cx, |sm, _| sm.frame.persist_moved());
        }));
    }

    /// Sidekick's asks of the chat pane: a draft in the composer (Chat
    /// comes forward), a question's message on stream, a flagged message
    /// in view.
    fn on_sidekick(&mut self, event: &SidekickEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            SidekickEvent::Prefill(text) => {
                self.panes.prefill();
                let text = text.clone();
                self.chat.update(cx, |chat, cx| {
                    chat.prefill(text, cx);
                    chat.focus_composer(window, cx);
                });
            }
            SidekickEvent::ShowOnStream(id) => {
                self.chat.update(cx, |chat, cx| {
                    chat.press_highlight(id, cx);
                });
            }
            SidekickEvent::JumpTo(id) => {
                self.panes.pick(Pane::Chat);
                self.chat.update(cx, |chat, cx| chat.jump_to(id, cx));
            }
            SidekickEvent::RemoveFromChat(id) => {
                self.chat
                    .update(cx, |chat, cx| chat.remove_from_chat(id, window, cx));
            }
            SidekickEvent::ShowMilestone(milestone) => {
                self.chat
                    .update(cx, |chat, cx| chat.press_milestone(milestone.clone(), cx));
            }
            SidekickEvent::QuestionMessages(ids) => {
                let ids = ids.clone();
                self.chat
                    .update(cx, |chat, cx| chat.set_question_messages(ids, cx));
            }
            SidekickEvent::FlagMarks(marks) => {
                let marks = marks.clone();
                self.chat
                    .update(cx, |chat, cx| chat.set_flag_marks(marks, cx));
            }
            SidekickEvent::Toasts(toasts) => {
                // Plain, never tinted; keyed, so a newer one replaces the
                // one shown (`toast(text, { id })`).
                let toaster = self.notices.read(cx).toasts();
                for toast in toasts {
                    let data = ToastData::new(ToastKind::Plain, toast.message.clone());
                    toaster.update(cx, |toaster, cx| toaster.show(toast.id, data, window, cx));
                }
            }
        }
        cx.notify();
    }

    /// Leave History and return to the live session (P943).
    fn back_to_live(&mut self, cx: &mut Context<Self>) {
        self.history = None;
        self.facts.in_history = false;
        self.facts.marker = true;
        self.chat.update(cx, |chat, cx| chat.leave_history(cx));
        cx.notify();
    }

    /// Library ⋯ → Open in Stream Manager (`openSessionCommentsWindow`): a
    /// past session's chat in History, with its title and start on the bar.
    pub fn open_history(
        &mut self,
        session_id: String,
        past: PastSession,
        messages: Vec<videorc_app_core::chat::model::LiveChatMessage>,
        cx: &mut Context<Self>,
    ) {
        self.history = Some(past);
        self.facts.in_history = true;
        self.facts.marker = false;
        self.panes.pick(Pane::Chat);
        self.chat
            .update(cx, |chat, cx| chat.show_history(session_id, messages, cx));
        cx.notify();
    }

    fn sync_composer_refs(&mut self, cx: &mut Context<Self>) {
        let banners = self
            .banners
            .as_ref()
            .map(|list| {
                list.iter()
                    .map(|b| BannerRef {
                        id: b.id.clone(),
                        name: b.name.clone(),
                        shown: b.shown,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let sounds = self
            .sounds
            .as_ref()
            .map(|list| {
                list.iter()
                    .map(|s| SoundRef {
                        id: s.id.clone(),
                        name: s.name.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.chat.update(cx, |chat, cx| {
            chat.set_banners_and_sounds(banners, sounds, cx)
        });
    }

    fn apply_stats_layout(&mut self, layout: StatsLayout, cx: &mut Context<Self>) {
        if self.stats_layout == layout {
            return;
        }
        self.stats_layout = layout.clone();
        let studio = self.studio.clone();
        let write = families::save_stats_layout(&layout);
        self.runtime.spawn(async move {
            let _ = studio.write_settings(vec![write]).await;
        });
        cx.notify();
    }

    fn refresh_banners(&mut self, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let answer = runtime.spawn(async move { studio.banners().await }).await;
            let rows = match answer {
                Ok(Ok(value)) => Some(parse_banner_rows(value)),
                _ => Some(Vec::new()),
            };
            let _ = this.update(cx, |sm, cx| {
                sm.banners = rows;
                sm.sync_composer_refs(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn set_screen_hidden(&mut self, hide: bool, cx: &mut Context<Self>) {
        if self.privacy.now().unavailable.is_some() {
            return;
        }
        let studio = self.studio.clone();
        let turn = studio.screen_privacy_turn();
        let press = ScreenPrivacyPress::hidden(hide);
        let job = self
            .runtime
            .spawn(async move { studio.press_screen_privacy(turn, press).await });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(value)) = job.await else {
                return;
            };
            let Ok(privacy) = serde_json::from_value::<ScreenPrivacy>(value) else {
                return;
            };
            let _ = this.update(cx, |sm, cx| screen_privacy::answered(sm, privacy, cx));
        })
        .detach();
    }

    fn set_pinned(&mut self, pinned: bool, window: &Window, cx: &mut Context<Self>) {
        self.pinned = pinned;
        self.frame.set_always_on_top(pinned);
        let _ = platform::current().set_keep_on_top(window, pinned);
        cx.notify();
    }

    fn set_hidden(&mut self, hidden: bool, window: &Window, cx: &mut Context<Self>) {
        if self.hide_method == HideMethod::Unsupported {
            return;
        }
        self.hidden = hidden;
        self.frame.set_hidden_from_stream(hidden);
        if cx.has_global::<Open>() {
            cx.global_mut::<Open>().hidden_from_stream = hidden;
        }
        let _ = HideFromStream::apply(window, WindowRole::Comments, hidden, cx);
        note_hidden_from_viewers(hidden, self.hide_method, cx);
        cx.notify();
    }

    /// `comments-window-state`'s view half (Electron's `commentsWindowState`).
    pub fn smoke_state(&self, window: &Window, cx: &App) -> Value {
        json!({
            "alwaysOnTop": self.pinned,
            "hiddenFromStream": self.hidden,
            "hideFromStreamMethod": self.hide_method.id(),
            // Content protection is the Stream Manager's hide only where that
            // is the method (Windows); macOS keeps it off and filters instead.
            "protected": self.hidden && self.hide_method == HideMethod::ContentProtection,
            "captureProtectionMarkerInstalled": self.smoke_marker.is_some(),
            "windowId": platform::current().capture_window_id(window),
            "highlightAnchor": self.chat.read(cx).anchor().id(),
            "streamManagerRenders": self.renders,
        })
    }

    /// The status bar's corner pick, kept by the chat pane that sends the
    /// highlight.
    fn pick_anchor(&mut self, corner: super::chat::HighlightAnchor, cx: &mut Context<Self>) {
        self.chat
            .update(cx, |chat, cx| chat.pick_anchor(corner, cx));
        cx.notify();
    }

    /// `comments-window-set-highlight-anchor`: the status bar's pick.
    pub fn smoke_set_anchor(&mut self, anchor: &str, cx: &mut Context<Self>) {
        self.pick_anchor(super::chat::HighlightAnchor::parse(Some(anchor)), cx);
    }

    /// `comments-window-click-message {messageId}`: the row's own click.
    pub fn smoke_click_message(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        self.chat
            .update(cx, |chat, cx| chat.press_highlight(id, cx))
    }

    pub fn smoke_push_snapshot(
        &mut self,
        fixture: &videorc_app_core::smoke::comments::SnapshotFixture,
        cx: &mut Context<Self>,
    ) {
        self.facts.in_history = fixture.history;
        self.history = fixture.history.then(|| {
            let started_at = fixture.mode["startedAt"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            PastSession {
                title: fixture.mode["title"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                started: started_at.clone(),
                started_at,
            }
        });
        self.panes.pick(Pane::Chat);
        self.chat
            .update(cx, |chat, cx| chat.smoke_push_snapshot(fixture, cx));
        cx.notify();
    }

    /// `comments-window-reader-state`.
    pub fn smoke_reader_state(&self, cx: &App) -> Value {
        self.chat.read(cx).smoke_reader_state()
    }

    /// `comments-window-submit-message`.
    pub fn smoke_submit_message(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        self.chat
            .update(cx, |chat, cx| chat.smoke_submit_message(text, cx))
    }

    #[cfg(debug_assertions)]
    pub fn parity_seed(
        &mut self,
        params: &serde_json::Map<String, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clear = params.get("clear").and_then(Value::as_bool) == Some(true);
        if clear {
            self.seed_activity_on_stream = None;
            self.seed_activity_unseen = None;
            self.person_card
                .update(cx, |host, cx| host.close(window, cx));
        }
        if let Some(pane) = params.get("pane").and_then(Value::as_str) {
            match pane {
                "chat" => self.panes.pick(Pane::Chat),
                "activity" => self.panes.pick(Pane::Activity),
                "sidekick" => self.panes.pick(Pane::Sidekick),
                _ => {}
            }
        }
        if let Some(right) = params.get("rightPane").and_then(Value::as_str) {
            match right {
                "activity" => self.panes.pick_right(RightPane::Activity),
                "sidekick" => self.panes.pick_right(RightPane::Sidekick),
                _ => {}
            }
        }
        let tab_unseen = params.get("tabUnseen").and_then(Value::as_object);
        if let Some(u) = tab_unseen {
            if let Some(count) = u.get("activity").and_then(Value::as_u64) {
                self.seed_activity_unseen = Some(count as usize);
            }
            if let Some(on_stream) = u.get("activityOnStream").and_then(Value::as_bool) {
                self.seed_activity_on_stream = Some(on_stream);
            }
        }
        let sidekick_unseen = tab_unseen
            .and_then(|u| u.get("sidekick"))
            .and_then(Value::as_u64)
            .map(|c| c as usize);
        let composer = params.get("composer").and_then(Value::as_object);
        self.chat.update(cx, |chat, cx| {
            chat.parity_seed(clear, composer, tab_unseen, cx);
        });
        let sidekick = params.get("sidekick").and_then(Value::as_object);
        self.sidekick.update(cx, |pane, cx| {
            pane.parity_seed(clear, sidekick, sidekick_unseen, cx);
        });
        if let Some(person) = params.get("personCard").and_then(Value::as_object) {
            self.person_card.update(cx, |host, cx| {
                host.parity_seed(person, window, cx);
            });
        }
        cx.notify();
    }

    /// `comments-window-command-trace`.
    pub fn smoke_command_trace(&self, cx: &App) -> Value {
        self.chat.read(cx).smoke_command_trace()
    }

    /// `comments-window-set-hidden-from-stream`: the status bar's switch.
    pub fn smoke_set_hidden(&mut self, hidden: bool, window: &Window, cx: &mut Context<Self>) {
        self.set_hidden(hidden, window, cx);
    }

    /// `comments-window-set-smoke-marker`: paints the window `color`.
    pub fn smoke_set_marker(&mut self, color: gpui::Hsla, cx: &mut Context<Self>) {
        self.smoke_marker = Some(color);
        cx.notify();
    }

    fn run(&mut self, key: PaneKey, window: &mut Window, cx: &mut Context<Self>) {
        if !key_runs(
            key,
            self.facts.sidekick_present,
            self.facts.composer_available(),
        ) {
            cx.propagate();
            return;
        }
        let _focus = self.panes.key(key);
        match key {
            PaneKey::SearchChat => {
                self.chat
                    .update(cx, |chat, cx| chat.focus_search(window, cx));
            }
            PaneKey::WriteInChat => {
                self.chat
                    .update(cx, |chat, cx| chat.focus_composer(window, cx));
            }
            PaneKey::ShowSidekick => {
                self.sidekick
                    .update(cx, |pane, cx| pane.focus_list(window, cx));
            }
        }
        cx.notify();
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "Explicit pane assembly inputs keep tab badges and status dots decoupled"
    )]
    fn region(
        &self,
        pane: Pane,
        tier: Tier,
        width: f32,
        t: &Theme,
        border: gpui::Hsla,
        nudge: Option<gpui::AnyElement>,
        tab_meta: &PaneTabMeta,
        weak: gpui::WeakEntity<Self>,
    ) -> Option<gpui::AnyElement> {
        let body = match pane {
            // Sidekick's nudge sits under the chat composer (`CohostNudge`).
            Pane::Chat => div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .flex_col()
                // A flex column, so the chat fills the space between the stats
                // and the status bar and its list scrolls inside it (the
                // chat's own height pushed the status bar out of the window).
                .child(
                    div()
                        .flex_1()
                        .min_h(px(0.))
                        .flex()
                        .flex_col()
                        .child(self.chat.clone()),
                )
                .children(nudge)
                .into_any_element(),
            Pane::Activity => self.activity.clone().into_any_element(),
            Pane::Sidekick => self.sidekick.clone().into_any_element(),
        };
        let region = div().h_full().flex().flex_col().min_w(px(0.)).child(body);
        let region = match slot(pane, tier, self.panes.narrow(), self.panes.right()) {
            Slot::Hidden => return None,
            Slot::Whole | Slot::Left => region.flex_1(),
            Slot::Right => {
                // The right pane's tabs at Wide (`pane-tabs-wide`, P953, P954):
                // Activity, and Sidekick while it is present, with unseen badges
                // and status / "On stream" dots.
                let wide_panes = tabs(Tier::Wide, self.facts.sidekick_present);
                let selected_pane = self.panes.right().pane();
                let strip = pane_tabs(
                    "right-pane-tabs",
                    &wide_panes,
                    selected_pane,
                    tab_meta,
                    t,
                    move |picked, _, app| {
                        let right = match picked {
                            Pane::Sidekick => RightPane::Sidekick,
                            _ => RightPane::Activity,
                        };
                        let _ = weak.update(app, |sm, cx| {
                            sm.panes.pick_right(right);
                            cx.notify();
                        });
                    },
                );
                div()
                    .h_full()
                    .flex()
                    .flex_col()
                    .min_w(px(0.))
                    .flex_none()
                    .w(px(right_pane_width(width)))
                    .border_l_1()
                    .border_color(border)
                    // A flex row, so the tabs hug their triggers at the left
                    // (`TabsList` is `inline-flex w-fit`), not the pane width.
                    .child(
                        div()
                            .id("pane-tabs-wide")
                            .flex_none()
                            .flex()
                            .items_center()
                            .px(px(8.))
                            .py(px(6.))
                            .border_b_1()
                            .border_color(border)
                            .child(strip),
                    )
                    .child(region.flex_1().min_h(px(0.)))
            }
        };
        Some(region.into_any_element())
    }
}

use crate::app::tab_focus::TabRoot as _;

/// Badge and dot inputs for the pane tab strips (P952–P954).
struct PaneTabMeta {
    chat_unseen: Unseen,
    activity_unseen: Unseen,
    activity_on_stream: bool,
    sidekick_unseen: Unseen,
    sidekick_status: Option<SidekickStatus>,
    sidekick_alerts: usize,
}

fn kit_tone(tone: CoreStatusTone) -> StatusTone {
    match tone {
        CoreStatusTone::Good => StatusTone::Good,
        CoreStatusTone::Warn => StatusTone::Warn,
        CoreStatusTone::Error => StatusTone::Error,
        CoreStatusTone::Live => StatusTone::Live,
        CoreStatusTone::Neutral => StatusTone::Neutral,
    }
}

/// Renders the Stream Manager's pane tabs (Below-Wide `Chat / Activity /
/// Sidekick` or Wide `Activity / Sidekick`) with kit chrome styling, unseen
/// badges (`count`, `"99+"`, `"New"`), Sidekick's status dot + label, and
/// Activity's `"On stream"` dot (P952–P954).
fn pane_tabs(
    id: &'static str,
    list: &[Pane],
    selected: Pane,
    meta: &PaneTabMeta,
    t: &Theme,
    on_pick: impl Fn(Pane, &mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    let on_pick = Rc::new(on_pick);
    let count = list.len();
    let items = list.iter().enumerate().map(|(index, &pane)| {
        let is_selected = pane == selected;
        let on_pick = on_pick.clone();
        let unseen = match pane {
            Pane::Chat => meta.chat_unseen,
            Pane::Activity => meta.activity_unseen,
            Pane::Sidekick => meta.sidekick_unseen,
        };
        let badge = unseen_badge(unseen);
        let dot_el = match pane {
            Pane::Sidekick => {
                let tone = kit_tone(sidekick_dot(meta.sidekick_status, meta.sidekick_alerts));
                let dot_label = sidekick_dot_label(meta.sidekick_status);
                Some(
                    div()
                        .id(SharedString::from(format!("{id}-sidekick-dot-wrap")))
                        .flex()
                        .items_center()
                        .when_some(dot_label, |el, label| el.aria_label(label))
                        .child(
                            StatusDot::new(SharedString::from(format!("{id}-sidekick-dot")))
                                .tone(tone),
                        )
                        .into_any_element(),
                )
            }
            Pane::Activity if meta.activity_on_stream => Some(
                div()
                    .id(SharedString::from(format!("{id}-activity-on-stream")))
                    .flex()
                    .items_center()
                    .aria_label("On stream")
                    .child(
                        StatusDot::new(SharedString::from(format!("{id}-on-stream-dot")))
                            .tone(StatusTone::Good),
                    )
                    .into_any_element(),
            ),
            _ => None,
        };
        let accessible_name = match (&badge, pane == Pane::Activity && meta.activity_on_stream) {
            (Some(b), true) => format!("{} · On stream · {b}", pane.label()),
            (Some(b), false) => format!("{} · {b}", pane.label()),
            (None, true) => format!("{} · On stream", pane.label()),
            (None, false) => pane.label().to_string(),
        };
        let tab = gpui_base::Tab::new(index)
            .accessibility_label(accessible_name)
            .selected(is_selected)
            .set_position(index + 1, count)
            .relative()
            .h_full()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .px(px(12.0))
            .rounded(px(radius::CHIP))
            .border_1()
            .border_color(gpui::transparent_black())
            .whitespace_nowrap()
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(hsla(if is_selected {
                t.foreground
            } else {
                t.muted_foreground
            }))
            .when(!is_selected, |tab| {
                tab.hover(|style| style.text_color(hsla(t.foreground)))
            })
            .on_click(move |_, window, cx| on_pick(pane, window, cx))
            .children(dot_el)
            .child(pane.label())
            .children(badge.map(|text| {
                Badge::new(text)
                    .variant(BadgeVariant::Outline)
                    .tabular_nums()
            }));
        if is_selected {
            tab.bg(linear_gradient(
                180.0,
                linear_color_stop(hsla(t.chrome_plate_top), 0.0),
                linear_color_stop(hsla(t.chrome_plate_bottom), 1.0),
            )
            .color_space(ColorSpace::Oklab))
                .shadow(plate_shadows(t))
        } else {
            tab
        }
    });
    gpui_base::Tabs::new(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(token_size::CONTROL))
        .p(px(2.0))
        .rounded(px(radius::ROW))
        .bg(hsla(with_alpha(t.foreground, 0.05)))
        .shadow(vec![box_shadow(&Shadow {
            inset: true,
            x: 0.0,
            y: 0.0,
            blur: 0.0,
            spread: 1.0,
            color: t.border,
        })])
        .children(items)
        .into_any_element()
}

fn marker_context_from_studio(studio: &SharedStudio) -> MarkerContextState {
    let snapshot = studio.snapshot();
    let cloud = studio.cloud_now();
    let room_open = videorc_app_core::studio::screen_views::talk_show_room_in(&cloud).open;
    let cloud_show_id = if room_open {
        cloud
            .status
            .as_ref()
            .filter(|status| status.on_air.as_ref().is_none_or(|o| o.this_device))
            .and_then(|status| status.show.as_ref())
            .map(|show| show.id.clone())
    } else {
        None
    };
    let status = &snapshot.session.status;
    let session_id = status.session_id.clone();
    let local_available = session_id.is_some()
        && matches!(
            status.state,
            RecordingState::Recording | RecordingState::Streaming
        )
        && !status.replay_only;
    let available = cloud_show_id.is_some() || local_available;
    let clip_available = cloud_show_id.is_some() || studio.clip_available_now();
    MarkerContextState {
        session_id,
        cloud_show_id,
        available,
        clip_available,
        clip_seconds: DEFAULT_CLIP_SECONDS,
        voice: None,
    }
}

impl Render for StreamManager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let width = f32::from(window.viewport_size().width);
        let tier = Tier::of(width);
        let t = theme::resolve(None, window, cx);
        let border = hsla(t.border);
        let mac = cfg!(target_os = "macos");
        // A new Sidekick card brings its pane forward while it sits behind
        // a tab, without taking focus; the panes come back once the cards
        // and their result lines are gone.
        let (card_ids, cards_active) = self.sidekick.read(cx).reveal_state();
        self.panes
            .cards(&card_ids, tier, self.facts.sidekick_present);
        self.panes.cards_settled(cards_active);
        // Keep each pane's visibility up to date so unseen badges clear when
        // shown and accumulate while behind a tab (P954).
        let chat_visible = self.panes.visible(Pane::Chat, tier);
        let activity_visible = self.panes.visible(Pane::Activity, tier);
        let sidekick_visible = self.panes.visible(Pane::Sidekick, tier);
        self.chat
            .update(cx, |chat, _| chat.set_pane_visible(chat_visible));
        if activity_visible {
            self.activity_seen_count = self.activity_total;
            self.activity_unseen = 0;
        }
        self.sidekick.update(cx, |sidekick, _| {
            sidekick.set_pane_visible(sidekick_visible)
        });
        let highlighted_id = self
            .chat
            .read(cx)
            .highlighted_message_id()
            .map(str::to_owned);
        let live_activity_highlight = highlighted_id.as_deref().is_some_and(|id| {
            self.studio.live_chat_now().messages.iter().any(|m| {
                m.id == id
                    && matches!(
                        m.event_type.as_str(),
                        "follow" | "redemption" | "power-up" | "raid" | "streak"
                    )
            })
        });
        #[cfg(debug_assertions)]
        let activity_only_highlight = self
            .seed_activity_on_stream
            .unwrap_or(live_activity_highlight);
        #[cfg(not(debug_assertions))]
        let activity_only_highlight = live_activity_highlight;
        let (sidekick_status, sidekick_alerts, sidekick_unseen) =
            self.sidekick.read(cx).tab_status();
        #[cfg(debug_assertions)]
        let activity_unseen_count = self.seed_activity_unseen.unwrap_or(self.activity_unseen);
        #[cfg(not(debug_assertions))]
        let activity_unseen_count = self.activity_unseen;
        #[cfg(debug_assertions)]
        let activity_on_stream_flag = self.seed_activity_on_stream == Some(true)
            || activity_on_stream(activity_visible, activity_only_highlight);
        #[cfg(not(debug_assertions))]
        let activity_on_stream_flag = activity_on_stream(activity_visible, activity_only_highlight);
        let tab_meta = PaneTabMeta {
            chat_unseen: self.chat.read(cx).pane_unseen(),
            activity_unseen: Unseen {
                count: activity_unseen_count,
                incomplete: false,
            },
            activity_on_stream: activity_on_stream_flag,
            sidekick_unseen,
            sidekick_status,
            sidekick_alerts,
        };
        let mut nudge = self
            .sidekick
            .update(cx, |pane, cx| pane.cohost_nudge(window, cx));
        let weak = cx.entity().downgrade();
        // Below Wide (Medium & Narrow): one tab strip picks Chat / Activity / Sidekick (P952).
        let narrow_tabs = (tier != Tier::Wide).then(|| {
            let narrow_panes = tabs(tier, self.facts.sidekick_present);
            let weak_pick = weak.clone();
            let strip = pane_tabs(
                "narrow-pane-tabs",
                &narrow_panes,
                self.panes.narrow(),
                &tab_meta,
                t,
                move |picked, _, app| {
                    let _ = weak_pick.update(app, |sm, cx| {
                        sm.panes.pick(picked);
                        cx.notify();
                    });
                },
            );
            div()
                .id("pane-tabs-narrow")
                .flex_none()
                .flex()
                .items_center()
                .px(px(8.))
                .py(px(6.))
                .border_b_1()
                .border_color(border)
                .child(strip)
        });
        let regions: Vec<gpui::AnyElement> = [Pane::Chat, Pane::Activity, Pane::Sidekick]
            .into_iter()
            .filter_map(|pane| {
                let nudge = if pane == Pane::Chat {
                    nudge.take()
                } else {
                    None
                };
                self.region(pane, tier, width, t, border, nudge, &tab_meta, weak.clone())
            })
            .collect();
        let pinned = self.pinned;
        let hidden = self.hidden;
        let hide_method = self.hide_method;
        let screen_hidden = self.privacy.now().hidden;
        let screen_blocked = self.privacy.now().unavailable.clone();
        let this = cx.entity().downgrade();
        let pin = this.clone();
        let hide = this.clone();
        let screen = this.clone();
        let corner_pick = this;
        let anchor = self.chat.read(cx).anchor();
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        let marker = self.smoke_marker;
        div().size_full().tab_root(cx).child(
            WindowFrame::new().child(
                div()
                    .size_full()
                    .relative()
                    .flex()
                    .flex_col()
                    .track_focus(&self.focus)
                    .key_context(KEY_CONTEXT)
                    .on_action(cx.listener(|this, _: &ShowSidekick, window, cx| {
                        this.run(PaneKey::ShowSidekick, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &SearchChat, window, cx| {
                        this.run(PaneKey::SearchChat, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &WriteInChat, window, cx| {
                        this.run(PaneKey::WriteInChat, window, cx)
                    }))
                    // Sidekick's cards take ↵, ⌫, Delete and 1 to 3 while nothing
                    // else has the keyboard, and Esc while a control (not a text
                    // field or an open menu: they take Esc first) has it. A key
                    // another handler took never reaches here.
                    .on_key_down(cx.listener(
                        move |this, event: &gpui::KeyDownEvent, window, cx| {
                            let focus = if this.focus.is_focused(window) {
                                KeyFocus::Window
                            } else {
                                KeyFocus::Control
                            };
                            let visible = this.panes.visible(Pane::Sidekick, Tier::of(width));
                            let answered = this.sidekick.update(cx, |pane, cx| {
                                pane.window_key(event, focus, visible, window, cx)
                            });
                            if answered {
                                cx.stop_propagation();
                            }
                        },
                    ))
                    .child(crate::app::titlebar::wrap_header(
                        WindowHeader::new(TITLE).mac(mac),
                    ))
                    .children(self.history.as_ref().map(|past| {
                        let entity = cx.entity();
                        div()
                            .id("history-bar")
                            .flex()
                            .flex_none()
                            .h(px(32.))
                            .items_center()
                            .gap(px(8.))
                            .px(px(12.))
                            .border_b_1()
                            .border_color(hsla(t.border))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_size(px(12.))
                                    .text_color(hsla(t.muted_foreground))
                                    .child(past.bar_text()),
                            )
                            .child(
                                Button::new("back-to-live")
                                    .label("Back to live")
                                    .variant(ButtonVariant::Outline)
                                    .on_click(move |_, _, cx| {
                                        entity.update(cx, |sm, cx| sm.back_to_live(cx));
                                    }),
                            )
                    }))
                    .child({
                        let this = cx.entity().downgrade();
                        let layout = self.stats_layout.clone();
                        let hidden = self.privacy.now().hidden;
                        let history_stats = self.history.as_ref().map(|past| {
                            let mut stats = self.stats.clone();
                            stats.apply_history(past);
                            stats
                        });
                        let stats = history_stats.as_ref().unwrap_or(&self.stats);
                        stats_bar(t, stats, &layout, width, hidden, move |next, app| {
                            let _ = this.update(app, |sm, cx| sm.apply_stats_layout(next, cx));
                        })
                    })
                    .children(narrow_tabs)
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(0.))
                            .flex()
                            .flex_row()
                            .children(regions),
                    )
                    .child(status_bar(
                        t,
                        &self.studio.live_chat_now().providers,
                        pinned,
                        hidden,
                        hide_method,
                        screen_hidden,
                        screen_blocked,
                        width,
                        move |next, _, window, app| {
                            let _ = pin.update(app, |this, cx| this.set_pinned(next, window, cx));
                        },
                        move |next, _, window, app| {
                            let _ = hide.update(app, |this, cx| this.set_hidden(next, window, cx));
                        },
                        move |hide, _window, app| {
                            let _ = screen.update(app, |this, cx| this.set_screen_hidden(hide, cx));
                        },
                        anchor,
                        move |corner, _window, app| {
                            let _ =
                                corner_pick.update(app, |this, cx| this.pick_anchor(corner, cx));
                        },
                        self.stats_layout.clone(),
                        {
                            let stats_menu = cx.entity().downgrade();
                            move |next, app| {
                                let _ = stats_menu
                                    .update(app, |sm, cx| sm.apply_stats_layout(next, cx));
                            }
                        },
                    ))
                    .child(self.person_card.clone())
                    // The toasts stay with assistive technology while a
                    // dialog (the narrow person card, Sidekick's consent)
                    // leaves the rest of the window out, as in the main
                    // window's shell (W193).
                    .child(
                        div()
                            .id("toast-layer")
                            .absolute()
                            .inset_0()
                            .aria_exposed_behind_modal()
                            .child(self.notices.read(cx).toasts()),
                    )
                    .when_some(marker, |root, color| {
                        root.child(div().absolute().inset_0().bg(color))
                    }),
            ),
        )
    }
}

/// One banner the composer's `/banner` knows (id, name, shown).
#[derive(Clone, Debug)]
pub struct BannerRow {
    pub id: String,
    pub name: String,
    pub shown: bool,
}

/// One sound the composer's `/sound` knows (id, name).
#[derive(Clone, Debug)]
pub struct SoundRow {
    pub id: String,
    pub name: String,
}

fn sound_rows(board: &SoundboardState) -> Vec<SoundRow> {
    board
        .sounds
        .iter()
        .map(|s| SoundRow {
            id: s.id.clone(),
            name: s.name.clone(),
        })
        .collect()
}

fn parse_banner_rows(value: Value) -> Vec<BannerRow> {
    let banners = if let Ok(list) = serde_json::from_value::<Vec<Banner>>(value.clone()) {
        list
    } else if let Some(list) = value
        .get("banners")
        .cloned()
        .and_then(|v| serde_json::from_value::<Vec<Banner>>(v).ok())
    {
        list
    } else {
        return Vec::new();
    };
    banners
        .into_iter()
        .map(|b| BannerRow {
            id: b.id,
            name: b.name,
            shown: b.shown,
        })
        .collect()
}

#[cfg(test)]
mod draw_tests;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{TestAppContext, VisualTestContext};
    use videorc_app_core::{
        BackendClient, BackendState, ClientConfig, Logger, Studio, StudioConfig,
    };

    use super::*;
    use crate::screens::notifications;
    use crate::test_backend;

    /// The app around the window, as far as the window needs it, and the
    /// window's own files.
    fn install_app(
        cx: &mut TestAppContext,
        studio: &SharedStudio,
        state: watch::Receiver<BackendState>,
        handle: tokio::runtime::Handle,
        name: &str,
    ) -> std::path::PathBuf {
        let accounts = crate::app::accounts::start(
            &handle,
            studio.backend().clone(),
            state.clone(),
            studio.clone(),
        );
        let dir = std::env::temp_dir().join(format!("videorc-{name}-{}", std::process::id()));
        cx.update(|cx| {
            videorc_kit::init(cx);
            crate::app::tab_focus::init(cx);
            let _ = HideFromStream::install(cx);
            crate::app::accounts::install(
                cx,
                crate::app::accounts::Shared {
                    accounts,
                    studio: studio.clone(),
                    runtime: handle.clone(),
                    web: crate::app::accounts::web_links(false),
                    development: false,
                },
            );
            let hub = cx
                .new(|cx| notifications::Hub::new(studio.clone(), handle.clone(), state, None, cx));
            cx.set_global(notifications::Shared(hub));
            let frame = StreamManagerFrame::new(&dir, Logger::silent());
            let dashboard = studio.dashboard();
            install(
                cx,
                frame,
                "app.videorc.test",
                dashboard,
                studio.clone(),
                handle,
            );
        });
        cx.run_until_parked();
        dir
    }

    /// Each opening left its four listeners on the backend's events behind,
    /// and each of them read every event from then on (W199).
    #[gpui::test]
    fn a_closed_window_gives_its_listeners_back(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        // A backend that never starts: no read of the window's is answered.
        let (_backend, state) = watch::channel(BackendState::Starting {
            generation: 0,
            attempt: None,
        });
        let (client, _) = BackendClient::start(state.clone(), ClientConfig::default());
        let client = Arc::new(client);
        let studio = Arc::new(Studio::new(client.clone(), StudioConfig::default()));
        let dir = install_app(
            cx,
            &studio,
            state,
            runtime.handle().clone(),
            "w199-listeners",
        );

        let closed = client.subscriber_count();
        for opening in 1..=20 {
            cx.update(show);
            cx.run_until_parked();
            let window = cx.update(|cx| view(cx)).expect("the window opened");
            let visual = &mut VisualTestContext::from_window(window.into(), cx);
            for pane in [Pane::Activity, Pane::Sidekick, Pane::Chat] {
                window
                    .update(visual, |manager, _, cx| {
                        manager.panes.pick(pane);
                        cx.notify();
                    })
                    .unwrap();
                visual.run_until_parked();
                // Chat, Activity, Sidekick and Hide screen, whichever shows.
                assert_eq!(client.subscriber_count(), closed + 4, "opening {opening}");
            }
            cx.update(toggle);
            cx.run_until_parked();
            assert!(cx.update(|cx| view(cx)).is_none(), "the window closed");
            assert_eq!(client.subscriber_count(), closed, "opening {opening}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A live chat with one message, open in the Stream Manager.
    struct LiveWindow {
        backend: test_backend::Counting,
        manager: WindowHandle<StreamManager>,
        dir: std::path::PathBuf,
    }

    const MESSAGE: &str = "m1";

    impl LiveWindow {
        fn open(cx: &mut TestAppContext, name: &str) -> Self {
            cx.executor().allow_parking();
            let backend = test_backend::Counting::start("liveChat.moderation.request", "messageId");
            let _entered = backend.runtime.enter();
            let dir = install_app(
                cx,
                &backend.studio,
                backend.state.subscribe(),
                backend.runtime.handle().clone(),
                name,
            );
            let chat = videorc_app_core::BackendEvent::Untyped {
                event: "liveChat.snapshot".into(),
                payload: serde_json::json!({
                    "sessionId": "s",
                    "providers": [{ "id": "tw", "platform": "twitch", "targetId": "tw" }],
                    "messages": [{
                        "id": MESSAGE,
                        "platform": "twitch",
                        "targetId": "tw",
                        "sessionId": "s",
                        "authorName": "Ada",
                        "messageText": "hello",
                        "eventType": "message",
                        "receivedAt": "2026-12-25T10:00:00Z",
                    }],
                }),
            };
            test_backend::land(&backend.studio, chat);
            cx.update(show);
            cx.run_until_parked();
            let manager = cx.update(|cx| view(cx)).expect("the window opened");
            drop(_entered);
            Self {
                backend,
                manager,
                dir,
            }
        }

        fn window(&self, cx: &TestAppContext) -> VisualTestContext {
            VisualTestContext::from_window(self.manager.into(), cx)
        }

        /// Remove from chat, as the row's menu presses it.
        fn remove(&self, cx: &mut TestAppContext) {
            let _entered = self.backend.runtime.enter();
            self.manager
                .update(cx, |manager, window, cx| {
                    manager.chat.update(cx, |chat, cx| {
                        assert!(chat.can_remove(MESSAGE));
                        chat.remove_from_chat(MESSAGE, window, cx);
                        assert!(!chat.can_remove(MESSAGE), "it waits for Undo");
                    });
                })
                .unwrap();
            cx.run_until_parked();
            assert!(self.offers_undo(cx));
        }

        fn offers_undo(&self, cx: &mut TestAppContext) -> bool {
            self.manager
                .read_with(cx, |manager, cx| {
                    let toast =
                        videorc_app_core::stream_manager::removal::undo_toast_id(MESSAGE).into();
                    manager.notices.read(cx).toasts().read(cx).contains(&toast)
                })
                .unwrap()
        }

        fn pass(&self, cx: &mut TestAppContext, time: Duration) {
            let _entered = self.backend.runtime.enter();
            cx.executor().advance_clock(time);
            cx.run_until_parked();
        }

        /// The removals the backend was asked for, once `count` came.
        fn sent(&self, count: usize, cx: &mut TestAppContext) -> usize {
            let asked = self.backend.asked(count, cx);
            assert!(asked.iter().all(|id| id == MESSAGE), "{asked:?}");
            asked.len()
        }
    }

    impl Drop for LiveWindow {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    const UNDO_TIME: Duration = videorc_app_core::stream_manager::removal::REMOVE_UNDO;

    /// The removal hung on its toast, whose time stands still in a window
    /// nobody sees: the message stayed in the chat until the streamer looked.
    #[gpui::test]
    fn a_removed_message_goes_behind_a_covered_window(cx: &mut TestAppContext) {
        let live = LiveWindow::open(cx, "w203-remove-covered");
        live.remove(cx);
        live.window(cx)
            .simulate_visibility_change(gpui::WindowVisibility::Hidden);
        live.pass(cx, UNDO_TIME - Duration::from_millis(50));
        assert_eq!(live.sent(0, cx), 0, "Undo still counts");
        live.pass(cx, Duration::from_millis(50));
        assert!(!live.offers_undo(cx), "no Undo for what went out");
        assert_eq!(live.sent(1, cx), 1);

        // Back on screen, much later: neither a second one nor an Undo.
        live.window(cx)
            .simulate_visibility_change(gpui::WindowVisibility::Visible);
        live.pass(cx, UNDO_TIME * 5);
        assert!(!live.offers_undo(cx));
        assert_eq!(live.sent(1, cx), 1);
    }

    #[gpui::test]
    fn a_removed_message_goes_with_the_pointer_on_its_toast(cx: &mut TestAppContext) {
        let live = LiveWindow::open(cx, "w203-remove-hover");
        live.remove(cx);
        let mut window = live.window(cx);
        let card = window.debug_bounds("toast-card").expect("the toast");
        window.simulate_mouse_move(card.center(), None, gpui::Modifiers::none());
        live.pass(cx, UNDO_TIME);
        assert!(!live.offers_undo(cx));
        assert_eq!(live.sent(1, cx), 1);
    }

    #[gpui::test]
    fn undo_in_time_keeps_the_message(cx: &mut TestAppContext) {
        let live = LiveWindow::open(cx, "w203-remove-undo");
        live.remove(cx);
        let mut window = live.window(cx);
        let card = window.debug_bounds("toast-card").expect("the toast");
        // The Undo chip ends 17 px in from the card's right edge.
        window.simulate_click(
            gpui::point(card.right() - px(30.), card.center().y),
            gpui::Modifiers::none(),
        );
        live.pass(cx, UNDO_TIME * 2);
        assert!(!live.offers_undo(cx));
        assert_eq!(live.sent(0, cx), 0);
        live.manager
            .read_with(cx, |manager, cx| {
                assert!(manager.chat.read(cx).can_remove(MESSAGE), "it is back");
            })
            .unwrap();
    }

    #[gpui::test]
    fn closing_the_window_sends_a_waiting_removal_once(cx: &mut TestAppContext) {
        let live = LiveWindow::open(cx, "w203-remove-close");
        live.remove(cx);
        {
            let _entered = live.backend.runtime.enter();
            cx.update(toggle);
            cx.run_until_parked();
        }
        assert!(cx.update(|cx| view(cx)).is_none(), "the window closed");
        assert_eq!(live.sent(1, cx), 1);
        live.pass(cx, UNDO_TIME * 2);
        assert_eq!(live.sent(1, cx), 1);
    }

    /// The same livestream's transcript, which keeps the session.
    #[gpui::test]
    fn opening_history_sends_a_waiting_removal_once(cx: &mut TestAppContext) {
        let live = LiveWindow::open(cx, "w203-remove-history");
        live.remove(cx);
        {
            let _entered = live.backend.runtime.enter();
            live.manager
                .update(cx, |manager, _, cx| {
                    manager
                        .chat
                        .update(cx, |chat, cx| chat.show_history("s".into(), Vec::new(), cx));
                })
                .unwrap();
            cx.run_until_parked();
        }
        assert!(!live.offers_undo(cx));
        assert_eq!(live.sent(1, cx), 1);
        live.pass(cx, UNDO_TIME * 2);
        assert_eq!(live.sent(1, cx), 1);
    }

    /// The toast's X, its time and the quit, all in the same moment.
    #[gpui::test]
    fn a_removal_that_ends_in_every_way_at_once_goes_once(cx: &mut TestAppContext) {
        let live = LiveWindow::open(cx, "w203-remove-once");
        live.remove(cx);
        let mut window = live.window(cx);
        let card = window.debug_bounds("toast-card").expect("the toast");
        {
            let _entered = live.backend.runtime.enter();
            cx.executor().advance_clock(UNDO_TIME);
            // Its close button stands on the card's top-left corner.
            window.simulate_click(
                gpui::point(card.left() + px(3.), card.top() + px(3.)),
                gpui::Modifiers::none(),
            );
            let handle = live.backend.runtime.handle().clone();
            cx.update(crate::app::undo::send_waiting).wait(&handle);
            cx.update(toggle);
            cx.run_until_parked();
        }
        assert_eq!(live.sent(1, cx), 1);
    }
}
