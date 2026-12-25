//! The main window's shell (plan 260 S2.1): the sidebar from the core's
//! navigation model (`videorc_app_core::nav`, Electron's `sidebar-pages.ts`),
//! an empty page for the one chosen, and the status bar with the backend's
//! line. The screens fill the pages in Phase 3; the kit (`videorc-kit`)
//! replaces these plain elements when it lands.

use crate::screens::avatar::{AvatarScreen, OpenPage as AvatarOpenPage, OpenSidekickTab};
use crate::screens::command_palette::{Command, CommandPalette, OpenWindows};
use crate::screens::dialogs::{DialogsHost, OpenPage as DialogOpenPage};
use crate::screens::error_panels::ErrorPanels;
use crate::screens::notifications::{Centre, Hub, Navigate as NoticeNavigate, ToggleNotifications};
use crate::screens::settings::{Navigate, SettingsScreen};
use gpui::{
    ColorSpace, Context, Entity, Focusable, FontWeight, ModifiersChangedEvent, SharedString,
    Window, div, linear_color_stop, linear_gradient, prelude::*, px,
};
use videorc_app_core::nav::{self, PageGroup, PageId, ZONES};
use videorc_app_core::notices::NoticeAction;
use videorc_app_core::studio::transport::{self, StatusTone as SessionTone};
use videorc_app_core::studio::{Connection, StudioSnapshot};
use videorc_app_core::{BackendState, ConnectionState, Tone};
use videorc_kit::{
    button::{Button, ButtonSize, ButtonVariant},
    chrome::{self, Direction},
    icon::{IconName, icon},
    plate_shadows,
    shortcut_keys::ShortcutKeys,
    status_bar::{StatusBar, StatusBarHint},
    status_dot::{StatusDot, StatusTone},
    tabular_nums::TabularNums,
    theme::{self, FONT, TypeScale, hsla, with_alpha},
    tokens::{Theme, radius, size, text},
    tooltip::tooltip,
};

use super::bridge::Mirror;
use crate::preview::Preview;
use crate::screens::captions::page::{CaptionsPanel, OpenPage as CaptionsOpenPage};
use crate::screens::destinations::DestinationsPanel;
use crate::screens::first_run::{FirstRunScreen, OpenPage as FirstRunOpenPage, ShellSurface};
use crate::screens::go_live::GoLiveDialog;
use crate::screens::guests::GuestsPanel;
use crate::screens::images_sounds::{ImagesPanel, SoundsPanel};
use crate::screens::output::OutputPanel;
use crate::screens::scene::{SceneNavigate, ScenePage};
use crate::screens::settings::{OpenSetup, OpenWhatsNew};
use crate::screens::sidekick::{OpenLibrarySession, SidekickScreen};
use crate::screens::sources::SourcesPanel;
use crate::screens::studio::{StudioPage, transport::OpenPage};

/// Whole-window renders since launch: the Shell is the main window's root
/// view, so it renders once per window draw. `main-window-state` reports it
/// (`shellRenders`) and the perf bench (`pnpm perf:gpui`, plan 261) turns it
/// into whole-window redraws a second, the cost every wasted notify pays.
static SHELL_RENDERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The last page switch as the app sees it (plan 261 S3): from `navigate`
/// to the end of the new page's first painted frame, in µs (the present
/// follows at once), and how many switches were timed. `main-window-state`
/// reports both (`pageFrameMs`, `pageFrames`); the perf bench reads them as
/// `pageSwitchInAppMs`, the part of a click a person waits for after the
/// release lands, without the UI driver's own press frame and tree read.
static PAGE_FRAME_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PAGE_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Painted last in the frame after a page switch: stores how long the
/// switch took from `from` (`navigate`) to here. A canvas: no layout, no
/// accessibility node, no focus.
fn page_frame_probe(from: std::time::Instant) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |_, _, _, _| {
            let micros = u64::try_from(from.elapsed().as_micros()).unwrap_or(u64::MAX);
            PAGE_FRAME_US.store(micros, std::sync::atomic::Ordering::Relaxed);
            PAGE_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        },
    )
    .absolute()
    .size_0()
}

/// The status bar's line: the supervisor's words, and whether the typed
/// client has the backend's `backend.ready`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusLine {
    pub text: String,
    pub tone: Tone,
    pub phase: BackendPhase,
}

/// Where the supervisor is, for words that must not be read off the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendPhase {
    /// The first start of this generation.
    Starting,
    /// A start after a crash, or the wait before it.
    Restarting,
    Ready,
    Stopping,
    /// Failed, stopped, or ended by Windows ending the session: nothing more
    /// is coming on its own.
    Ended,
}

impl StatusLine {
    pub fn of(backend: &BackendState) -> Self {
        let phase = match backend {
            BackendState::Starting { attempt: None, .. } => BackendPhase::Starting,
            BackendState::Starting { .. } | BackendState::Restarting { .. } => {
                BackendPhase::Restarting
            }
            BackendState::Ready { .. } => BackendPhase::Ready,
            BackendState::Stopping { .. } => BackendPhase::Stopping,
            BackendState::Failed { .. }
            | BackendState::Stopped { .. }
            | BackendState::SessionEnding { .. } => BackendPhase::Ended,
        };
        Self {
            text: backend.status_text(),
            tone: backend.tone(),
            phase,
        }
    }
}

/// How long the placeholder holds blank before it says Videorc is starting.
const STARTING_HINT_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartingHint {
    Unscheduled,
    Waiting,
    Shown,
}

/// The placeholder's line, and whether work is still going on (its spinner).
/// "Starting Videorc…" only while the backend starts, or once it is ready
/// while the client connects and the first settings read is on its way. A
/// restart, a stop and a failure say the supervisor's own words; a client
/// that lost its socket says so; a settings read that failed says it is
/// being tried again. Nothing is "Starting" after it went wrong.
fn starting_copy(status: &StatusLine, wait: &PlaceholderWait) -> (String, bool) {
    const STARTING: &str = "Starting Videorc…";
    match status.phase {
        BackendPhase::Starting => (STARTING.to_string(), true),
        BackendPhase::Restarting | BackendPhase::Stopping => (status.text.clone(), true),
        BackendPhase::Ended => (status.text.clone(), false),
        BackendPhase::Ready => match &wait.disconnected {
            Some(reason) => (format!("Disconnected: {reason}"), true),
            None if wait.settings_failing => (
                "Videorc couldn't load its settings. Trying again…".to_string(),
                true,
            ),
            None => (STARTING.to_string(), true),
        },
    }
}

/// What the placeholder still waits on once the backend is ready, from the
/// Studio's snapshot and the client's own connection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PlaceholderWait {
    /// The client's socket dropped, or never opened, and why.
    disconnected: Option<String>,
    /// The first settings read failed and its retry is scheduled:
    /// connected, not hydrated, with the Studio's settings retry pending
    /// (never another request's `lastError`).
    settings_failing: bool,
}

impl PlaceholderWait {
    fn of(snapshot: &StudioSnapshot) -> Self {
        Self {
            disconnected: match &snapshot.connection {
                Connection::Disconnected { reason } => Some(reason.clone()),
                _ => None,
            },
            settings_failing: matches!(snapshot.connection, Connection::Connected { .. })
                && !snapshot.settings.hydrated
                && snapshot.settings_retry_pending,
        }
    }

    /// A connect that failed before any socket opened: the Studio never
    /// hears of it (it stays Waiting), only the client's state says so.
    fn with_connect_failure(mut self, failure: Option<&str>) -> Self {
        if self.disconnected.is_none() {
            self.disconnected = failure.map(str::to_string);
        }
        self
    }
}

/// The client's own connection, as far as the placeholder cares (the
/// client's `ConnectionState`, which the Studio hears of only once a socket
/// opened).
#[derive(Debug, Clone, PartialEq, Eq)]
enum ClientLink {
    /// No ready backend, connected, or closed.
    Other,
    Connecting,
    /// The last connect failed, or the socket dropped; it tries again.
    Failed(String),
}

impl ClientLink {
    fn of(state: &ConnectionState) -> Self {
        match state {
            ConnectionState::Connecting { .. } => Self::Connecting,
            ConnectionState::Disconnected { reason, .. } => Self::Failed(reason.clone()),
            _ => Self::Other,
        }
    }
}

/// The client's last failed connect, kept while it tries again
/// (`Connecting`) so the line doesn't flip back to "Starting" between
/// tries; gone once it connects, or has no ready backend to try.
fn connect_failure(kept: Option<String>, client: &ClientLink) -> Option<String> {
    match client {
        ClientLink::Failed(reason) => Some(reason.clone()),
        ClientLink::Connecting => kept,
        ClientLink::Other => None,
    }
}

/// The client's connection, in words.
pub fn connection_text(state: &ConnectionState) -> String {
    match state {
        ConnectionState::WaitingForBackend => "Waiting for the backend".into(),
        ConnectionState::Connecting { .. } => "Connecting…".into(),
        ConnectionState::Connected { .. } => "Connected".into(),
        ConnectionState::Disconnected { reason, .. } => format!("Disconnected: {reason}"),
        #[allow(unreachable_patterns)]
        _ => String::new(),
    }
}

fn status_tone(tone: Tone) -> StatusTone {
    match tone {
        Tone::Ready => StatusTone::Good,
        Tone::Busy => StatusTone::Warn,
        Tone::Failed => StatusTone::Error,
        Tone::Stopped => StatusTone::Neutral,
    }
}

/// Electron's sidebar / ⌘K page glyphs (`workspace-nav.tsx`,
/// `page-row-icons.tsx`): each `PageId` wears the same Phosphor mark the
/// React twin draws, including `UserSound` for Sidekick.
pub(crate) fn page_icon(page: PageId) -> IconName {
    match page {
        PageId::Studio => IconName::VideoCamera,
        PageId::Sources => IconName::Monitor,
        PageId::Layouts => IconName::SquaresFour,
        PageId::Captions => IconName::ClosedCaptioning,
        PageId::Recording => IconName::Record,
        PageId::Live => IconName::Broadcast,
        PageId::Guests => IconName::UserCircle,
        PageId::Avatar => IconName::Smiley,
        PageId::Ai => IconName::UserSound,
        PageId::Assets => IconName::ImageSquare,
        PageId::Sounds => IconName::SpeakerHigh,
        PageId::Library => IconName::FilmReel,
        PageId::Settings => IconName::GearSix,
        PageId::Diagnostics => IconName::Pulse,
    }
}

/// The status bar's state (`status-bar-session.tsx`): the session's own
/// words ("Ready", "Recording", "On air", "Videorc is reconnecting…"),
/// never the backend's line, and "· Rec" on air while the file is written.
#[derive(Debug, Clone, PartialEq)]
struct SessionWords {
    label: &'static str,
    tone: SessionTone,
    pulse: bool,
    also_records: bool,
    /// The running session's `startedAt`, for the clocks (P004, P036).
    started_at: Option<String>,
}

impl SessionWords {
    fn of(snapshot: &StudioSnapshot) -> Self {
        let (label, tone) = transport::session_status(&snapshot.session, &snapshot.connection);
        let connected = matches!(snapshot.connection, Connection::Connected { .. });
        Self {
            label,
            tone,
            pulse: transport::session_status_pulses(&snapshot.session, &snapshot.connection),
            also_records: connected && transport::session_also_records(&snapshot.session),
            started_at: snapshot.session.status.started_at.clone(),
        }
    }

    /// The status bar's clock and the sidebar Studio row's, now
    /// (`transport::session_clocks`).
    fn clocks(&self, now: chrono::DateTime<chrono::Utc>) -> (Option<String>, Option<String>) {
        transport::session_clocks(self.pulse, self.started_at.as_deref(), now)
    }
}

/// How long until the session clock next turns over: the rest of the
/// current elapsed second, so the clocks change on the second (a second when
/// `startedAt` doesn't read).
pub(crate) fn until_next_clock_tick(
    started_at: Option<&str>,
    now: chrono::DateTime<chrono::Utc>,
) -> std::time::Duration {
    let into = transport::session_elapsed_ms(started_at, now).map_or(0, |ms| ms.rem_euclid(1000));
    std::time::Duration::from_millis((1000 - into) as u64)
}

fn session_tone(tone: SessionTone) -> StatusTone {
    match tone {
        SessionTone::Neutral => StatusTone::Neutral,
        SessionTone::Good => StatusTone::Good,
        SessionTone::Live => StatusTone::Live,
        SessionTone::Warn => StatusTone::Warn,
        SessionTone::Error => StatusTone::Error,
    }
}

/// The Studio slab's clock (`sidebar.tsx` `SessionClock`, P004): the live
/// dot and the elapsed time at `text-xs font-medium`, in the slab's ink. It
/// is a repeat for the eye, hidden from assistive technology as Electron's
/// `aria-hidden` one is: plain text has no AccessKit node, and the status
/// bar's clock (`status-bar-session-clock`) is the one a reader and a smoke
/// find.
fn sidebar_clock(clock: String, tone: StatusTone, ink: gpui::Hsla) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .tabular_nums()
        .child(
            StatusDot::new("sidebar-session-clock-dot")
                .tone(tone)
                .pulse(true),
        )
        .child(clock)
}

/// A sidebar row's keyboard focus ring: the ring colour drawn inside the
/// row's own edge, so the sidebar's padding never clips it and the plate's
/// shadows stay as they are.
fn sidebar_focus_ring(t: &Theme) -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .rounded(px(radius::ROW))
        .border_2()
        .border_color(hsla(t.ring))
}

/// `NavRow` and the Studio slab set their words at `text-sm`: 14/20.
const ROW_TEXT: f32 = 14.;
const ROW_LINE: f32 = 20.;

/// The Studio slab's hover group (the chrome's lift shows over the metal).
const SLAB_GROUP: &str = "sidebar-studio-slab";

/// `chrome-plate` (`styles.css`): the page you're on in the sidebar, a
/// faint top-to-bottom plate with a 1 px highlight and a rim.
fn chrome_plate<E: Styled>(element: E, t: &Theme) -> E {
    element
        .bg(linear_gradient(
            180.,
            linear_color_stop(hsla(t.chrome_plate_top), 0.),
            linear_color_stop(hsla(t.chrome_plate_bottom), 1.),
        )
        .color_space(ColorSpace::Oklab))
        .shadow(plate_shadows(t))
}

/// The pane toolbar (`pane.tsx` `Toolbar`): the page title at 14 px / 600
/// on the window's 40 px header band, a hairline under it. On macOS it
/// shares the band with the traffic lights, which sit over the sidebar.
pub(crate) fn toolbar(title: &'static str, focus: &gpui::FocusHandle, t: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .h(px(size::TOOLBAR))
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(size::GUTTER))
        .border_b_1()
        .border_color(hsla(t.border))
        .window_control_area(gpui::WindowControlArea::Drag)
        .on_mouse_down(gpui::MouseButton::Left, |event, window, _| {
            super::titlebar::handle_double_click(event, window);
        })
        .child(
            // The page's `h1`: a heading node named by the title, focusable
            // by the shell only (not a Tab stop), like Electron's
            // `tabIndex={-1}` title. No ring: Electron's is `outline-none`.
            div()
                .id("page-title")
                .role(gpui::Role::Heading)
                .aria_level(1)
                .aria_label(title)
                .track_focus(focus)
                .min_w(px(0.))
                .truncate()
                .text_size(px(ROW_TEXT))
                .line_height(px(ROW_LINE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla(t.foreground))
                .child(title),
        )
}

pub struct Shell {
    _tab_focus: gpui::Subscription,
    _keep_focus: gpui::Subscription,
    /// The window's own focus (the root element's): a page with no focus of
    /// its own hands the focus here, so the shell's keys (page chords, ⌘K,
    /// Tab) still find a key context after a page switch (P018).
    root_focus: gpui::FocusHandle,
    /// The sidebar's page rows as Tab stops (Electron's are `<button>`s):
    /// the Studio slab and each row, made the first time it draws.
    sidebar_focus: std::cell::RefCell<std::collections::HashMap<PageId, gpui::FocusHandle>>,
    /// Every way to a page but the sidebar's own rows hands the focus to the
    /// page title, so the new page is announced and the next Tab starts at
    /// its top (`app-shell.tsx`, plan 174 A-18).
    title_focus: gpui::FocusHandle,
    page: PageId,
    backend: Entity<Mirror<StatusLine>>,
    connection: Entity<Mirror<String>>,
    /// The Studio page (plan 260 Phase 3): the preview, the transport and
    /// the session inspector.
    studio: Entity<StudioPage>,
    /// The preview (plan 260 S2.3a, L1): its slot is the Studio page's.
    preview: Entity<Preview>,
    /// Phase 3: Sources ⌘2.
    sources: Entity<SourcesPanel>,
    /// Phase 3: Output ⌘5.
    output: Entity<OutputPanel>,
    /// Phase 3: Captions ⌘4 (L2), built with its feed by
    /// `screens::captions::install`.
    captions: Option<Entity<CaptionsPanel>>,
    /// Phase 3: Destinations ⌘6.
    destinations: Entity<DestinationsPanel>,
    /// Phase 3: Guests ⌘7.
    guests: Entity<GuestsPanel>,
    /// Phase 3: Avatar ⌘7/⌘8.
    avatar: Entity<AvatarScreen>,
    /// Phase 3: Sidekick ⌘8/⌘9.
    sidekick: Entity<SidekickScreen>,
    /// Phase 3: Images ⇧⌘G.
    images: Entity<ImagesPanel>,
    /// Phase 3: Sounds ⇧⌘S.
    sounds: Entity<SoundsPanel>,
    /// Phase 3: Go Live confirmation (over any page).
    go_live: Entity<GoLiveDialog>,
    /// Phase 3: First-run / "Run setup again…" full-window overlay.
    first_run: Entity<FirstRunScreen>,
    settings: Entity<SettingsScreen>,
    health: Entity<crate::screens::health::HealthScreen>,
    library: Entity<crate::screens::library::LibraryScreen>,
    palette: Entity<CommandPalette>,
    /// Shell dialogs (End livestream, Confirm, start-blocked). Go Live is Destinations'.
    dialogs: Entity<DialogsHost>,
    /// Root / page crash panels (P1445–P1446).
    errors: Entity<ErrorPanels>,
    notices: Entity<Centre>,
    notice_hub: Entity<Hub>,
    /// Phase 3 (L1): Scene ⌘3.
    scene: Entity<ScenePage>,
    /// S1.6f (L4): the Videorc account, for the sidebar's account row.
    account: Option<Entity<Mirror<videorc_app_core::accounts::AccountsState>>>,
    /// P024 / P026: the account's picture through the avatar cache.
    account_face: super::account_menu::AccountFace,
    /// P025: a chat destination waits on the Videorc sign-in.
    chat_waits: Option<Entity<Mirror<bool>>>,
    /// P017: sidebar shortcut chips while ⌘ / Ctrl is held.
    command_held: bool,
    /// The status bar's state: the session's own words.
    session: Option<Entity<Mirror<SessionWords>>>,
    /// The placeholder's words once the backend is ready.
    placeholder_wait: Option<Entity<Mirror<PlaceholderWait>>>,
    /// The client's own connection, from the Studio's backend.
    client_link: Option<Entity<Mirror<ClientLink>>>,
    /// [`connect_failure`]: the client's last failed connect, for the
    /// placeholder.
    connect_failure: Option<String>,
    /// Redraws the session clocks each second while the state pulses
    /// (`useSessionElapsedMs`); none otherwise.
    clock_tick: Option<gpui::Task<()>>,
    /// `guestsVisible`: the Guests row shows with talk shows or a room
    /// that isn't closed (L2, plan 224 D16).
    guests_visible: Option<Entity<Mirror<bool>>>,
    /// The Show stage replaces the Studio's Preview (a talk-show room is
    /// open): the docked Preview is not on screen.
    preview_replaced: Option<Entity<Mirror<bool>>>,
    /// Witness for `first-run-state.workspaceBeforeSetup`: true if the
    /// workspace sidebar/body was ever rendered before setup opened.
    workspace_painted_before_setup: bool,
    /// The placeholder's "Starting…" line (Win11 VM grind B5): a cold first
    /// start on Windows held a blank window for about a minute while the
    /// backend started, so the placeholder says so after a short wait.
    starting_hint: StartingHint,
    /// When the page last changed (`navigate`), until the frame that draws
    /// the new page takes it ([`page_frame_probe`]).
    page_frame_from: Option<std::time::Instant>,
    /// The page whose title the window shows (`render` sets it on change).
    titled: Option<PageId>,
}

impl Shell {
    #[allow(
        clippy::too_many_arguments,
        reason = "Explicit screen assembly inputs keep independent view state and callbacks visible"
    )]
    pub fn new(
        backend: Entity<Mirror<StatusLine>>,
        connection: Entity<Mirror<String>>,
        studio: Entity<StudioPage>,
        preview: Entity<Preview>,
        sources: Entity<SourcesPanel>,
        output: Entity<OutputPanel>,
        destinations: Entity<DestinationsPanel>,
        guests: Entity<GuestsPanel>,
        avatar: Entity<AvatarScreen>,
        sidekick: Entity<SidekickScreen>,
        images: Entity<ImagesPanel>,
        sounds: Entity<SoundsPanel>,
        go_live: Entity<GoLiveDialog>,
        first_run: Entity<FirstRunScreen>,
        settings: Entity<SettingsScreen>,
        health: Entity<crate::screens::health::HealthScreen>,
        library: Entity<crate::screens::library::LibraryScreen>,
        palette: Entity<CommandPalette>,
        dialogs: Entity<DialogsHost>,
        notice_hub: Entity<Hub>,
        scene: Entity<ScenePage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let notices = cx.new(|cx| Centre::new(notice_hub.clone(), "main", window, cx));
        let errors = cx.new(ErrorPanels::new);
        cx.observe(&errors, |this, _, cx| {
            this.sync_docked_preview(cx);
            cx.notify();
        })
        .detach();
        let account_store = cx
            .try_global::<super::accounts::Shared>()
            .map(|shared| shared.accounts.watch());
        let account = account_store.map(|store| {
            super::bridge::mirror(
                cx,
                store,
                |state: &videorc_app_core::accounts::AccountsState| state.clone(),
            )
        });
        if let Some(account) = &account {
            cx.observe(account, |this, _, cx| {
                this.load_account_face(cx);
                cx.notify();
            })
            .detach();
        }
        let chat_store = cx
            .try_global::<super::accounts::Shared>()
            .map(|shared| shared.studio.live_chat());
        let chat_waits = chat_store.map(|store| {
            super::bridge::mirror(cx, store, |chat: &videorc_app_core::chat::LiveChat| {
                videorc_app_core::accounts::chat_waits_on_sign_in(&chat.providers)
            })
        });
        if let Some(chat_waits) = &chat_waits {
            cx.observe(chat_waits, |_, _, cx| cx.notify()).detach();
        }
        let session_store = cx
            .try_global::<super::accounts::Shared>()
            .map(|shared| shared.studio.watch());
        let session = session_store
            .clone()
            .map(|store| super::bridge::mirror(cx, store, SessionWords::of));
        let placeholder_wait =
            session_store.map(|store| super::bridge::mirror(cx, store, PlaceholderWait::of));
        // A connect that fails before any socket opens reaches only the
        // client's state, never the Studio's snapshot.
        let client_link = cx
            .try_global::<super::accounts::Shared>()
            .map(|shared| shared.studio.backend().state())
            .map(|store| super::bridge::mirror(cx, store, ClientLink::of));
        if let Some(link) = &client_link {
            cx.observe(link, |_, _, cx| cx.notify()).detach();
        }
        if let Some(wait) = &placeholder_wait {
            cx.observe(wait, |_, _, cx| cx.notify()).detach();
        }
        if let Some(session) = &session {
            cx.observe(session, |this, _, cx| {
                this.arm_clock(cx);
                cx.notify();
            })
            .detach();
        }
        let cloud_store = cx
            .try_global::<super::accounts::Shared>()
            .map(|shared| shared.studio.cloud());
        // P122 / P357: the Show stage replaces the Studio's Preview while a
        // talk-show room is open, so the docked Preview is not on screen.
        // On Linux its child (a wl_subsurface, or an X11 child window) sits
        // above GPUI's drawing and outlives the slot: shown, it would cover
        // the room view where the slot last was (Warchief, 2026-12-04).
        let preview_replaced = cloud_store.clone().map(|store| {
            super::bridge::mirror(
                cx,
                store,
                |cloud: &videorc_app_core::studio::cloud::CloudState| {
                    crate::screens::studio::transport::talk_show_of(cloud).preview_replaced
                },
            )
        });
        if let Some(preview_replaced) = &preview_replaced {
            cx.observe(preview_replaced, |this, _, cx| {
                this.sync_docked_preview(cx);
                cx.notify();
            })
            .detach();
        }
        // The standing-by microphone stands down while the main window is off
        // screen (minimized, hidden or fully covered: Electron's
        // `documentVisible`) and stands by again when it shows.
        if let Some(studio) = cx
            .try_global::<super::accounts::Shared>()
            .map(|shared| shared.studio.clone())
        {
            studio.set_microphone_window_visible(
                window.visibility() != gpui::WindowVisibility::Hidden,
            );
            cx.observe_window_visibility(window, move |_, visibility, _, _| {
                studio.set_microphone_window_visible(visibility != gpui::WindowVisibility::Hidden);
            })
            .detach();
        }
        let guests_visible = cloud_store.map(|store| {
            super::bridge::mirror(
                cx,
                store,
                |cloud: &videorc_app_core::studio::cloud::CloudState| {
                    videorc_app_core::livestream::cloud_status::guests_visible(
                        cloud.status.as_ref(),
                    )
                },
            )
        });
        if let Some(guests_visible) = &guests_visible {
            super::menus::refresh_page_menu(*guests_visible.read(cx).value(), cx);
            cx.observe(guests_visible, |this, visible, cx| {
                super::menus::refresh_page_menu(*visible.read(cx).value(), cx);
                this.settings.update(cx, |_, cx| cx.notify());
                this.palette
                    .update(cx, |palette, cx| palette.refresh_page_shortcuts(cx));
                cx.notify();
            })
            .detach();
        }
        palette.update(cx, |palette, _| palette.set_notifications_available());
        let command_held = false;
        let captions = crate::screens::captions::page(cx);
        if let Some(captions) = &captions {
            cx.observe(captions, |_, _, cx| cx.notify()).detach();
            cx.subscribe_in(
                captions,
                window,
                |this, _, open: &CaptionsOpenPage, window, cx| this.open_page(open.0, window, cx),
            )
            .detach();
        }
        cx.subscribe_in(
            &dialogs,
            window,
            |this, _, open: &DialogOpenPage, window, cx| {
                this.open_page(open.0, window, cx);
                window.activate_window();
            },
        )
        .detach();
        cx.subscribe_in(
            &notice_hub,
            window,
            |this, _, navigation: &NoticeNavigate, window, cx| match navigation {
                NoticeNavigate::Settings(tab) => this.open_settings(Some(*tab), window, cx),
                NoticeNavigate::StudioAudio => {
                    this.open_studio_audio(window, cx);
                    window.activate_window();
                }
                NoticeNavigate::DestinationsCloud => {
                    this.open_page(PageId::Live, window, cx);
                    this.destinations
                        .update(cx, |destinations, cx| destinations.reveal_cloud(cx));
                    window.activate_window();
                }
                NoticeNavigate::Action(NoticeAction::OpenLibrary { session_id }) => {
                    this.open_page(PageId::Library, window, cx);
                    this.library.update(cx, |library, cx| {
                        library.focus_session(session_id.as_deref(), window, cx)
                    });
                    window.activate_window();
                }
                // "Recording saved"'s Play (Electron's
                // `openFinishedRecording`): the take in the system's player,
                // or the Library when it has no id or won't open.
                NoticeNavigate::Action(NoticeAction::PlayRecording {
                    session_id: Some(session_id),
                }) => {
                    let session_id = session_id.clone();
                    this.library.update(cx, |library, cx| {
                        library.play_from_notice(session_id, window, cx)
                    });
                }
                NoticeNavigate::Action(NoticeAction::PlayRecording { session_id: None }) => {
                    this.open_page(PageId::Library, window, cx);
                    this.library
                        .update(cx, |library, cx| library.focus_session(None, window, cx));
                    window.activate_window();
                }
                // "MP4 ready"'s Show in Finder (`revealSession`).
                NoticeNavigate::Action(NoticeAction::RevealSession { session_id }) => {
                    let session_id = session_id.clone();
                    this.library
                        .update(cx, |library, cx| library.reveal_from_notice(session_id, cx));
                }
                NoticeNavigate::Action(NoticeAction::OpenHealth) => {
                    this.open_page(PageId::Diagnostics, window, cx);
                    window.activate_window();
                }
                NoticeNavigate::Action(NoticeAction::OpenPage(page)) => {
                    this.open_page(*page, window, cx);
                    window.activate_window();
                }
                NoticeNavigate::Action(NoticeAction::OpenSettings(tab)) => {
                    this.open_settings(Some(*tab), window, cx);
                    window.activate_window();
                }
                NoticeNavigate::Action(NoticeAction::Copy { text }) => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))
                }
                NoticeNavigate::Action(NoticeAction::OpenUrl { url }) => {
                    super::accounts::open_videorc_page(url, cx)
                }
                NoticeNavigate::Action(NoticeAction::SignIn) => super::accounts::sign_in(cx),
                // Clean cut's doors (`openCleanCut` with no Library origin):
                // the page first, which drops any Library ask, then Clean
                // cut on the recording or the ready cut's review.
                NoticeNavigate::Action(NoticeAction::OpenCleanCut { session_id }) => {
                    let session_id = session_id.clone();
                    this.open_page(PageId::Ai, window, cx);
                    this.sidekick.update(cx, |sidekick, cx| {
                        sidekick.open_clean_cut_from_notice(session_id, None, window, cx)
                    });
                    window.activate_window();
                }
                NoticeNavigate::Action(NoticeAction::ReviewCleanCut(ask)) => {
                    let mode = if ask.condensed {
                        videorc_app_core::protocol::CleanCutMode::Condensed
                    } else {
                        videorc_app_core::protocol::CleanCutMode::Clean
                    };
                    let (session_id, job_id) = (ask.session_id.clone(), ask.job_id.clone());
                    this.open_page(PageId::Ai, window, cx);
                    this.sidekick.update(cx, |sidekick, cx| {
                        sidekick.open_clean_cut_from_notice(
                            session_id,
                            Some((mode, job_id)),
                            window,
                            cx,
                        )
                    });
                    window.activate_window();
                }
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &library,
            window,
            |this, _, navigation: &crate::screens::library::Navigate, window, cx| {
                this.open_page(navigation.0, window, cx)
            },
        )
        .detach();
        cx.subscribe_in(
            &library,
            window,
            |this, _, open: &crate::screens::library::OpenSidekickReport, window, cx| {
                this.sidekick
                    .update(cx, |sidekick, cx| sidekick.open_report(&open.0, cx));
                this.open_page(PageId::Ai, window, cx);
            },
        )
        .detach();
        // Library ⋯ → Make a clean cut… / Review clean cut (P1341).
        cx.subscribe_in(
            &library,
            window,
            |this, _, open: &crate::screens::library::OpenSidekickCleanCut, window, cx| {
                let (session_id, review) = (open.session_id.clone(), open.review);
                // The page first: opening a page drops any earlier ask, and
                // this one is the Library's.
                this.open_page(PageId::Ai, window, cx);
                this.sidekick.update(cx, |sidekick, cx| {
                    sidekick.open_clean_cut_from_library(session_id, review, window, cx)
                });
            },
        )
        .detach();
        cx.observe(&backend, |_, _, cx| cx.notify()).detach();
        cx.observe(&connection, |_, _, cx| cx.notify()).detach();
        // The preview notifies only when its slot's words or its window
        // change, never per video frame.
        cx.observe(&preview, |_, _, cx| cx.notify()).detach();
        cx.observe(&sources, |_, _, cx| cx.notify()).detach();
        cx.observe(&output, |_, _, cx| cx.notify()).detach();
        cx.observe(&destinations, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(
            &destinations,
            window,
            |this, _, open: &crate::screens::destinations::OpenPage, window, cx| {
                this.open_page(open.0, window, cx)
            },
        )
        .detach();
        cx.observe(&guests, |_, _, cx| cx.notify()).detach();
        cx.observe(&avatar, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(
            &avatar,
            window,
            |this, _, open: &AvatarOpenPage, window, cx| this.open_page(open.0, window, cx),
        )
        .detach();
        cx.subscribe_in(
            &avatar,
            window,
            |this, _, open: &OpenSidekickTab, window, cx| {
                let tab = open.0;
                this.sidekick
                    .update(cx, |sidekick, cx| sidekick.select_tab(tab, cx));
                this.open_page(PageId::Ai, window, cx);
            },
        )
        .detach();
        cx.observe(&sidekick, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(
            &sidekick,
            window,
            |this, _, open: &OpenLibrarySession, window, cx| {
                this.open_page(PageId::Library, window, cx);
                this.library.update(cx, |library, cx| {
                    library.focus_session(Some(open.0.as_str()), window, cx)
                });
            },
        )
        .detach();
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        cx.observe(&sounds, |_, _, cx| cx.notify()).detach();
        cx.observe(&go_live, |this, _, cx| {
            this.sync_docked_preview(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&first_run, |this, _, cx| {
            this.sync_docked_preview(cx);
            cx.notify();
        })
        .detach();
        cx.subscribe_in(
            &scene,
            window,
            |this, _, to: &SceneNavigate, window, cx| match to {
                SceneNavigate::Page(page) => this.open_page(*page, window, cx),
                SceneNavigate::Settings(tab) => this.open_settings(Some(*tab), window, cx),
            },
        )
        .detach();
        // Both routes use the same lifecycle, title and focus updates.
        cx.subscribe_in(&studio, window, |this, _, open: &OpenPage, window, cx| {
            if let Some(tab) = open.settings_tab {
                this.open_settings(Some(tab), window, cx);
            } else if open.scene_background {
                this.open_scene_background(window, cx);
            } else {
                this.open_page(open.page, window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&settings, window, |this, _, Navigate(page), window, cx| {
            this.open_page(*page, window, cx);
        })
        .detach();
        cx.subscribe_in(&settings, window, |this, _, _: &OpenSetup, _, cx| {
            let return_to = this.page;
            this.first_run
                .update(cx, |setup, cx| setup.open_replay(return_to, cx));
        })
        .detach();
        cx.subscribe_in(
            &settings,
            window,
            |this, _, _: &OpenWhatsNew, window, cx| {
                this.dialogs
                    .update(cx, |dialogs, cx| dialogs.open_whats_new(window, cx));
            },
        )
        .detach();
        cx.subscribe_in(
            &first_run,
            window,
            |this, _, open: &FirstRunOpenPage, window, cx| {
                this.open_page(open.0, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(
            &palette,
            window,
            |this, _, command: &Command, window, cx| match command {
                Command::Notifications => this.notices.update(cx, |centre, cx| centre.toggle(cx)),
                Command::Page(page) => this.open_page(*page, window, cx),
                Command::Settings(tab) => this.open_settings(Some(*tab), window, cx),
                Command::Setup => {
                    let return_to = this.page;
                    this.first_run
                        .update(cx, |setup, cx| setup.open_replay(return_to, cx));
                }
                // Open/Close Preview: closes where it is, opens where it was
                // (every platform keeps the closed state, P541).
                Command::Preview => this
                    .preview
                    .update(cx, |preview, cx| preview.toggle_open(cx)),
                Command::StreamManager => {
                    window.dispatch_action(Box::new(super::menus::ToggleStreamManager), cx)
                }
                Command::Notes => window.dispatch_action(Box::new(super::menus::ToggleNotes), cx),
                Command::CaptionsReader => {
                    window.dispatch_action(Box::new(super::menus::ToggleCaptions), cx)
                }
                // P283: Studio is the home of scenes; its Scenes section
                // opens the picker.
                Command::AddScene => {
                    this.open_page(PageId::Studio, window, cx);
                    this.studio
                        .update(cx, |studio, cx| studio.open_add_scene(window, cx));
                }
                Command::SceneBackground => this.open_scene_background(window, cx),
                // Plan 215 D4: the Studio's own Edit scene.
                Command::EditScene => this.open_page(PageId::Layouts, window, cx),
                Command::DestinationsView(view) => {
                    let view = *view;
                    this.open_page(PageId::Live, window, cx);
                    this.destinations
                        .update(cx, |destinations, cx| destinations.open_view(view, cx));
                }
                Command::ConnectAgent => {
                    this.open_page(PageId::Settings, window, cx);
                    this.settings.update(cx, |settings, cx| {
                        settings.connect_agent_from_palette(window, cx)
                    });
                }
                // ⌘K's Avatar and Sidekick tabs: the page, on that tab.
                Command::AvatarTab(index) => {
                    let index = *index;
                    this.open_page(PageId::Avatar, window, cx);
                    this.avatar
                        .update(cx, |avatar, cx| avatar.select_tab(index, cx));
                }
                Command::SidekickTab(index) => {
                    let index = *index;
                    this.open_page(PageId::Ai, window, cx);
                    this.sidekick
                        .update(cx, |sidekick, cx| sidekick.select_tab(index, cx));
                }
                _ => {}
            },
        )
        .detach();
        let root_focus = cx.focus_handle();
        let mut shell = Self {
            _tab_focus: super::tab_focus::install(window, cx),
            // W192: the shell's keys work before anything is clicked, and
            // after the focused element goes away.
            _keep_focus: super::tab_focus::keep_focus(&root_focus, window, cx),
            root_focus,
            sidebar_focus: Default::default(),
            title_focus: cx.focus_handle(),
            page: PageId::Studio,
            backend,
            connection,
            studio,
            preview,
            sources,
            output,
            captions,
            destinations,
            guests,
            avatar,
            sidekick,
            images,
            sounds,
            go_live,
            first_run,
            settings,
            health,
            library,
            palette,
            dialogs,
            errors,
            notices,
            notice_hub,
            scene,
            account,
            account_face: Default::default(),
            chat_waits,
            command_held,
            session,
            placeholder_wait,
            client_link,
            connect_failure: None,
            clock_tick: None,
            guests_visible,
            preview_replaced,
            workspace_painted_before_setup: false,
            starting_hint: StartingHint::Unscheduled,
            page_frame_from: None,
            titled: None,
        };
        shell.sync_docked_preview(cx);
        // The page it opens on hears that it shows, as a switch to it says
        // (`navigate` only tells a page that changed): the Studio's meter
        // stood dead after launch until another page was visited.
        let page = shell.page;
        shell.studio.update(cx, |studio, cx| {
            studio.set_active(page == PageId::Studio, cx)
        });
        shell.arm_clock(cx);
        shell.load_account_face(cx);
        shell
    }

    /// P024 / P026 (`AvatarCircle`'s `useCachedAvatar`): follows the
    /// account's `avatarUrl`, releasing a picture it no longer has.
    fn load_account_face(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.account.as_ref() else {
            return;
        };
        let (old, fetch) = self.account_face.follow(&account.read(cx).value().account);
        if let Some(old) = old {
            old.release(cx);
        }
        if let Some(url) = fetch {
            self.fetch_account_face(url, cx);
        }
    }

    /// One fetch of the account's picture through the backend's avatar
    /// cache (`chatImages.cache`, the allowlist that also admits the web's
    /// account avatar route), never hot-linked. A refusal is asked again
    /// after 5, 20 and 60 s, then left as the initials.
    fn fetch_account_face(&mut self, url: String, cx: &mut Context<Self>) {
        let Some(shared) = cx.try_global::<super::accounts::Shared>() else {
            return;
        };
        let backend = shared.studio.backend().clone();
        let remote = url.clone();
        let job = shared.runtime.spawn(async move {
            let local = videorc_app_core::chat::highlight_driver::cache_image_as(
                &*backend, &remote, "avatar",
            )
            .await?;
            let bytes = videorc_app_core::chat::images::read_route(&local)
                .await
                .ok()?;
            Some(crate::screens::chat_media::picture_from_bytes(bytes))
        });
        cx.spawn(async move |this, cx| {
            let picture = job.await.ok().flatten();
            let retry = this
                .update(cx, |shell, cx| {
                    let retry = shell.account_face.settle(&url, picture);
                    cx.notify();
                    retry
                })
                .ok()
                .flatten();
            let Some(delay) = retry else {
                return;
            };
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |shell, cx| {
                if shell.account_face.retries(&url) {
                    shell.fetch_account_face(url, cx);
                }
            });
        })
        .detach();
    }

    /// Starts the clocks' second tick while the session state pulses and
    /// stops it otherwise. Each tick redraws the shell on the second, so the
    /// sidebar's and the status bar's clocks turn over together.
    fn arm_clock(&mut self, cx: &mut Context<Self>) {
        let pulsing = self
            .session
            .as_ref()
            .is_some_and(|session| session.read(cx).value().pulse);
        if !pulsing {
            self.clock_tick = None;
            return;
        }
        if self.clock_tick.is_some() {
            return;
        }
        self.clock_tick = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(started_at) = this.update(cx, |this, cx| {
                    this.session
                        .as_ref()
                        .and_then(|session| session.read(cx).value().started_at.clone())
                }) else {
                    break;
                };
                let wait = until_next_clock_tick(started_at.as_deref(), chrono::Utc::now());
                cx.background_executor().timer(wait).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
    }

    /// The session clocks now: the status bar's and the sidebar's.
    fn session_clocks(&self, cx: &gpui::App) -> (Option<String>, Option<String>) {
        self.session
            .as_ref()
            .map(|session| session.read(cx).value().clocks(chrono::Utc::now()))
            .unwrap_or((None, None))
    }

    /// Keeps the docked preview hidden whenever the workspace is replaced by
    /// First-Run setup (or its pre-hydration placeholder) or an error panel,
    /// or when viewing a non-Studio page (and Scene when not hosting docked).
    fn sync_docked_preview(&self, cx: &mut Context<Self>) {
        let surface = self.first_run.read(cx).shell_surface();
        let errors = self.errors.read(cx);
        let root_error = errors.is_root();
        let page_error = errors.is_page();
        let page = self.page;
        let preview_replaced = self
            .preview_replaced
            .as_ref()
            .is_some_and(|replaced| *replaced.read(cx).value());
        self.preview.update(cx, |preview, cx| {
            let shown = docked_preview_shown(
                page,
                preview.scene_hosts_docked(),
                surface,
                root_error,
                page_error,
                preview_replaced,
            );
            preview.set_docked_shown(shown);
            // The Scene editor's chrome stays on the Scene page while the
            // workspace is showing.
            if !(shown && page == PageId::Layouts) {
                preview.set_stage_chrome(None);
            }
            #[cfg(target_os = "linux")]
            preview.sync_cover_probe(cx);
            #[cfg(not(target_os = "linux"))]
            let _ = cx;
        });
    }

    /// The Stream Manager's "Chat commands…" (P1018): Destinations → Setup
    /// (where Chat commands live), in this window.
    pub fn open_chat_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_page(PageId::Live, window, cx);
        self.destinations
            .update(cx, |destinations, cx| destinations.open_chat_commands(cx));
    }

    /// The Stream Manager's "Use Sign in" (P962): Destinations → Setup with
    /// that destination open, in this window.
    pub fn open_destination(
        &mut self,
        target_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_page(PageId::Live, window, cx);
        let target = target_id.to_string();
        self.destinations.update(cx, |destinations, cx| {
            destinations.open_destination(target, cx)
        });
        window.activate_window();
    }

    pub fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |settings, cx| settings.disarm_shortcut(cx));
        // The Windows rows say Open or Close by what is open now.
        let windows = OpenWindows {
            preview: !self.preview.read(cx).is_closed(),
            notes: crate::screens::notes::window::handle(cx).is_some(),
            stream_manager: crate::screens::stream_manager::window::handle(cx).is_some(),
            stream_manager_hidden: crate::screens::stream_manager::window::hidden_from_stream(cx),
        };
        self.palette
            .update(cx, |palette, _| palette.set_open_windows(windows));
        self.palette
            .update(cx, |palette, cx| palette.toggle(window, cx));
        window.activate_window();
    }

    pub fn open_settings(
        &mut self,
        tab: Option<videorc_app_core::settings_page::SettingsTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.update(cx, |settings, cx| {
            if let Some(tab) = tab {
                settings.select(tab, cx);
            } else {
                settings.refresh(cx);
            }
        });
        self.open_page(PageId::Settings, window, cx);
        window.activate_window();
    }

    /// `first-run-state` ([`FirstRunScreen::smoke_state`]), augmented with the
    /// shell's pre-setup workspace paint witness.
    pub(crate) fn smoke_first_run_state(
        &self,
        window: &Window,
        cx: &gpui::App,
    ) -> serde_json::Value {
        let mut state = self.first_run.read(cx).smoke_state(window, cx);
        if let Some(obj) = state.as_object_mut() {
            obj.insert(
                "workspaceBeforeSetup".to_string(),
                serde_json::json!(self.workspace_painted_before_setup),
            );
        }
        state
    }

    pub(crate) fn smoke_notifications(&self, cx: &gpui::App) -> serde_json::Value {
        self.notices.read(cx).smoke_snapshot(cx)
    }

    /// The smokes' `open-tab` ([`crate::smoke::OpenTab`], the screen
    /// gallery): `page` as its sidebar row opens it, on `sub_tab`, with
    /// `dialog` over it.
    pub fn smoke_open(
        &mut self,
        page: PageId,
        open: crate::smoke::OpenTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        use crate::smoke::SmokeDialog;
        use videorc_app_core::nav::sub_tabs::{AVATAR_TABS, BUDDY_TABS};
        use videorc_app_core::settings_page::SettingsTab;

        self.open_page(page, window, cx);
        if let Some(sub) = open.sub_tab.as_deref() {
            let unknown = || format!("open-tab: {} has no tab {sub:?}.", page.label());
            match page {
                PageId::Settings => {
                    let tab = SettingsTab::parse(sub).ok_or_else(unknown)?;
                    self.settings
                        .update(cx, |settings, cx| settings.select(tab, cx));
                }
                PageId::Ai => {
                    let index = BUDDY_TABS
                        .iter()
                        .position(|id| *id == sub)
                        .ok_or_else(unknown)?;
                    self.sidekick
                        .update(cx, |sidekick, cx| sidekick.select_tab(index, cx));
                }
                PageId::Avatar => {
                    let index = AVATAR_TABS
                        .iter()
                        .position(|id| *id == sub)
                        .ok_or_else(unknown)?;
                    self.avatar
                        .update(cx, |avatar, cx| avatar.select_tab(index, cx));
                }
                _ => {
                    return Err(format!(
                        "open-tab: the GPUI app has no sub-tabs on {}.",
                        page.label()
                    ));
                }
            }
        }
        match open.dialog {
            None => {}
            Some(SmokeDialog::GoLive) => self.go_live.read(cx).open(),
            Some(SmokeDialog::Palette) => self.toggle_search(window, cx),
            Some(SmokeDialog::FirstRun {
                step,
                goal,
                offline,
            }) => self.first_run.update(cx, |first_run, cx| {
                first_run.open_first_run(step, goal, cx);
                first_run.smoke_set_offline(offline, cx);
            }),
        }
        self.sync_docked_preview(cx);
        cx.notify();
        Ok(())
    }

    /// P575: Scene opens on the camera, its Background in view and the pick
    /// focused (⌘K's Background settings, the Studio popover's Settings).
    fn open_scene_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_page(PageId::Layouts, window, cx);
        self.scene
            .update(cx, |scene, cx| scene.reveal_background(window, cx));
    }

    /// P283: Sources' Open Scenes, the Studio with its Scenes section in
    /// view (`scene-presets.tsx:98-105`).
    pub fn open_studio_scenes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_page(PageId::Studio, window, cx);
        self.studio
            .update(cx, |studio, cx| studio.reveal_scenes(cx));
    }

    /// P172 / P180: the bell's Open Audio, the Studio with its Microphone
    /// strip focused and in view (the session's own door, `FocusAudio`).
    pub fn open_studio_audio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_page(PageId::Studio, window, cx);
        self.studio
            .update(cx, |studio, cx| studio.reveal_audio(window, cx));
    }

    /// `scene-stage-state`: the Scene page's canvas editor as its next render
    /// shows it ([`crate::screens::scene::ScenePage::smoke_stage_state`]).
    pub fn smoke_scene_stage(&mut self, cx: &mut Context<Self>) -> serde_json::Value {
        self.scene
            .update(cx, |scene, cx| scene.smoke_stage_state(cx))
    }

    /// `videorc://buddy` (P1519): the Avatar page as Electron's buddy
    /// navigation opens it, with the window up.
    pub fn show_buddy_link(
        &mut self,
        open_creator: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_page(PageId::Avatar, window, cx);
        self.avatar
            .update(cx, |avatar, cx| avatar.show_from_link(open_creator, cx));
        window.activate_window();
    }

    /// `scene-stage-select`: the Scene page's chip for `stage_id`, clicked.
    pub fn smoke_scene_select(
        &mut self,
        stage_id: &str,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        self.scene
            .update(cx, |scene, cx| scene.smoke_select_stage(stage_id, cx))
    }

    /// `main-window-state`: live visibility, current page, and auxiliary window
    /// open states for macOS menu/dock/lifecycle parity verification.
    pub fn smoke_main_window_state(&self, window: &Window, cx: &gpui::App) -> serde_json::Value {
        #[cfg(target_os = "macos")]
        let visible = crate::platform::macos::is_window_visible(window);
        #[cfg(not(target_os = "macos"))]
        let visible = true;
        #[cfg(target_os = "macos")]
        let miniaturized = crate::platform::macos::is_window_miniaturized(window);
        #[cfg(target_os = "windows")]
        let miniaturized = crate::platform::windows::is_window_minimized(window);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let miniaturized = false;
        // Windows' own read of the frame (title, Mica, the OS title bar).
        #[cfg(target_os = "windows")]
        let frame = crate::platform::windows::smoke_frame(window);
        #[cfg(not(target_os = "windows"))]
        let frame = serde_json::Value::Null;
        let bounds = window.bounds();
        serde_json::json!({
            "visible": visible,
            "miniaturized": miniaturized,
            "bounds": {
                "width": f32::from(bounds.size.width),
                "height": f32::from(bounds.size.height),
            },
            "frame": frame,
            "page": format!("{:?}", self.page),
            "guestsShown": self.guests_shown(cx),
            "notesOpen": crate::screens::notes::window::handle(cx).is_some(),
            "streamManagerOpen": crate::screens::stream_manager::window::handle(cx).is_some(),
            "captionsOpen": crate::screens::captions::reader::handle(cx).is_some(),
            "livestreamOnAir": crate::app::exit::ExitGuard::livestream_on_air(cx),
            "endLivestreamOpen": self.dialogs.read(cx).end_livestream_open(),
            "firstRunOpen": self.first_run.read(cx).is_open(),
            "shellRenders": SHELL_RENDERS.load(std::sync::atomic::Ordering::Relaxed),
            // Listeners on the backend's events: a window that was opened and
            // closed leaves the number as it was.
            "backendSubscribers": cx
                .try_global::<super::accounts::Shared>()
                .map(|shared| shared.studio.backend().subscriber_count()),
            "pageFrameMs": PAGE_FRAME_US.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0,
            "pageFrames": PAGE_FRAMES.load(std::sync::atomic::Ordering::Relaxed),
        })
    }

    /// Debug-only parity seed (`os-integration-parity-seed`) for macOS OS
    /// integration (URL interception, live exit guard, dynamic Guests menu,
    /// Dock reopen/close, registration notices, live stop arming).
    #[cfg(debug_assertions)]
    pub fn smoke_os_integration_parity_seed(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        use serde_json::Value;
        use videorc_app_core::desktop::global_shortcuts::RegistrationNotice;

        for key in params.keys() {
            if !matches!(
                key.as_str(),
                "clear"
                    | "interceptUrls"
                    | "livestreamOnAir"
                    | "liveSessionStopTest"
                    | "guestsMenu"
                    | "reopenMain"
                    | "closeMain"
                    | "requestQuit"
                    | "registrationProblem"
            ) {
                return Err(format!(
                    "os-integration-parity-seed: unknown parameter {key:?}."
                ));
            }
        }

        if params.get("clear") == Some(&Value::Bool(true)) {
            crate::app::menus::smoke_set_intercept_urls(false);
            crate::app::exit::ExitGuard::smoke_set_livestream_on_air(false, cx);
            self.studio
                .read(cx)
                .smoke_set_live_session_for_stop_test(false, cx);
            let guests = self.guests_shown(cx);
            crate::app::menus::refresh_page_menu(guests, cx);
            if let Some(keys) = cx.try_global::<crate::app::hotkeys::HotkeysGlobal>() {
                keys.0
                    .smoke_send_registration_notice(RegistrationNotice::Resolve);
            }
            self.dialogs.update(cx, |dialogs, cx| {
                dialogs.smoke_seed_end_livestream(None, window, cx);
            });
        }

        if let Some(val) = params.get("interceptUrls") {
            let intercept = val
                .as_bool()
                .ok_or("os-integration-parity-seed: interceptUrls must be a bool.")?;
            crate::app::menus::smoke_set_intercept_urls(intercept);
        }

        if let Some(val) = params.get("livestreamOnAir") {
            let on_air = val
                .as_bool()
                .ok_or("os-integration-parity-seed: livestreamOnAir must be a bool.")?;
            crate::app::exit::ExitGuard::smoke_set_livestream_on_air(on_air, cx);
            self.studio
                .read(cx)
                .smoke_set_live_session_for_stop_test(on_air, cx);
        }

        if let Some(val) = params.get("liveSessionStopTest") {
            let live = val
                .as_bool()
                .ok_or("os-integration-parity-seed: liveSessionStopTest must be a bool.")?;
            self.studio
                .read(cx)
                .smoke_set_live_session_for_stop_test(live, cx);
        }

        if let Some(val) = params.get("guestsMenu") {
            let shown = val
                .as_bool()
                .ok_or("os-integration-parity-seed: guestsMenu must be a bool.")?;
            crate::app::menus::refresh_page_menu(shown, cx);
        }

        if params.get("closeMain") == Some(&Value::Bool(true)) {
            cx.defer(|cx| {
                if crate::app::exit::ExitGuard::may_exit(
                    videorc_app_core::desktop::exit_guard::AppExitKind::Close,
                    cx,
                ) && let Some(main) = crate::app::exit::ExitGuard::main_window(cx)
                {
                    #[cfg(target_os = "macos")]
                    let _ = main.update(cx, |_, window, _| {
                        crate::platform::macos::hide_window(window)
                    });
                    #[cfg(not(target_os = "macos"))]
                    let _ = main;
                }
            });
        }

        if params.get("reopenMain") == Some(&Value::Bool(true)) {
            cx.defer(crate::app::exit::ExitGuard::show_main_window);
        }

        if params.get("requestQuit") == Some(&Value::Bool(true)) {
            cx.defer(crate::app::exit::ExitGuard::request_quit);
        }

        if let Some(val) = params.get("registrationProblem") {
            let keys = cx
                .try_global::<crate::app::hotkeys::HotkeysGlobal>()
                .ok_or("os-integration-parity-seed: global shortcuts are not installed.")?;
            match val {
                Value::Null => {
                    keys.0
                        .smoke_send_registration_notice(RegistrationNotice::Resolve);
                }
                Value::Object(map) => {
                    let title = map
                        .get("title")
                        .and_then(Value::as_str)
                        .ok_or("os-integration-parity-seed: registrationProblem.title must be a string.")?
                        .to_string();
                    let description = map
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    keys.0
                        .smoke_send_registration_notice(RegistrationNotice::Problem {
                            title,
                            description,
                        });
                }
                _ => {
                    return Err(
                        "os-integration-parity-seed: registrationProblem must be an object or null."
                            .into(),
                    );
                }
            }
        }

        let opened_urls = crate::app::menus::smoke_opened_urls();
        Ok(serde_json::json!({
            "ok": true,
            "openedUrls": opened_urls,
        }))
    }

    /// Debug-only parity seed (`health-alerts-parity-seed`) for Health's
    /// Alerts group (`P082`).
    #[cfg(debug_assertions)]
    pub fn smoke_health_alerts_parity_seed(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        self.health
            .update(cx, |health, cx| health.smoke_seed_alerts(params, cx))
    }

    /// Debug-only parity seed (`destinations-upcoming-parity-seed`) for
    /// Destinations -> Upcoming (`P842`, `P844`, `P846`-`P859`).
    #[cfg(debug_assertions)]
    pub fn smoke_destinations_upcoming_parity_seed(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        self.destinations.update(cx, |panel, cx| {
            panel.smoke_seed_upcoming(params, window, cx)
        })
    }

    /// Debug-only parity seed (`os-integration-2-parity-seed`) for macOS OS
    /// integration part 2 (`P1538`-`P1559`: permissions/relaunch override,
    /// capture/cloud-room sleep guard, OS release override, updater status,
    /// and system notification capture/click).
    #[cfg(debug_assertions)]
    pub fn smoke_os_integration_2_parity_seed(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        use serde_json::Value;
        use videorc_app_core::desktop::capture_state::{CloudRoomActivity, MainCaptureState};
        use videorc_app_core::desktop::permissions::MediaAccessStatus;
        use videorc_app_core::livestream::watchdog::WatchdogAlert;
        use videorc_app_core::updater::UpdateStatus;

        for key in params.keys() {
            if !matches!(
                key.as_str(),
                "clear"
                    | "permissionsOverride"
                    | "captureState"
                    | "cloudRoom"
                    | "osRelease"
                    | "interceptUrls"
                    | "interceptNotifications"
                    | "updaterStatus"
                    | "triggerInstallUpdate"
                    | "watchdogNotification"
                    | "clickWatchdogNotification"
            ) {
                return Err(format!(
                    "os-integration-2-parity-seed: unknown parameter {key:?}."
                ));
            }
        }

        let parse_access = |v: &Value| -> Result<Option<MediaAccessStatus>, String> {
            match v {
                Value::Null => Ok(None),
                Value::String(s) => match s.as_str() {
                    "granted" => Ok(Some(MediaAccessStatus::Granted)),
                    "denied" => Ok(Some(MediaAccessStatus::Denied)),
                    "restricted" => Ok(Some(MediaAccessStatus::Restricted)),
                    "not-determined" => Ok(Some(MediaAccessStatus::NotDetermined)),
                    "unknown" => Ok(Some(MediaAccessStatus::Unknown)),
                    other => Err(format!("unknown MediaAccessStatus {other:?}")),
                },
                _ => Err("MediaAccessStatus must be string or null".into()),
            }
        };

        if params.get("clear") == Some(&Value::Bool(true)) {
            if let Some(perms) = cx.try_global::<crate::app::permissions::PermissionsGlobal>() {
                perms.0.smoke_update_override(|ov| *ov = Default::default());
            }
            crate::app::capture::smoke_set_override(None);
            crate::app::capture::smoke_set_cloud_room(None);
            crate::app::menus::smoke_set_os_release_override(None);
            crate::app::menus::smoke_set_intercept_urls(false);
            crate::app::updater::smoke_set_intercept_notifications(false);
            crate::app::updater::smoke_set_status(None, cx);
            self.studio
                .read(cx)
                .smoke_set_live_session_for_stop_test(false, cx);
        }

        if let Some(val) = params.get("permissionsOverride") {
            let map = val
                .as_object()
                .ok_or("os-integration-2-parity-seed: permissionsOverride must be an object.")?;
            let perms = cx
                .try_global::<crate::app::permissions::PermissionsGlobal>()
                .ok_or("Permissions are not installed.")?
                .0
                .clone();
            let screen = map.get("screen").map(parse_access).transpose()?;
            let camera = map.get("camera").map(parse_access).transpose()?;
            let microphone = map.get("microphone").map(parse_access).transpose()?;
            let prompt_result = match map.get("promptResult") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(Value::Bool(b)) => Some(Some(*b)),
                Some(_) => return Err("promptResult must be bool or null.".into()),
            };
            let intercept_relaunch = map.get("interceptRelaunch").and_then(Value::as_bool);
            perms.smoke_update_override(|ov| {
                if let Some(s) = screen {
                    ov.screen = s;
                }
                if let Some(c) = camera {
                    ov.camera = c;
                }
                if let Some(m) = microphone {
                    ov.microphone = m;
                }
                if let Some(p) = prompt_result {
                    ov.prompt_result = p;
                }
                if let Some(r) = intercept_relaunch {
                    ov.intercept_relaunch = r;
                }
            });
        }

        if let Some(val) = params.get("captureState") {
            let next = match val {
                Value::Null => None,
                Value::String(s) => Some(match s.as_str() {
                    "idle" => MainCaptureState::Idle,
                    "recording" => MainCaptureState::Recording,
                    "streaming" => MainCaptureState::Streaming,
                    "replay-only" => {
                        MainCaptureState::from_status(&videorc_protocol::RecordingStatus {
                            state: videorc_protocol::RecordingState::Recording,
                            session_id: Some("smoke-replay".to_string()),
                            output_path: None,
                            stream_url: None,
                            started_at: None,
                            audio_tracks: Vec::new(),
                            pipeline: None,
                            duration_ms: None,
                            message: None,
                            replay_only: true,
                            accepts_live_scene_edits: None,
                        })
                    }
                    "unknown" => MainCaptureState::Unknown,
                    other => return Err(format!("unknown captureState {other:?}")),
                }),
                _ => return Err("captureState must be string or null.".into()),
            };
            crate::app::capture::smoke_set_override(next);
        }

        if let Some(val) = params.get("cloudRoom") {
            let next = match val {
                Value::Null => None,
                Value::String(s) => Some(match s.as_str() {
                    "live" => CloudRoomActivity::Live,
                    "recording" => CloudRoomActivity::Recording,
                    other => return Err(format!("unknown cloudRoom {other:?}")),
                }),
                _ => return Err("cloudRoom must be string or null.".into()),
            };
            crate::app::capture::smoke_set_cloud_room(next);
        }

        if let Some(val) = params.get("osRelease") {
            match val {
                Value::Null => crate::app::menus::smoke_set_os_release_override(None),
                Value::String(s) => {
                    crate::app::menus::smoke_set_os_release_override(Some(s.clone()))
                }
                _ => return Err("osRelease must be string or null.".into()),
            }
        }

        if let Some(val) = params.get("interceptUrls") {
            let intercept = val
                .as_bool()
                .ok_or("os-integration-2-parity-seed: interceptUrls must be bool.")?;
            crate::app::menus::smoke_set_intercept_urls(intercept);
        }

        if let Some(val) = params.get("interceptNotifications") {
            let intercept = val
                .as_bool()
                .ok_or("os-integration-2-parity-seed: interceptNotifications must be bool.")?;
            crate::app::updater::smoke_set_intercept_notifications(intercept);
        }

        if let Some(val) = params.get("updaterStatus") {
            let status = match val {
                Value::Null => None,
                Value::Object(map) => {
                    let kind = map
                        .get("kind")
                        .and_then(Value::as_str)
                        .ok_or("updaterStatus.kind must be a string.")?;
                    let version = map
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or("0.99.0")
                        .to_string();
                    let message = map
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("Could not reach update feed.")
                        .to_string();
                    let percent = map.get("percent").and_then(Value::as_f64).unwrap_or(42.0);
                    Some(match kind {
                        "idle" => UpdateStatus::Idle,
                        "checking" => UpdateStatus::Checking,
                        "not-available" => UpdateStatus::NotAvailable {
                            current_version: crate::APP_VERSION.to_string(),
                        },
                        "available" => UpdateStatus::Available { version },
                        "downloading" => UpdateStatus::Downloading {
                            version: Some(version),
                            percent: percent as u8,
                        },
                        "downloaded" => UpdateStatus::Downloaded { version },
                        "needs-newer-system" => UpdateStatus::NeedsNewerSystem {
                            version,
                            needs: "macOS 13".to_string(),
                        },
                        "error" => UpdateStatus::Error { message },
                        "unreachable" => UpdateStatus::Unreachable,
                        // `reason`: why (the Windows feed's account page, or
                        // Linux's version check), else a build that doesn't
                        // update itself.
                        "unsupported" => UpdateStatus::Unsupported {
                            reason: match map.get("reason").and_then(Value::as_str) {
                                None => None,
                                Some("windows-feed-unpublished") => Some(
                                    videorc_app_core::updater::UnsupportedReason::WindowsFeedUnpublished,
                                ),
                                Some("linux-version-unknown") => Some(
                                    videorc_app_core::updater::UnsupportedReason::LinuxVersionUnknown,
                                ),
                                Some("feed-unavailable") => Some(
                                    videorc_app_core::updater::UnsupportedReason::FeedUnavailable,
                                ),
                                Some(other) => {
                                    return Err(format!("unknown updaterStatus.reason {other:?}"));
                                }
                            },
                        },
                        other => return Err(format!("unknown updaterStatus.kind {other:?}")),
                    })
                }
                _ => return Err("updaterStatus must be object or null.".into()),
            };
            crate::app::updater::smoke_set_status(status, cx);
        }

        if params.get("triggerInstallUpdate") == Some(&Value::Bool(true)) {
            crate::app::updater::install_update(cx);
        }

        let mut watchdog_fired = None;
        if let Some(val) = params.get("watchdogNotification") {
            let map = val
                .as_object()
                .ok_or("watchdogNotification must be an object.")?;
            let id = map
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("smoke-alert-1")
                .to_string();
            let check = map
                .get("check")
                .and_then(Value::as_str)
                .unwrap_or("destination_down")
                .to_string();
            let severity = map
                .get("severity")
                .and_then(Value::as_str)
                .unwrap_or("critical")
                .to_string();
            let title = map
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("YouTube dropped the stream")
                .to_string();
            let message = map
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Stream stopped receiving data.")
                .to_string();
            let main_focused = map
                .get("mainFocused")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let alert = WatchdogAlert {
                id,
                check,
                target_id: None,
                severity,
                state: "open".to_string(),
                since: chrono::Utc::now().to_rfc3339(),
                last_repeat_at: None,
                title,
                detail: message,
                source: "desktop".to_string(),
                platform: None,
                fixes: Vec::new(),
                snoozed_until: None,
                meant_to: None,
            };
            let fired = self.notices.update(cx, |centre, cx| {
                centre.smoke_fire_watchdog_notification(&alert, main_focused, cx)
            });
            watchdog_fired = Some(fired);
        }

        let mut watchdog_clicked = None;
        if let Some(tag) = params
            .get("clickWatchdogNotification")
            .and_then(Value::as_str)
        {
            let tag = tag.to_string();
            let clicked = self.notices.update(cx, |centre, cx| {
                centre.smoke_click_watchdog_notification(&tag, cx)
            });
            watchdog_clicked = Some(clicked);
        }

        let captured_notifs: Vec<Value> = crate::app::updater::smoke_captured_notifications()
            .into_iter()
            .map(|n| {
                serde_json::json!({
                    "tag": n.tag,
                    "title": n.title,
                    "body": n.body,
                })
            })
            .collect();

        Ok(serde_json::json!({
            "ok": true,
            "openedUrls": crate::app::menus::smoke_opened_urls(),
            "capturedNotifications": captured_notifs,
            "installAttempts": crate::app::updater::smoke_install_attempts(),
            "watchdogFired": watchdog_fired,
            "watchdogClicked": watchdog_clicked,
        }))
    }

    /// Debug-only parity seed (`scene-stage-parity-seed`) for Resolve scene
    /// sources and layout-only stage states.
    #[cfg(debug_assertions)]
    pub fn smoke_scene_stage_parity_seed(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        self.scene.update(cx, |scene, cx| {
            scene.smoke_stage_parity_seed(params, window, cx)
        })
    }

    /// Debug-only (`studio-soundboard-parity-seed` `pageOffline`): the
    /// Sounds page reads as offline (P1309).
    #[cfg(debug_assertions)]
    pub fn smoke_sounds_page_offline(&mut self, offline: bool, cx: &mut Context<Self>) {
        self.sounds
            .update(cx, |sounds, cx| sounds.smoke_set_offline(offline, cx));
    }

    /// Debug-only (`guests-page-offline`): the Guests page as if the engine
    /// were reconnecting (P896).
    #[cfg(debug_assertions)]
    pub fn smoke_guests_page_offline(&mut self, offline: bool, cx: &mut Context<Self>) {
        self.guests
            .update(cx, |guests, cx| guests.smoke_set_offline(offline, cx));
    }

    /// Debug-only parity seed (`studio-room-picker-parity-seed`) for Studio
    /// Room sounds/audio routing (`P347`-`P356`) and Picker/On-stream device
    /// states (`P306`, `P309`, `P324`, `P488`, `P491`-`P493`, `P495`).
    #[cfg(debug_assertions)]
    pub fn smoke_room_picker_parity_seed(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        use serde_json::Value;
        use videorc_app_core::soundboard::{
            AuxState, ProgramAudio, RoomAudioRouting, RoomAux, SystemAudio, SystemState,
        };
        use videorc_protocol::Device;

        for key in params.keys() {
            if !matches!(key.as_str(), "clear" | "roomAudio" | "devices") {
                return Err(format!(
                    "studio-room-picker-parity-seed: unknown parameter {key:?}."
                ));
            }
        }

        if params.get("clear") == Some(&Value::Bool(true)) {
            self.studio.update(cx, |page, cx| {
                page.smoke_seed_devices(None, cx);
                page.smoke_seed_room_audio(None, None, window, cx);
            });
        }

        if let Some(room_val) = params.get("roomAudio") {
            match room_val {
                Value::Null => {
                    self.studio.update(cx, |page, cx| {
                        page.smoke_seed_room_audio(None, None, window, cx);
                    });
                }
                Value::Object(map) => {
                    let mut aux = RoomAux::closed_room_default();
                    if let Some(aux_obj) = map.get("aux").and_then(Value::as_object) {
                        if let Some(enabled) = aux_obj.get("enabled").and_then(Value::as_bool) {
                            aux.enabled = enabled;
                        }
                        if let Some(state) = aux_obj.get("state").and_then(Value::as_str) {
                            aux.state = AuxState::parse(state);
                        }
                        if let Some(reason) = aux_obj.get("reason").and_then(Value::as_str) {
                            aux.reason = Some(reason.to_string());
                        }
                        if let Some(queued) = aux_obj.get("queuedVoices").and_then(Value::as_array)
                        {
                            aux.queued_voices = queued
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect();
                        }
                        if let Some(count) = aux_obj.get("observedCount").and_then(Value::as_u64) {
                            for i in 0..count {
                                aux.observed.insert(format!("guest-{i}"), 1);
                            }
                        }
                    }
                    let mut routing = RoomAudioRouting::default();
                    if let Some(r) = map.get("routing").and_then(Value::as_object) {
                        if let Some(takeover) = r.get("takeover").and_then(Value::as_bool) {
                            routing.takeover = takeover;
                        }
                        if let Some(state) = r.get("systemState").and_then(Value::as_str) {
                            routing.system_state = SystemState::parse(state);
                        }
                        if let Some(reason) = r.get("reason").and_then(Value::as_str) {
                            routing.reason = Some(reason.to_string());
                        }
                        let mut system = SystemAudio::default();
                        if let Some(enabled) = r.get("systemEnabled").and_then(Value::as_bool) {
                            system.enabled = enabled;
                        }
                        if let Some(gain) = r.get("systemGainDb").and_then(Value::as_i64) {
                            system.gain_db = SystemAudio::clamp_gain(gain as i32);
                        }
                        if let Some(muted) = r.get("systemMuted").and_then(Value::as_bool) {
                            system.muted = muted;
                        }
                        routing.system = system;
                        let mut program = ProgramAudio::default();
                        if let Some(gain) = r.get("speechGain").and_then(Value::as_f64) {
                            program.speech_gain = (gain as f32).clamp(0., 1.);
                        }
                        if let Some(muted) = r.get("speechMuted").and_then(Value::as_bool) {
                            program.speech_muted = muted;
                        }
                        if let Some(gain) = r.get("auxiliaryGain").and_then(Value::as_f64) {
                            program.auxiliary_gain = (gain as f32).clamp(0., 1.);
                        }
                        if let Some(muted) = r.get("auxiliaryMuted").and_then(Value::as_bool) {
                            program.auxiliary_muted = muted;
                        }
                        routing.program = program;
                    }
                    self.studio.update(cx, |page, cx| {
                        page.smoke_seed_room_audio(Some(aux), Some(routing), window, cx);
                    });
                }
                _ => {
                    return Err(
                        "studio-room-picker-parity-seed: roomAudio must be an object or null."
                            .into(),
                    );
                }
            }
        }

        if let Some(dev_val) = params.get("devices") {
            match dev_val {
                Value::Null => {
                    self.studio.read(cx).smoke_seed_devices(None, cx);
                }
                Value::Object(map) => {
                    let known = map.get("known").and_then(Value::as_bool).unwrap_or(true);
                    let items: Vec<Device> = match map.get("items") {
                        None => Vec::new(),
                        Some(items_val) => serde_json::from_value(items_val.clone()).map_err(
                            |error| {
                                format!(
                                    "studio-room-picker-parity-seed: devices.items did not read: {error}"
                                )
                            },
                        )?,
                    };
                    self.studio
                        .read(cx)
                        .smoke_seed_devices(Some((known, items)), cx);
                }
                _ => {
                    return Err(
                        "studio-room-picker-parity-seed: devices must be an object or null.".into(),
                    );
                }
            }
        }

        Ok(serde_json::json!({ "ok": true }))
    }

    /// Debug-only parity seed (`shell-dialogs-parity-seed`) for global dialogs
    /// and shell error panels (P1433-P1452).
    #[cfg(debug_assertions)]
    pub fn smoke_dialogs_parity_seed(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        use serde_json::Value;
        use videorc_app_core::settings_page::{
            about::{ChangelogEntry, WhatsNew},
            obs_import::{
                DiscoveryState, ObsDiscovery, ObsScene, ObsSceneItem, ObsSetup, ObsSource,
                ObsStreamService, ReadState,
            },
        };
        use videorc_app_core::studio::session::{StopConfirmation, StopOrigin};

        if params.get("reset") == Some(&Value::Bool(true)) {
            self.errors.update(cx, |errors, cx| errors.clear(cx));
            self.dialogs.update(cx, |dialogs, cx| {
                dialogs.smoke_seed_whats_new(None, false, window, cx);
                dialogs.smoke_seed_end_livestream(None, window, cx);
                dialogs.finish_confirm(window, cx);
            });
            self.sidekick.update(cx, |sidekick, cx| {
                sidekick.smoke_set_consent_open(false, window, cx)
            });
            self.destinations.update(cx, |destinations, cx| {
                destinations.close_youtube_consent(window, cx)
            });
            self.settings.update(cx, |settings, cx| {
                settings.smoke_seed_obs(
                    crate::screens::settings::SmokeObsSeed {
                        discovery: DiscoveryState::Looking,
                        read: ReadState::Idle,
                        collection: None,
                        profile: None,
                        open: false,
                    },
                    window,
                    cx,
                );
            });
            self.notice_hub
                .update(cx, |hub, cx| hub.smoke_clear_agent_notices(cx));
        }

        if let Some(whats_new_val) = params.get("whatsNew") {
            match whats_new_val {
                Value::Null => {
                    self.dialogs.update(cx, |dialogs, cx| {
                        dialogs.smoke_seed_whats_new(None, false, window, cx);
                    });
                }
                Value::Object(map) => {
                    let version = map
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or("0.39.0-beta.1")
                        .to_string();
                    let summary = map
                        .get("summary")
                        .and_then(Value::as_str)
                        .unwrap_or(
                            "Faster studio switching, sharper notes, and cleaner global dialogs.",
                        )
                        .to_string();
                    let highlights = map
                        .get("highlights")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_else(|| {
                            vec![
                                "Notes window now flushes edits on close and reports load errors cleanly."
                                    .to_string(),
                                "Global dialogs share consistent keyboard traps and focus order."
                                    .to_string(),
                            ]
                        });
                    let skipped = map
                        .get("skipped")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    let open_now = map.get("openNow").and_then(Value::as_bool).unwrap_or(true);
                    let wn = WhatsNew {
                        entry: ChangelogEntry {
                            version: version.clone(),
                            date: "2026-11-30".into(),
                            channel: "beta".into(),
                            title: format!("Videorc {version}"),
                            summary,
                            highlights,
                            platforms: vec!["macos".into()],
                        },
                        skipped,
                    };
                    self.dialogs.update(cx, |dialogs, cx| {
                        dialogs.smoke_seed_whats_new(Some(wn), open_now, window, cx);
                    });
                }
                _ => {
                    return Err(
                        "shell-dialogs-parity-seed: whatsNew must be an object or null.".into(),
                    );
                }
            }
        }

        if let Some(end_val) = params.get("endLivestream") {
            match end_val {
                Value::Null => {
                    self.dialogs.update(cx, |dialogs, cx| {
                        dialogs.smoke_seed_end_livestream(None, window, cx);
                    });
                }
                Value::Object(map) => {
                    let origin = match map
                        .get("origin")
                        .and_then(Value::as_str)
                        .unwrap_or("button")
                    {
                        "quit" => StopOrigin::Quit,
                        "close" => StopOrigin::CloseWindow,
                        "button" => StopOrigin::Button,
                        other => {
                            return Err(format!(
                                "shell-dialogs-parity-seed: unknown endLivestream origin {other:?}."
                            ));
                        }
                    };
                    let hand_off = map.get("handOff").and_then(Value::as_bool).unwrap_or(false);
                    let also_records = map
                        .get("alsoRecords")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let platforms = map
                        .get("platforms")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_else(|| vec!["YouTube".into(), "Twitch".into()]);
                    let question = StopConfirmation {
                        origin,
                        session_id: Some("smoke-live-session".into()),
                        platforms,
                        also_records,
                    };
                    self.dialogs.update(cx, |dialogs, cx| {
                        dialogs.smoke_seed_end_livestream(Some((question, hand_off)), window, cx);
                    });
                }
                _ => {
                    return Err(
                        "shell-dialogs-parity-seed: endLivestream must be an object or null."
                            .into(),
                    );
                }
            }
        }

        if let Some(confirm_val) = params.get("confirm") {
            match confirm_val {
                Value::Null => {
                    self.dialogs.update(cx, |dialogs, cx| {
                        dialogs.finish_confirm(window, cx);
                    });
                }
                Value::Object(map) => {
                    let title = map
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("Delete scene?")
                        .to_string();
                    let description = map
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or(
                            "This removes the scene from your studio. You can recreate it later.",
                        )
                        .to_string();
                    let cancel_label = map
                        .get("cancelLabel")
                        .and_then(Value::as_str)
                        .unwrap_or("Cancel")
                        .to_string();
                    let confirm_label = map
                        .get("confirmLabel")
                        .and_then(Value::as_str)
                        .unwrap_or("Delete")
                        .to_string();
                    let confirm_variant = if map
                        .get("destructive")
                        .and_then(Value::as_bool)
                        .unwrap_or(true)
                    {
                        crate::screens::dialogs::ConfirmVariant::Destructive
                    } else {
                        crate::screens::dialogs::ConfirmVariant::Default
                    };
                    let request = crate::screens::dialogs::ConfirmRequest {
                        title,
                        description,
                        cancel_label,
                        confirm_label,
                        confirm_variant,
                        pending_label: None,
                    };
                    self.dialogs.update(cx, |dialogs, cx| {
                        dialogs.ask_confirm(request, |_, _, _| {}, window, cx);
                    });
                }
                _ => {
                    return Err(
                        "shell-dialogs-parity-seed: confirm must be an object or null.".into(),
                    );
                }
            }
        }

        if let Some(error_val) = params.get("errorPanel") {
            match error_val {
                Value::Null => self.errors.update(cx, |errors, cx| errors.clear(cx)),
                Value::String(kind) if kind == "root" => {
                    self.errors.update(cx, |errors, cx| {
                        errors.show_root("Smoke diagnostic: root render fault", false, cx);
                    });
                }
                Value::String(kind) if kind == "root-bundle" => {
                    self.errors.update(cx, |errors, cx| {
                        errors.show_root("Smoke diagnostic: root render fault", true, cx);
                    });
                }
                Value::String(kind) if kind == "page" => {
                    self.errors.update(cx, |errors, cx| {
                        errors.show_page("Smoke diagnostic: page render fault", cx);
                    });
                }
                _ => {
                    return Err(
                        "shell-dialogs-parity-seed: errorPanel must be \"root\", \"root-bundle\", \"page\", or null."
                            .into(),
                    );
                }
            }
        }

        if let Some(sidekick_val) = params.get("sidekickConsent") {
            let Some(open) = sidekick_val.as_bool() else {
                return Err("shell-dialogs-parity-seed: sidekickConsent must be a bool.".into());
            };
            self.sidekick.update(cx, |sidekick, cx| {
                sidekick.smoke_set_consent_open(open, window, cx)
            });
        }

        if let Some(yt_val) = params.get("youtubeConsent") {
            let Some(open) = yt_val.as_bool() else {
                return Err("shell-dialogs-parity-seed: youtubeConsent must be a bool.".into());
            };
            self.destinations.update(cx, |destinations, cx| {
                if open {
                    destinations.open_youtube_consent(window, cx);
                } else {
                    destinations.close_youtube_consent(window, cx);
                }
            });
        }

        if let Some(obs_val) = params.get("obsImport") {
            match obs_val {
                Value::Null => {
                    self.settings.update(cx, |settings, cx| {
                        settings.smoke_seed_obs(
                            crate::screens::settings::SmokeObsSeed {
                                discovery: DiscoveryState::Looking,
                                read: ReadState::Idle,
                                collection: None,
                                profile: None,
                                open: false,
                            },
                            window,
                            cx,
                        );
                    });
                }
                Value::String(mode) if mode == "found" => {
                    let discovery = ObsDiscovery {
                        available: true,
                        collections: vec!["Main Show".into(), "Podcast".into()],
                        profiles: vec!["1080p60".into(), "720p30".into()],
                        current_collection: Some("Main Show".into()),
                        current_profile: Some("1080p60".into()),
                    };
                    let setup = ObsSetup {
                        collection_name: "Main Show".into(),
                        canvas_width: 1920.,
                        canvas_height: 1080.,
                        output_width: 1920.,
                        output_height: 1080.,
                        fps: 60.,
                        recording_path: None,
                        recording_directory: None,
                        sources: vec![
                            ObsSource {
                                name: "Studio Mic".into(),
                                kind: "audio_input".into(),
                                obs_kind: "coreaudio_input_capture".into(),
                                device_name: Some("USB Podcast Mic".into()),
                                ..ObsSource::default()
                            },
                            ObsSource {
                                name: "Alert Overlay".into(),
                                kind: "browser".into(),
                                obs_kind: "browser_source".into(),
                                ..ObsSource::default()
                            },
                        ],
                        scenes: vec![ObsScene {
                            name: "Live".into(),
                            current: true,
                            items: vec![
                                ObsSceneItem {
                                    source_name: "Studio Mic".into(),
                                    visible: true,
                                    ..ObsSceneItem::default()
                                },
                                ObsSceneItem {
                                    source_name: "Alert Overlay".into(),
                                    visible: true,
                                    ..ObsSceneItem::default()
                                },
                            ],
                        }],
                        global_mic_device_name: Some("USB Podcast Mic".into()),
                        has_desktop_audio: true,
                        service: Some(ObsStreamService {
                            kind: "rtmp_common".into(),
                            service: Some("Twitch".into()),
                            server: Some("rtmp://live.twitch.tv/app".into()),
                            has_key: true,
                        }),
                    };
                    self.settings.update(cx, |settings, cx| {
                        settings.smoke_seed_obs(
                            crate::screens::settings::SmokeObsSeed {
                                discovery: DiscoveryState::Found(discovery),
                                read: ReadState::Read(Box::new(setup)),
                                collection: Some("Main Show".into()),
                                profile: Some("1080p60".into()),
                                open: true,
                            },
                            window,
                            cx,
                        );
                    });
                }
                Value::String(mode) if mode == "not-found" => {
                    self.settings.update(cx, |settings, cx| {
                        settings.smoke_seed_obs(
                            crate::screens::settings::SmokeObsSeed {
                                discovery: DiscoveryState::Found(ObsDiscovery::default()),
                                read: ReadState::Idle,
                                collection: None,
                                profile: None,
                                open: true,
                            },
                            window,
                            cx,
                        );
                    });
                }
                Value::String(mode) if mode == "error" => {
                    self.settings.update(cx, |settings, cx| {
                        settings.smoke_seed_obs(
                            crate::screens::settings::SmokeObsSeed {
                                discovery: DiscoveryState::Failed(
                                    "Couldn't read OBS Studio files on this device.".into(),
                                ),
                                read: ReadState::Idle,
                                collection: None,
                                profile: None,
                                open: true,
                            },
                            window,
                            cx,
                        );
                    });
                }
                _ => {
                    return Err(
                        "shell-dialogs-parity-seed: obsImport must be \"found\", \"not-found\", \"error\", or null."
                            .into(),
                    );
                }
            }
        }

        if let Some(agent_val) = params.get("agentActivity") {
            match agent_val {
                Value::Null => {
                    self.notice_hub
                        .update(cx, |hub, cx| hub.smoke_clear_agent_notices(cx));
                }
                Value::Object(map) => {
                    let id = map
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("smoke-agent-1")
                        .to_string();
                    let notice = map
                        .get("notice")
                        .and_then(Value::as_str)
                        .unwrap_or("Claude Desktop switched to Scene 2.")
                        .to_string();
                    self.notice_hub.update(cx, |hub, cx| {
                        hub.smoke_emit_agent_activity(id, notice, cx);
                    });
                }
                _ => {
                    return Err(
                        "shell-dialogs-parity-seed: agentActivity must be an object or null."
                            .into(),
                    );
                }
            }
        }

        cx.notify();
        Ok(serde_json::json!({ "ok": true }))
    }

    /// `room-switch-set`: the Studio's room switches.
    pub fn smoke_room_switch(
        &mut self,
        switch: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        self.studio.update(cx, |studio, cx| {
            studio.smoke_room_switch(switch, enabled, cx)
        })
    }

    /// Gallery Vertical stream: Studio with the bottom-row Vertical stream
    /// panel scrolled into view (after `gallery-seed-vertical-stream`).
    pub fn reveal_studio_vertical_stream(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_page(PageId::Studio, window, cx);
        self.studio.update(cx, |studio, cx| {
            studio.reveal_section(
                crate::screens::studio::layout::StudioSection::VerticalStream,
                cx,
            )
        });
    }

    pub fn open_page(&mut self, page: PageId, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(page, true, window, cx);
    }

    /// A click (or Enter) on a sidebar row: the row keeps the focus, as
    /// Electron's `setActive(tab, { focusTitle: false })` for its rows.
    fn open_page_from_sidebar(
        &mut self,
        page: PageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate(page, false, window, cx);
    }

    fn navigate(
        &mut self,
        page: PageId,
        focus_title: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Electron's `setActive` (and `openBuddyReport`, `openLibrarySession`):
        // every way to a page, even the one showing, drops the Library's
        // Clean cut ask. Only its own route sets it again, after this.
        self.sidekick
            .update(cx, |sidekick, _| sidekick.forget_library_focus());
        // P017: a fired page shortcut closes the reminder layer.
        if self.command_held {
            self.command_held = false;
        }
        if self.page != page {
            self.page_frame_from = Some(std::time::Instant::now());
            let focused_before = window.focused(cx);
            self.settings
                .update(cx, |settings, cx| settings.disarm_shortcut(cx));
            // The Scene page's stage lets go of its selection hold (review
            // I20), as the other pages hear `set_active(false)`.
            if self.page == PageId::Layouts {
                self.scene.update(cx, |scene, cx| scene.left(cx));
            }
            self.page = page;
            self.library.update(cx, |library, cx| {
                library.set_active(page == PageId::Library, window, cx)
            });
            self.health.update(cx, |health, cx| {
                health.set_active(page == PageId::Diagnostics, cx)
            });
            self.output.update(cx, |output, cx| {
                output.set_active(page == PageId::Recording, cx)
            });
            self.sources.update(cx, |sources, cx| {
                sources.set_active(page == PageId::Sources, cx)
            });
            self.destinations.update(cx, |destinations, cx| {
                destinations.set_active(page == PageId::Live, cx)
            });
            self.avatar.update(cx, |avatar, cx| {
                avatar.set_active(page == PageId::Avatar, cx)
            });
            self.studio.update(cx, |studio, cx| {
                studio.set_active(page == PageId::Studio, cx)
            });
            // Clean cut's review plays in a native layer: it stops off the page.
            self.sidekick.update(cx, |sidekick, cx| {
                sidekick.set_page_shown(page == PageId::Ai, cx)
            });
            if let Some(captions) = &self.captions {
                captions.update(cx, |captions, cx| {
                    captions.set_active(page == PageId::Captions, cx)
                });
            }
            if page == PageId::Library {
                self.library
                    .update(cx, |library, cx| library.focus_session(None, window, cx));
            }
            if page == PageId::Settings {
                self.settings
                    .update(cx, |settings, cx| settings.refresh(cx));
            }
            self.images.update(cx, |images, cx| {
                images.set_active(page == PageId::Assets, cx)
            });
            // Set the window title immediately when the page changes, before
            // the next frame's `a11y.begin_frame` stamps the root window label
            // (setting it only inside `render` left the accessibility tree one
            // frame stale after a page switch).
            window.set_window_title(&nav::window_title(page));
            self.titled = Some(page);
            // A docked slot that is not on screen presents nothing. The
            // Scene page's canvas is the other docked slot (X5).
            self.sync_docked_preview(cx);
            // Space records only while the Studio page holds focus.
            if page == PageId::Studio {
                let focus = self.studio.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            // P532: the Scene canvas opens a closed Preview docked (one in
            // its own window stays there).
            if page == PageId::Layouts && self.preview.read(cx).scene_hosts_docked() {
                self.preview
                    .update(cx, |preview, cx| preview.open_docked_if_closed(cx));
            }
            // ⌘Z undoes a layout change while the Scene page holds focus.
            if page == PageId::Layouts {
                let focus = self.scene.read(cx).focus_handle();
                window.focus(&focus, cx);
                self.scene.update(cx, |scene, cx| scene.entered(cx));
            }
            // A page that took no focus of its own: the focus goes to its
            // title (the toolbar's heading), so a screen reader announces
            // the page and the next Tab starts at its top, as Electron's
            // shell focuses the toolbar's `h1` (plan 174 A-18). A sidebar
            // row keeps the focus it has (it is still drawn).
            if window.focused(cx) == focused_before {
                if focus_title {
                    window.focus(&self.title_focus, cx);
                } else if !self.sidebar_holds_focus(window) {
                    window.focus(&self.root_focus, cx);
                }
            }
            cx.notify();
        }
    }

    /// Whether one of the sidebar's page rows holds the focus.
    fn sidebar_holds_focus(&self, window: &Window) -> bool {
        self.sidebar_focus
            .borrow()
            .values()
            .any(|focus| focus.is_focused(window))
    }

    /// One page row (`sidebar.tsx` `NavRow`): 28 px, 14 px words in the
    /// secondary tier; the page you're on wears the chrome plate at 500 with
    /// its icon in the primary ink, and hover is the flat sidebar block.
    /// `guestsVisible`, failing closed before the cloud has answered.
    pub fn guests_shown(&self, cx: &gpui::App) -> bool {
        self.guests_visible
            .as_ref()
            .is_some_and(|visible| *visible.read(cx).value())
    }

    /// A sidebar row's Tab stop, made the first time the row draws, and the
    /// keyboard ring it wears while it holds the focus from a key.
    fn sidebar_stop(
        &self,
        page: PageId,
        t: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (gpui::FocusHandle, Option<gpui::Div>) {
        let focus = self
            .sidebar_focus
            .borrow_mut()
            .entry(page)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let ring = (focus.is_focused(window) && window.last_input_was_keyboard())
            .then(|| sidebar_focus_ring(t));
        (focus, ring)
    }

    fn nav_row(
        &self,
        page: PageId,
        t: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (focus, ring) = self.sidebar_stop(page, t, window, cx);
        let selected = page == self.page;
        let ink = if selected {
            t.sidebar_accent_foreground
        } else {
            t.muted_foreground
        };
        let icon_ink = if selected { t.primary } else { ink };
        let hover_bg = hsla(with_alpha(t.sidebar_accent, 0.6));
        let hover_ink = hsla(t.sidebar_foreground);
        // P017: chips stay mounted (width reserved) and fade in while
        // ⌘/Ctrl is held; aria-hidden — the row's click is enough.
        let shortcut = page
            .key(self.guests_shown(cx))
            .and_then(super::menus::page_action)
            .map(|action| {
                div()
                    .flex_none()
                    .opacity(if self.command_held { 1. } else { 0. })
                    .child(ShortcutKeys::for_action(action.as_ref()))
            });
        // A named button node, so the tree (and the UI driver) can find
        // and click the page row.
        let row = div()
            .id(page.id())
            .role(gpui::Role::Button)
            .aria_label(page.label())
            .track_focus(&focus)
            .relative()
            .flex_none()
            .h(px(size::ROW_COMPACT))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .rounded(px(radius::ROW))
            .text_size(px(ROW_TEXT))
            .line_height(px(ROW_LINE))
            .font_weight(if selected {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(hsla(ink))
            .cursor_pointer();
        let row = if selected {
            chrome_plate(row, t)
        } else {
            row.hover(move |style| style.bg(hover_bg).text_color(hover_ink))
        };
        // The page you're on wears the fill weight (`sidebar.tsx:76-79`).
        let glyph = if selected {
            page_icon(page).filled()
        } else {
            page_icon(page)
        };
        row.child(icon(glyph, 16., hsla(icon_ink)))
            .child(div().flex_1().min_w(px(0.)).truncate().child(page.label()))
            .children(shortcut)
            .children(ring)
            .on_click(
                cx.listener(move |this, _, window, cx| {
                    this.open_page_from_sidebar(page, window, cx)
                }),
            )
    }

    /// The Studio row (`sidebar.tsx` `StudioNavButton`, plan 235 D5): the
    /// way home, a 40 px slab of the chrome primary's metal (`chrome-fill`:
    /// polished silver in dark, black chrome in light) on every page. Its
    /// shortcut chip takes the slab's ink.
    fn studio_slab(&self, t: &Theme, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (focus, ring) = self.sidebar_stop(PageId::Studio, t, window, cx);
        let ink = hsla(t.chrome_fill_ink);
        // Filled while the Studio is open (`sidebar.tsx:140`).
        let slab_glyph = if self.page == PageId::Studio {
            page_icon(PageId::Studio).filled()
        } else {
            page_icon(PageId::Studio)
        };
        // P004 (`SessionClock`): the live dot and the elapsed time while the
        // session records or is on air. It takes the shortcut chip's slot
        // while ⌘ isn't held (`trailingShown`), and the chip takes it back.
        let clock = self
            .session_clocks(cx)
            .1
            .filter(|_| !self.command_held)
            .map(|clock| {
                let tone = self.session.as_ref().map_or(StatusTone::Live, |session| {
                    session_tone(session.read(cx).value().tone)
                });
                sidebar_clock(clock, tone, ink)
            });
        let clock_shown = clock.is_some();
        let shortcut = PageId::Studio
            .key(self.guests_shown(cx))
            .and_then(super::menus::page_action)
            .filter(|_| !clock_shown)
            .map(|action| {
                div()
                    .flex_none()
                    .opacity(if self.command_held { 1. } else { 0. })
                    .child(ShortcutKeys::for_action(action.as_ref()).on_filled(t.chrome_fill_ink))
            });
        div()
            .id("sidebar-studio-slab")
            .role(gpui::Role::Button)
            .aria_label(PageId::Studio.label())
            .track_focus(&focus)
            .group(SLAB_GROUP)
            .relative()
            .flex_none()
            .h(px(40.))
            .rounded(px(radius::ROW))
            // Under a contrast theme the metal is `ButtonFace`, the window's
            // own colour, with no shadow: the slab's edge is `ButtonText`, as
            // the kit's Default button draws it.
            .when(theme::is_forced(t), |slab| {
                slab.border_1().border_color(hsla(t.secondary_foreground))
            })
            .bg(hsla(t.chrome_fill_flat))
            .shadow(chrome::shadows(t.chrome_fill_shadow))
            .text_color(ink)
            .cursor_pointer()
            .child(chrome::metal(
                t.chrome_fill_stops,
                [radius::ROW; 4],
                Direction::Down,
            ))
            .child(
                chrome::layer(t.chrome_fill_lift, radius::ROW)
                    .invisible()
                    .group_hover(SLAB_GROUP, |style| style.visible()),
            )
            .child(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .text_size(px(ROW_TEXT))
                    .line_height(px(ROW_LINE))
                    .font_weight(FontWeight::MEDIUM)
                    .child(icon(slab_glyph, 20., ink))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .child(PageId::Studio.label()),
                    )
                    .children(clock)
                    .children(shortcut),
            )
            .children(ring)
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_page_from_sidebar(PageId::Studio, window, cx)
            }))
    }

    fn sidebar(&self, t: &Theme, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The top row shares the window's 40 px header band with the
        // traffic lights: Search sits at its end (`sidebar.tsx`).
        let top = div()
            .flex_none()
            .h(px(size::TOOLBAR))
            .flex()
            .items_center()
            .justify_end()
            .pr(px(8.))
            .window_control_area(gpui::WindowControlArea::Drag)
            .on_mouse_down(gpui::MouseButton::Left, |event, window, _| {
                super::titlebar::handle_double_click(event, window);
            })
            .child(super::titlebar::stop_double_click(
                Button::new("sidebar-search")
                    .size(ButtonSize::Icon)
                    .variant(ButtonVariant::Ghost)
                    .accessibility_label("Search")
                    .tooltip_with_action("Search", &super::menus::ToggleSearch)
                    .child(icon(
                        IconName::MagnifyingGlass,
                        16.,
                        hsla(t.muted_foreground),
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_search(window, cx))),
            ));
        // The zones (plan 174 D8, plan 235): the Studio slab leads, then the
        // labelled groups 16 px apart; Library and Settings sit in a bottom
        // block above the footer (owner 2026-11-20). The footer below runs
        // the sidebar's full width, so its rule meets both edges.
        let mut nav = div()
            .id("sidebar-nav")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(16.))
            .px(px(12.))
            .pt(px(4.))
            .pb(px(8.));
        for (group, pages) in ZONES {
            if group == PageGroup::Stage {
                nav = nav.child(self.studio_slab(t, window, cx));
                continue;
            }
            let mut zone = div().flex().flex_col().gap(px(2.));
            if group == PageGroup::System {
                zone = zone.mt_auto();
            }
            if let Some(label) = group.label() {
                // `SectionLabel` at `leading-none`, 10 px in from the rows.
                zone = zone.child(
                    div()
                        .px(px(10.))
                        .pb(px(4.))
                        .text_size(px(text::LABEL.size))
                        .line_height(px(text::LABEL.size))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hsla(t.subtle))
                        .child(videorc_kit::label::static_text(label)),
                );
            }
            for &page in pages {
                // `GuestsNavGate`: the row only while Guests is available.
                if page == PageId::Guests && !self.guests_shown(cx) {
                    continue;
                }
                zone = zone.child(self.nav_row(page, t, window, cx));
            }
            nav = nav.child(zone);
        }
        // The theme toggle (P022) and the account row (P024), under the
        // update chip (P021).
        // The look the app draws now (its own choice first, as Linux needs).
        let dark = videorc_kit::theme::is_dark(t);
        let update_chip = super::update_chip::chip(cx.entity().downgrade(), t, cx);
        let footer = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .min_h(px(44.))
            .border_t_1()
            .border_color(hsla(t.border))
            .px(px(12.))
            .py(px(6.))
            .child(
                // A flex row, so the trigger keeps its own width and sits at
                // the start: a block wrapper stretched it and the button
                // centred "Sign in" in the whole row.
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .items_center()
                    .justify_start()
                    .children(self.account.as_ref().map(|account| {
                        let state = account.read(cx).value();
                        let needs_sign_in = videorc_app_core::accounts::needs_sign_in(
                            &state.account,
                            self.chat_waits
                                .as_ref()
                                .is_some_and(|waits| *waits.read(cx).value()),
                            self.sidekick.read(cx).cohost_reason(),
                        );
                        let status = self.backend.read(cx).value();
                        // Electron's account menu (`app-shell.tsx`) shows the
                        // session's words on Health, as the status bar does
                        // ("Ready"), not the supervisor's backend line.
                        let words = self
                            .session
                            .as_ref()
                            .map(|session| session.read(cx).value().clone());
                        let (tone, label, pulse) = match words {
                            Some(words) => (
                                session_tone(words.tone),
                                words.label.to_string(),
                                words.pulse,
                            ),
                            None => (
                                status_tone(status.tone),
                                status.text.clone(),
                                matches!(status.tone, Tone::Busy),
                            ),
                        };
                        super::account_menu::row(
                            state,
                            self.account_face.image(),
                            needs_sign_in,
                            tone,
                            label,
                            pulse,
                            cx.entity().downgrade(),
                            t,
                        )
                    })),
            )
            .child({
                let theme_switch = if dark {
                    "Switch to light theme"
                } else {
                    "Switch to dark theme"
                };
                Button::new("sidebar-theme-toggle")
                    .size(ButtonSize::Icon)
                    .variant(ButtonVariant::Ghost)
                    .accessibility_label("Toggle color theme")
                    // What a press does, for a screen reader as for the tooltip
                    // (P060: D flips it too).
                    .accessibility_description(theme_switch)
                    .tooltip_with_action(theme_switch, &super::menus::ToggleTheme)
                    // `theme-toggle.tsx:46-48`: the moon in dark, the sun in
                    // light, both at the fill weight.
                    .child(icon(
                        if dark {
                            IconName::MoonFill
                        } else {
                            IconName::SunFill
                        },
                        16.,
                        hsla(t.foreground),
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_theme(window, cx)))
            });
        // `w-52`: 208 px, which `page_width` takes off the window's width.
        div()
            .w(px(videorc_kit::page::SHELL_SIDEBAR))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(hsla(t.glass_solid))
            .border_r_1()
            .border_color(hsla(t.border))
            .child(top)
            .child(nav)
            .children(update_chip)
            .child(footer)
    }

    /// The page in its pane (`app-shell.tsx`: `<Pane>`, the `Toolbar` with
    /// `workspaceTabLabel`, then `PaneBody`). The band is 40 px on every
    /// platform (on macOS it shares the traffic lights' row, which sit over
    /// the sidebar); the body runs flush under it and each page owns its
    /// own gutter. A page crash stays inside the page, under its band.
    fn page_body(&self, page_error: bool, t: &Theme) -> gpui::Div {
        let page = self.page;
        let pane = div().flex_1().min_w(px(0.)).min_h(px(0.)).flex().flex_col();
        // Every page wears the band, the Studio too: Electron's title row
        // names the page ("Studio") over a rule (owner by-eye on the
        // gallery, 11-26; it replaces the 11-25 order that dropped it).
        // `PaneBody`: `relative min-h-0 flex-1`, the page's own column.
        let body = div()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .flex()
            .flex_col();
        let body = if page_error {
            body.child(self.errors.clone())
        } else {
            match page {
                PageId::Studio => body.child(self.studio.clone()),
                PageId::Sources => body.child(self.sources.clone()),
                PageId::Layouts => body.child(self.scene.clone()),
                PageId::Captions => match &self.captions {
                    Some(captions) => body.child(captions.clone()),
                    None => body.child(
                        div()
                            .p(px(size::GUTTER))
                            .type_scale(text::META)
                            .text_color(hsla(t.muted_foreground))
                            .child("This page comes in plan 260's Phase 3."),
                    ),
                },
                PageId::Recording => body.child(self.output.clone()),
                PageId::Live => body.child(self.destinations.clone()),
                PageId::Guests => body.child(self.guests.clone()),
                PageId::Avatar => body.child(self.avatar.clone()),
                PageId::Ai => body.child(self.sidekick.clone()),
                PageId::Assets => body.child(self.images.clone()),
                PageId::Sounds => body.child(self.sounds.clone()),
                PageId::Library => body.child(self.library.clone()),
                PageId::Settings => body.child(self.settings.clone()),
                PageId::Diagnostics => body.child(self.health.clone()),
            }
        };
        pane.child(toolbar(page.label(), &self.title_focus, t))
            .child(body)
    }

    /// The status bar's state (`status-bar-session.tsx`): the session's dot
    /// and words, "· Rec" on air while it records too, and the door to
    /// Health. Without the core's Studio it reads the connection.
    fn session_state(
        &self,
        status: &StatusLine,
        connection: String,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let words = self
            .session
            .as_ref()
            .map(|session| session.read(cx).value().clone());
        let (label, tone, pulse, also_records): (SharedString, StatusTone, bool, bool) = match words
        {
            Some(words) => (
                words.label.into(),
                session_tone(words.tone),
                words.pulse,
                words.also_records,
            ),
            None => (connection.into(), status_tone(status.tone), false, false),
        };
        // P036: the elapsed time after the words while it pulses and
        // `startedAt` reads (`status-bar-session.tsx:63`).
        let clock = self.session_clocks(cx).0;
        let (accent, foreground) = (hsla(t.accent), hsla(t.foreground));
        gpui_base::Button::new("open-health")
            .accessibility_label(label.clone())
            .tooltip(tooltip("Open Health"))
            .min_w(px(0.))
            .h(px(20.))
            .ml(px(-6.))
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(radius::CHIP))
            .hover(move |style| style.bg(accent).text_color(foreground))
            .child(
                StatusDot::new("engine-status")
                    .tone(tone)
                    .label(label)
                    .pulse(pulse),
            )
            .when(also_records, |button| {
                button.child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .child(transport::ALSO_RECORDS_LABEL),
                )
            })
            .children(clock.map(|clock| {
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .tabular_nums()
                    .child(videorc_kit::label::static_text_with_id(
                        "status-bar-session-clock",
                        clock,
                    ))
            }))
            .on_click(
                cx.listener(|this, _, window, cx| this.open_page(PageId::Diagnostics, window, cx)),
            )
    }

    /// The placeholder's quiet "Starting…" line, once the placeholder has
    /// held for [`STARTING_HINT_AFTER`] (a fast start never shows it).
    fn starting_line(
        &mut self,
        surface: ShellSurface,
        status: &StatusLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        // Followed on every frame, so a failure kept from before is never
        // stale when the placeholder shows.
        let link = self
            .client_link
            .as_ref()
            .map_or(ClientLink::Other, |link| link.read(cx).value().clone());
        self.connect_failure = connect_failure(self.connect_failure.take(), &link);
        if surface != ShellSurface::Placeholder {
            return None;
        }
        if self.starting_hint == StartingHint::Unscheduled {
            self.starting_hint = StartingHint::Waiting;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(STARTING_HINT_AFTER).await;
                let _ = this.update(cx, |shell, cx| {
                    shell.starting_hint = StartingHint::Shown;
                    cx.notify();
                });
            })
            .detach();
        }
        if self.starting_hint != StartingHint::Shown {
            return None;
        }
        let t = theme::current(window, cx).theme();
        let wait = self
            .placeholder_wait
            .as_ref()
            .map(|wait| wait.read(cx).value().clone())
            .unwrap_or_default()
            .with_connect_failure(self.connect_failure.as_deref());
        let (line, working) = starting_copy(status, &wait);
        Some(
            div()
                .id("shell-starting")
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .text_size(px(13.))
                .text_color(hsla(t.muted_foreground))
                // Beside its own words, the spinner stays silent (the kit's rule).
                .when(working, |line| {
                    line.child(
                        videorc_kit::spinner::Spinner::new("shell-starting-spinner")
                            .size(16.)
                            .hidden(true),
                    )
                })
                .child(videorc_kit::label::static_text_with_id(
                    "shell-starting-line",
                    line,
                ))
                .into_any_element(),
        )
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |settings, cx| settings.toggle_theme(window, cx));
        cx.notify();
    }
}

use super::tab_focus::TabRoot as _;

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        SHELL_RENDERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let t = theme::current(window, cx).theme();
        // The native title (AppKit's Window menu item, title bar and
        // traffic lights, ~0.4 ms when it changes) is set only when the page
        // changed, not on every frame (plan 261 S3). It stays in the frame,
        // so the accessibility tree's window title moves with the page.
        if self.titled != Some(self.page) {
            window.set_window_title(&nav::window_title(self.page));
            self.titled = Some(self.page);
        }
        let root_error = self.errors.read(cx).is_root();
        let status = self.backend.read(cx).value().clone();
        let connection = self.connection.read(cx).value().clone();
        let page_error = self.errors.read(cx).is_page();
        if root_error {
            return div()
                .size_full()
                .track_focus(&self.root_focus)
                .tab_root(cx)
                .font_family(FONT)
                .bg(hsla(t.glass_solid))
                .text_color(hsla(t.foreground))
                .child(self.errors.clone());
        }
        let first_run_surface = self.first_run.read(cx).shell_surface();
        let starting = self.starting_line(first_run_surface, &status, window, cx);
        if first_run_surface == ShellSurface::Workspace && !self.first_run.read(cx).opened_ever() {
            self.workspace_painted_before_setup = true;
        }
        let root = div()
            .size_full()
            .track_focus(&self.root_focus)
            .tab_root(cx)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.notice_hub.update(cx, |hub, _| hub.pressed())),
            )
            .on_key_down(
                cx.listener(|this, _, _, cx| this.notice_hub.update(cx, |hub, _| hub.pressed())),
            )
            // P017: chips follow the command modifier (⌘ / Ctrl).
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                let held = event.modifiers.secondary(cx);
                if this.command_held != held {
                    this.command_held = held;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleNotifications, _, cx| {
                this.notices.update(cx, |centre, cx| centre.toggle(cx))
            }))
            .on_action(
                cx.listener(|this, _: &super::menus::ToggleSearch, window, cx| {
                    this.toggle_search(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &super::menus::ToggleTheme, window, cx| {
                    this.toggle_theme(window, cx)
                }),
            )
            // ⌘C (Edit ▸ Copy) copies the window's text selection, as
            // gpui_base's `Root` does; with none it goes on to the next taker.
            .on_action(|_: &gpui_base::input::Copy, window, cx| {
                let text = gpui_base::TextSelection::selected_text(window, cx)
                    .trim()
                    .to_string();
                if text.is_empty() {
                    cx.propagate();
                    return;
                }
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            });
        let workspace = (first_run_surface == ShellSurface::Workspace).then(|| {
            div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .flex_row()
                .child(self.sidebar(t, window, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .min_h(px(0.))
                        .flex()
                        .flex_col()
                        .child(self.page_body(page_error, t))
                        // State on the left, the shell's shortcuts on the right.
                        .child(
                            StatusBar::new()
                                .leading(self.session_state(&status, connection, t, cx))
                                .child(
                                    StatusBarHint::new(
                                        "search",
                                        "Search",
                                        ShortcutKeys::for_action(&super::menus::ToggleSearch),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| this.toggle_search(window, cx),
                                    )),
                                )
                                .child({
                                    let preview_open = !self.preview.read(cx).is_closed();
                                    StatusBarHint::new(
                                        "preview",
                                        "Preview",
                                        ShortcutKeys::for_action(&super::menus::TogglePreview),
                                    )
                                    .pressed(preview_open)
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.preview
                                                .update(cx, |preview, cx| preview.toggle_open(cx));
                                        },
                                    ))
                                })
                                .child(
                                    StatusBarHint::new(
                                        "notes",
                                        "Notes",
                                        ShortcutKeys::for_action(&super::menus::ToggleNotes),
                                    )
                                    .pressed(crate::screens::notes::window::handle(cx).is_some())
                                    .on_click(cx.listener(
                                        |_, _, window, cx| {
                                            window.dispatch_action(
                                                Box::new(super::menus::ToggleNotes),
                                                cx,
                                            )
                                        },
                                    )),
                                )
                                .child(
                                    StatusBarHint::new(
                                        "stream-manager",
                                        "Stream Manager",
                                        ShortcutKeys::for_action(
                                            &super::menus::ToggleStreamManager,
                                        ),
                                    )
                                    .pressed(
                                        crate::screens::stream_manager::window::handle(cx)
                                            .is_some(),
                                    )
                                    .on_click(cx.listener(
                                        |_, _, window, cx| {
                                            window.dispatch_action(
                                                Box::new(super::menus::ToggleStreamManager),
                                                cx,
                                            )
                                        },
                                    )),
                                )
                                // Plan 263 R4: "Ring light" while it is on.
                                .children(crate::ring_light::status_chip(cx))
                                // Plan 269 S2: "Zoom 2×" while zoomed.
                                .children(crate::focus_zoom::status_chip(cx))
                                // Plan 274 S2: "Pointing" while a mark is up.
                                .children(crate::point::status_chip(cx))
                                .child(self.notices.clone()),
                        ),
                )
        });
        root.font_family(FONT)
            .flex()
            .flex_col()
            .bg(hsla(t.glass_solid))
            .text_color(hsla(t.foreground))
            // The window's text selection (`SelectableText`, P184): one
            // zero-sized layer, the root's first child (gpui_base's rule).
            .child(gpui_base::TextSelectionLayer)
            .children(workspace)
            .when(first_run_surface == ShellSurface::Workspace, |shell| {
                shell
                    .child(self.palette.clone())
                    .child(self.go_live.clone())
                    .child(self.dialogs.clone())
            })
            .when(first_run_surface == ShellSurface::Setup, |shell| {
                shell.child(self.first_run.clone())
            })
            .children(starting)
            // The toasts stay with assistive technology while a dialog leaves
            // the rest of the window out (W193): one answering a press inside
            // the dialog is still announced. The layer covers the root, so
            // the toasts sit where they did without it.
            .child(
                div()
                    .id("toast-layer")
                    .absolute()
                    .inset_0()
                    .aria_exposed_behind_modal()
                    .child(self.notices.read(cx).toasts()),
            )
            // Last, so its paint ends the frame (plan 261 S3).
            .children(self.page_frame_from.take().map(page_frame_probe))
    }
}

/// The Stream Manager's "Use Sign in" (P962), from any window: the main
/// window comes up on Destinations → Setup with the destination open.
pub fn open_destination_in_main(target_id: String, cx: &mut gpui::App) {
    let Some(main) = super::exit::ExitGuard::main_window(cx) else {
        return;
    };
    let Some(main) = main.downcast::<Shell>() else {
        return;
    };
    let _ = main.update(cx, |shell, window, cx| {
        shell.open_destination(&target_id, window, cx)
    });
    cx.activate(true);
}

/// The Stream Manager's "Chat commands…" (P1018), from any window: switches
/// the main window to Destinations → Setup (where Chat commands live).
pub fn open_chat_commands_in_main(cx: &mut gpui::App) {
    let Some(main) = super::exit::ExitGuard::main_window(cx) else {
        return;
    };
    let Some(main) = main.downcast::<Shell>() else {
        return;
    };
    let _ = main.update(cx, |shell, window, cx| {
        shell.open_chat_commands(window, cx);
    });
}

/// The Stream Manager's Sidekick behaviour chips (P1003), from any window:
/// brings the main window up on Avatar → Greetings for `"greetings"` and
/// Sidekick → Chat for `"answers"` / `"banter"`.
pub fn open_buddy_behaviour_in_main(behaviour_id: &'static str, cx: &mut gpui::App) {
    let Some(main) = super::exit::ExitGuard::main_window(cx) else {
        return;
    };
    let Some(main) = main.downcast::<Shell>() else {
        return;
    };
    let _ = main.update(cx, |shell, window, cx| {
        if behaviour_id == "greetings" {
            shell.open_page(PageId::Avatar, window, cx);
            shell
                .avatar
                .update(cx, |avatar, cx| avatar.select_tab(1, cx));
        } else {
            shell.open_page(PageId::Ai, window, cx);
            shell
                .sidekick
                .update(cx, |sidekick, cx| sidekick.select_tab(1, cx));
        }
        window.activate_window();
    });
    cx.activate(true);
}

/// A watchdog fix clicked from the Stream Manager's stats-bar alert chip
/// (P946): relayed to the Studio window, using the same actions as the
/// Studio's own watchdog cards.
pub fn run_watchdog_fix_in_main(
    alert: videorc_app_core::livestream::watchdog::WatchdogAlert,
    fix: videorc_app_core::livestream::watchdog::WatchdogAlertFix,
    cx: &mut gpui::App,
) {
    use videorc_app_core::notices::{NoticeCommand, ToastRequest};
    use videorc_app_core::studio::StudioBackend;
    use videorc_app_core::studio::screen_views::{
        END_TAKEOVER_FIX_FAILED, UNMUTE_FIX_FAILED, WatchdogFixAction, watchdog_fix_action,
    };

    let Some(action) = watchdog_fix_action(&alert, &fix) else {
        return;
    };
    if let WatchdogFixAction::OpenUrl(url) = action {
        cx.open_url(&url);
        return;
    }
    if let Some(page) = crate::screens::studio::alerts::fix_page(&action) {
        if let Some(main) =
            super::exit::ExitGuard::main_window(cx).and_then(|w| w.downcast::<Shell>())
        {
            let _ = main.update(cx, |shell, window, cx| {
                shell.open_page(page, window, cx);
                window.activate_window();
            });
            cx.activate(true);
        }
        return;
    }
    match action {
        WatchdogFixAction::OpenAudio => {
            if let Some(main) =
                super::exit::ExitGuard::main_window(cx).and_then(|w| w.downcast::<Shell>())
            {
                let _ = main.update(cx, |shell, window, cx| {
                    shell.open_studio_audio(window, cx);
                    window.activate_window();
                });
                cx.activate(true);
            }
        }
        WatchdogFixAction::Unmute => {
            if let Some(shared) = cx.try_global::<super::accounts::Shared>() {
                let studio = shared.studio.clone();
                shared.runtime.spawn(async move {
                    if !studio.request_microphone_mute(false).await {
                        studio.post_press_answers(vec![NoticeCommand::Show(
                            ToastRequest::warning(UNMUTE_FIX_FAILED).finish(),
                        )]);
                    }
                });
            }
        }
        WatchdogFixAction::EndTakeover => {
            if let Some(shared) = cx.try_global::<super::accounts::Shared>() {
                let studio = shared.studio.clone();
                shared.runtime.spawn(async move {
                    if let Err(error) = studio.backend().screens_clear().await {
                        eprintln!("[videorc-app] Watchdog end takeover: {error}");
                        studio.post_press_answers(vec![NoticeCommand::Show(
                            ToastRequest::warning(END_TAKEOVER_FIX_FAILED).finish(),
                        )]);
                    }
                });
            }
        }
        WatchdogFixAction::ReconnectDestination(target_id) => {
            if let Some(shared) = cx.try_global::<super::accounts::Shared>() {
                let studio = shared.studio.clone();
                shared.runtime.spawn(async move {
                    studio.reconnect_watchdog_destination(&target_id).await;
                });
            }
        }
        WatchdogFixAction::OpenTakeovers
        | WatchdogFixAction::OpenScenes
        | WatchdogFixAction::OpenHealth
        | WatchdogFixAction::OpenLivestream
        | WatchdogFixAction::OpenUrl(_) => {}
    }
}

/// Whether the workspace currently hosts the docked Preview slot.
/// False while First-Run setup (or its pre-hydration placeholder) or an error
/// panel replaces the workspace, on the Studio while the Show stage replaces
/// the Preview (a talk-show room is open), or on any page other than Studio
/// (and Scene when Scene hosts the docked preview).
fn docked_preview_shown(
    page: PageId,
    scene_hosts_docked: bool,
    surface: ShellSurface,
    root_error: bool,
    page_error: bool,
    preview_replaced: bool,
) -> bool {
    !root_error
        && !page_error
        && surface == ShellSurface::Workspace
        && ((page == PageId::Studio && !preview_replaced)
            || (scene_hosts_docked && page == PageId::Layouts))
}

#[cfg(test)]
mod tests {
    use super::{
        BackendPhase, ClientLink, PageId, PlaceholderWait, SessionTone, SessionWords, ShellSurface,
        StatusLine, connect_failure, docked_preview_shown, starting_copy, until_next_clock_tick,
    };
    use videorc_app_core::studio::{Connection, Studio, StudioConfig, StudioSnapshot};
    use videorc_app_core::supervisor::ExitSummary;
    use videorc_app_core::{BackendClient, BackendState, ClientConfig, ConnectionState, Tone};

    const STARTING: (&str, bool) = ("Starting Videorc…", true);

    fn copy(status: &StatusLine, wait: &PlaceholderWait) -> (String, bool) {
        starting_copy(status, wait)
    }

    #[test]
    fn the_placeholder_says_videorc_is_starting_only_while_it_is() {
        let waiting = PlaceholderWait::default();
        let starting = StatusLine::of(&BackendState::Starting {
            generation: 1,
            attempt: None,
        });
        assert_eq!(starting.phase, BackendPhase::Starting);
        assert_eq!(copy(&starting, &waiting), (STARTING.0.into(), true));

        // A restart and the wait before one: the supervisor's words, by its
        // state (never by matching the copy).
        let retry = StatusLine::of(&BackendState::Starting {
            generation: 2,
            attempt: Some(1),
        });
        assert_eq!(retry.phase, BackendPhase::Restarting);
        assert_eq!(copy(&retry, &waiting), (retry.text.clone(), true));
        let restarting = StatusLine::of(&BackendState::Restarting {
            generation: 1,
            attempt: 1,
            delay: Duration::from_secs(1),
            exit: ExitSummary {
                code: Some(1),
                signal: None,
            },
        });
        assert_eq!(copy(&restarting, &waiting), (restarting.text.clone(), true));

        // A quit during a slow start is never "Starting".
        let stopping = StatusLine::of(&BackendState::Stopping { generation: 1 });
        assert_eq!(stopping.phase, BackendPhase::Stopping);
        let (line, working) = copy(&stopping, &waiting);
        assert_ne!(line, STARTING.0);
        assert_eq!((line, working), (stopping.text.clone(), true));

        // A final failure: its words, and no spinner beside them.
        let failed = StatusLine::of(&BackendState::Failed {
            generation: 1,
            reason: "Videorc couldn't start its engine.".into(),
        });
        assert_eq!(
            copy(&failed, &waiting),
            ("Videorc couldn't start its engine.".into(), false)
        );

        // Windows ending the session ended the backend: nothing restarts on
        // its own, so no spinner either.
        let session_ending = StatusLine::of(&BackendState::SessionEnding { generation: 1 });
        assert_eq!(session_ending.phase, BackendPhase::Ended);
        assert_eq!(
            copy(&session_ending, &waiting),
            (session_ending.text.clone(), false)
        );
    }

    #[test]
    fn after_ready_the_placeholder_names_what_it_still_waits_for() {
        let ready = StatusLine {
            text: "Backend ready".into(),
            tone: Tone::Ready,
            phase: BackendPhase::Ready,
        };
        // Connecting, or connected with the first settings read on its way.
        assert_eq!(
            copy(&ready, &PlaceholderWait::default()),
            (STARTING.0.into(), true)
        );
        // The socket dropped: the connection's own words.
        let dropped = PlaceholderWait {
            disconnected: Some("connection refused".into()),
            settings_failing: false,
        };
        assert_eq!(
            copy(&ready, &dropped),
            ("Disconnected: connection refused".into(), true)
        );
        // The settings read failed and is being tried again.
        let failing = PlaceholderWait {
            disconnected: None,
            settings_failing: true,
        };
        let (line, working) = copy(&ready, &failing);
        assert_eq!(line, "Videorc couldn't load its settings. Trying again…");
        assert!(working);
    }

    /// A new Studio's own snapshot, as the shell's mirror reads it.
    fn studio_snapshot() -> StudioSnapshot {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (_, backend) = tokio::sync::watch::channel(BackendState::Starting {
            generation: 0,
            attempt: None,
        });
        let (client, _) = BackendClient::start(backend, ClientConfig::default());
        Studio::new(std::sync::Arc::new(client), StudioConfig::default()).snapshot()
    }

    #[test]
    fn the_placeholder_reads_the_studio_and_the_client() {
        let ready = StatusLine {
            text: "Backend ready".into(),
            tone: Tone::Ready,
            phase: BackendPhase::Ready,
        };
        let snapshot = studio_snapshot();
        assert!(matches!(snapshot.connection, Connection::Waiting));
        assert_eq!(PlaceholderWait::of(&snapshot), PlaceholderWait::default());

        // READY, and every connect fails before a socket opens: the Studio
        // stays Waiting, the client says Disconnected. The line names it,
        // and keeps it while the client tries again.
        let refused = ConnectionState::Disconnected {
            generation: 1,
            reason: "connection refused".into(),
        };
        let kept = connect_failure(None, &ClientLink::of(&refused));
        let line = |kept: &Option<String>| {
            copy(
                &ready,
                &PlaceholderWait::of(&snapshot).with_connect_failure(kept.as_deref()),
            )
        };
        assert_eq!(
            line(&kept),
            ("Disconnected: connection refused".into(), true)
        );
        let retrying = ClientLink::of(&ConnectionState::Connecting { generation: 1 });
        assert_eq!(retrying, ClientLink::Connecting);
        let kept = connect_failure(kept, &retrying);
        assert_eq!(
            line(&kept),
            ("Disconnected: connection refused".into(), true)
        );
        // No ready backend to try (a restart): the failure is gone.
        assert_eq!(
            connect_failure(
                kept.clone(),
                &ClientLink::of(&ConnectionState::WaitingForBackend)
            ),
            None
        );
        assert_eq!(
            connect_failure(kept.clone(), &ClientLink::of(&ConnectionState::Closed)),
            None
        );
        assert_eq!(connect_failure(None, &retrying), None);

        // The Studio's own drop wins over the client's older words.
        let mut dropped = snapshot.clone();
        dropped.connection = Connection::Disconnected {
            reason: "socket closed".into(),
        };
        assert_eq!(
            copy(
                &ready,
                &PlaceholderWait::of(&dropped).with_connect_failure(kept.as_deref())
            ),
            ("Disconnected: socket closed".into(), true)
        );

        // Connected, settings not in yet: another request's error is not a
        // settings failure; the settings retry itself is.
        let mut connected = snapshot.clone();
        connected.connection = Connection::Connected { pid: 1 };
        connected.last_error = Some("devices.list failed".into());
        assert!(!connected.settings.hydrated);
        assert!(!connected.settings_retry_pending);
        assert_eq!(
            copy(&ready, &PlaceholderWait::of(&connected)),
            (STARTING.0.into(), true)
        );
        connected.settings_retry_pending = true;
        assert_eq!(
            copy(&ready, &PlaceholderWait::of(&connected)).0,
            "Videorc couldn't load its settings. Trying again…"
        );
        // Once the settings are in, the placeholder is gone; nothing blames
        // them.
        connected.settings.hydrated = true;
        assert!(!PlaceholderWait::of(&connected).settings_failing);
    }
    use chrono::TimeZone;
    use std::time::Duration;

    fn words(pulse: bool, started_at: Option<&str>) -> SessionWords {
        SessionWords {
            label: if pulse { "Recording" } else { "Ready" },
            tone: if pulse {
                SessionTone::Live
            } else {
                SessionTone::Good
            },
            pulse,
            also_records: false,
            started_at: started_at.map(str::to_string),
        }
    }

    #[test]
    fn the_sidebar_and_status_bar_clocks_show_only_while_the_session_pulses() {
        let now = chrono::Utc.with_ymd_and_hms(2026, 12, 3, 12, 1, 5).unwrap();
        // P004 + P036: recording for 1:05, both clocks read it.
        assert_eq!(
            words(true, Some("2026-12-03T12:00:00Z")).clocks(now),
            (Some("1:05".into()), Some("1:05".into()))
        );
        // No readable start: the sidebar still shows 0:00, the status bar
        // nothing (`SessionClock` vs `StatusBarSessionState`).
        assert_eq!(words(true, None).clocks(now), (None, Some("0:00".into())));
        // Ready: no clock anywhere, so the slab keeps its shortcut chip.
        assert_eq!(
            words(false, Some("2026-12-03T12:00:00Z")).clocks(now),
            (None, None)
        );
    }

    #[test]
    fn the_clock_tick_waits_for_the_next_whole_second_of_the_session() {
        let started = Some("2026-12-03T12:00:00Z");
        let now = chrono::Utc.with_ymd_and_hms(2026, 12, 3, 12, 0, 7).unwrap()
            + chrono::Duration::milliseconds(250);
        assert_eq!(
            until_next_clock_tick(started, now),
            Duration::from_millis(750)
        );
        // On the second: a whole second to the next one.
        let on = chrono::Utc.with_ymd_and_hms(2026, 12, 3, 12, 0, 7).unwrap();
        assert_eq!(until_next_clock_tick(started, on), Duration::from_secs(1));
        // No start time: tick each second.
        assert_eq!(until_next_clock_tick(None, now), Duration::from_secs(1));
    }

    #[test]
    fn docked_preview_hides_off_studio_and_under_setup_or_error_surfaces() {
        assert!(docked_preview_shown(
            PageId::Studio,
            false,
            ShellSurface::Workspace,
            false,
            false,
            false
        ));
        assert!(!docked_preview_shown(
            PageId::Settings,
            false,
            ShellSurface::Workspace,
            false,
            false,
            false
        ));
        // Scene hosts docked preview only when the presenter supports it.
        assert!(docked_preview_shown(
            PageId::Layouts,
            true,
            ShellSurface::Workspace,
            false,
            false,
            false
        ));
        assert!(!docked_preview_shown(
            PageId::Layouts,
            false,
            ShellSurface::Workspace,
            false,
            false,
            false
        ));
        // First-Run setup and pre-hydration placeholder replace the workspace:
        // docked preview MUST hide even when the underlying page is Studio or Scene.
        assert!(!docked_preview_shown(
            PageId::Studio,
            true,
            ShellSurface::Setup,
            false,
            false,
            false
        ));
        assert!(!docked_preview_shown(
            PageId::Layouts,
            true,
            ShellSurface::Setup,
            false,
            false,
            false
        ));
        assert!(!docked_preview_shown(
            PageId::Studio,
            false,
            ShellSurface::Placeholder,
            false,
            false,
            false
        ));
        // Root and page crash panels replace the Studio body.
        assert!(!docked_preview_shown(
            PageId::Studio,
            false,
            ShellSurface::Workspace,
            true,
            false,
            false
        ));
        assert!(!docked_preview_shown(
            PageId::Studio,
            false,
            ShellSurface::Workspace,
            false,
            true,
            false
        ));
    }

    #[test]
    fn docked_preview_hides_while_the_show_stage_replaces_it() {
        // A talk-show room is open: the Studio shows the Show stage, not the
        // Preview, so the docked child must not cover the room view.
        assert!(!docked_preview_shown(
            PageId::Studio,
            false,
            ShellSurface::Workspace,
            false,
            false,
            true
        ));
        // The Scene page still hosts it where it supports docking.
        assert!(docked_preview_shown(
            PageId::Layouts,
            true,
            ShellSurface::Workspace,
            false,
            false,
            true
        ));
    }
}
