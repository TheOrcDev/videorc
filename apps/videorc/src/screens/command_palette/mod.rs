//! The shell's Search door (`command-palette.tsx`). Commands are rebuilt
//! from confirmed core state at activation as well as while searching; no
//! stale row bypasses a gate. Electron's groups in its order (Session,
//! Pages, Windows, Scenes, Sounds, Avatar, Sidekick, Settings, Appearance),
//! each under its heading; a row's value is the footer's words and what
//! search matches, its context follows the title, its key sits at the end.
use crate::app::a11y_disabled::A11yDisabledExt as _;
use gpui::{
    Context, Entity, EntityInputHandler, EventEmitter, Focusable, ScrollHandle, SharedString,
    Window, div, prelude::*, px,
};
use serde_json::{Value, json};
use std::sync::Arc;
use videorc_app_core::buddy::copy::{AVATAR_TABS, TABS as SIDEKICK_TABS};
use videorc_app_core::desktop::capture_protection::{self, HideMethod};
use videorc_app_core::livestream::copy as livestream_copy;
use videorc_app_core::livestream::go_live_copy::{GO_LIVE_COMMAND, START_RECORDING_COMMAND};
use videorc_app_core::protocol::{SoundboardState, VirtualCameraStatus};
use videorc_app_core::settings_page::agents::copy as agents_copy;
use videorc_app_core::shortcuts::shortcut_accelerator;
use videorc_app_core::studio::audio_section::bound_accelerator;
use videorc_app_core::studio::camera_background_view::{self, ChoiceId};
use videorc_app_core::studio::fixed_picture;
use videorc_app_core::studio::inspector::AgentsState;
use videorc_app_core::studio::scene_on_stream::{
    SCREEN_PRIVACY_GET_METHOD, screen_hide_accelerator, screen_privacy_action_label,
};
use videorc_app_core::studio::scenes_section;
use videorc_app_core::studio::screen_views::talk_show_room;
use videorc_app_core::studio::virtual_camera::OutputCameraView;
use videorc_app_core::studio::{
    StudioBackend, families, inspector::StartGates, transport::TransportView,
};
use videorc_app_core::user_error::{
    Failure, UserErrorContext, backend_error_toast, toast_user_error,
};
use videorc_app_core::{BackendClient, StopOrigin, Studio};
use videorc_app_core::{
    nav::{self, PageId, ThemeChoice},
    settings_page::SettingsTab,
};
use videorc_kit::{
    ShortcutKeys,
    command::{
        CommandEmpty, CommandFooter, CommandGroup, CommandInput, CommandItem, CommandList,
        CommandSeparator, InputEvent, InputState, command_dialog,
    },
    dialog::DialogHandle,
    icon::{IconName, icon},
    theme::{current, hsla},
};

use crate::app::hotkeys::{ShortcutActions, StudioActions};
use crate::screens::studio::transport::{RefusalShown, start_recording_shown};

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Page(PageId),
    Settings(SettingsTab),
    Setup,
    Preview,
    StreamManager,
    Notes,
    CaptionsReader,
    Notifications,
    Record,
    /// Go live…: the Go Live dialog, as the transport's button opens it.
    GoLive,
    /// Hide screen: the global key's own toggle.
    HideScreen,
    Stop,
    Microphone,
    Clip(u32),
    Scene(String),
    /// Cut to a ready camera (plan 279).
    CutToCamera {
        id: String,
        close_up: bool,
    },
    /// Plan 279 M8: Sources, with the Sync check open.
    CheckCameraSync,
    /// Studio's Add scene… (plan 231 D14): the Studio page opens its picker.
    AddScene,
    /// Background settings (P575): Scene opens on the camera's Background.
    SceneBackground,
    /// Edit scene (plan 215 D4, P096): the Scene page, which turns its editor
    /// on as it lands, as the Studio's own Edit scene.
    EditScene,
    /// Upcoming events and Discord announcements (P097): Destinations on
    /// that tab (`openLivestreamView`).
    DestinationsView(DestinationsView),
    /// Connect an agent… (plan 209 S7, P107): Settings → Remote with the
    /// connect dialog open.
    ConnectAgent,
    Theme(ThemeChoice),
    Chat,
    /// Play one soundboard pad (P103).
    PlaySound(String),
    /// Stop every playing sound (P103).
    StopAllSounds,
    /// Plan 268 C3: a 5-minute "Starting soon" countdown that ends on the
    /// scene on stream, and its stop.
    StartCountdown,
    StopCountdown,
    /// One of the Avatar page's tabs, by its index in `AVATAR_TABS`.
    AvatarTab(usize),
    /// One of Sidekick's tabs, by its index in `TABS`.
    SidekickTab(usize),
    /// Plan 214 E2: Output → Videorc Camera's switch, to this state.
    VideorcCamera(bool),
    /// Plan 263 R4: the ring light, to this state.
    RingLight(bool),
    /// Plan 263 R4: the Studio, with the ring light's popover open.
    RingLightSettings,
    /// Plan 283.
    BlindSpots(bool),
    BlindSpotsPeek,
    BlindSpotsSettings,
    /// Plan 269 S2: Focus zoom, to this state.
    FocusZoom(bool),
    /// Plan 269 S2: the Studio, with Focus zoom's popover open.
    FocusZoomSettings,
    /// Plan 274 S2: Point, to this state.
    Point(bool),
    /// Plan 274 S2: a Point mark at the pointer now.
    PointHere,
    /// Plan 274 S2: the Studio, with Point's popover open.
    PointSettings,
    /// Plan 258 S5 (P089, P090): the camera's Background, as the Studio's
    /// Camera row picks it (`background.choose`).
    CameraBackground(ChoiceId),
    /// Plan 209 D12 (P094): every agent cut and Agents off.
    StopAgents,
    /// Plan 215 D6 (P100): the Stream Manager's Hide from stream, to this
    /// state, with the window open or closed.
    StreamManagerHidden(bool),
    /// Plan 186 S7 (P102): one banner shown or hidden.
    Banner {
        id: String,
        show: bool,
    },
    /// Plan 186 S7 (P102): every banner hidden (`hideBanner()`).
    HideAllBanners,
}

/// A Destinations tab ⌘K opens (`openLivestreamView`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DestinationsView {
    Upcoming,
    Discord,
}

/// `STOP_AGENTS_COMMAND` (`lib/agents-view.ts:43`).
const STOP_AGENTS_COMMAND: &str = "Stop agents";
/// `HIDE_ALL_BANNERS` (`command-palette.tsx:676`).
const HIDE_ALL_BANNERS: &str = "Hide all banners";

/// A banner as ⌘K reads it (`banners.list`).
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteBanner {
    pub id: String,
    pub name: String,
    pub shown: bool,
}

/// `screen.privacy.get`'s `hidden` for the Hide/Show screen row. A read that
/// failed (or an answer without it) reads as shown, so the row still says
/// "Hide screen" as it did before the read, rather than dropping out.
fn screen_hidden_of(answer: Option<&Value>) -> bool {
    answer
        .and_then(|privacy| privacy.get("hidden"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// `banners.list`'s answer: the list itself or `{banners: [...]}`, read for
/// the three fields the rows need, so a banner from an older or newer backend
/// still reads; an unreadable answer or row is left out.
fn parse_banners(value: Value) -> Vec<PaletteBanner> {
    let list = value.get("banners").cloned().unwrap_or(value);
    list.as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    Some(PaletteBanner {
                        id: row.get("id")?.as_str()?.to_string(),
                        name: row.get("name")?.as_str()?.to_string(),
                        shown: row.get("shown").and_then(Value::as_bool).unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `command-palette.tsx:654-686`: each banner by its verb now, then Hide all
/// banners while any shows.
fn banner_commands(banners: &[PaletteBanner]) -> Vec<(String, Command)> {
    let mut rows: Vec<(String, Command)> = banners
        .iter()
        .map(|banner| {
            let verb = if banner.shown { "Hide" } else { "Show" };
            (
                format!("{verb} banner: {}", banner.name),
                Command::Banner {
                    id: banner.id.clone(),
                    show: !banner.shown,
                },
            )
        })
        .collect();
    if banners.iter().any(|banner| banner.shown) {
        rows.push((HIDE_ALL_BANNERS.to_string(), Command::HideAllBanners));
    }
    rows
}

/// `command-palette.tsx:332-354` (plan 258 S5): the camera's Background
/// commands, only with a camera picked. The blur command by state (P089) is
/// left out where an effect can't be turned on (`effect_reason`) unless one
/// is on, since turning one off always can; the green screen switch (P090)
/// is always there with a camera.
fn camera_background_commands(
    camera_selected: bool,
    background: &Value,
    layout: &Value,
    effect_reason: Option<&str>,
) -> Vec<(&'static str, String, ChoiceId)> {
    if !camera_selected {
        return Vec::new();
    }
    let mut rows = Vec::new();
    if camera_background_view::is_effect(Some(background)) || effect_reason.is_none() {
        let (label, next) = camera_background_view::command(background);
        rows.push((CAMERA_BACKGROUND_ROW, label.to_string(), next));
    }
    let keyed = layout["cameraChromaKeyEnabled"] == Value::Bool(true);
    rows.push((
        GREEN_SCREEN_ROW,
        camera_background_view::green_screen_command_label(layout),
        if keyed {
            ChoiceId::Off
        } else {
            ChoiceId::Green
        },
    ));
    rows
}

/// Plan 279: "Cut to Overhead camera" for each ready camera, and each
/// close-up, that isn't on stream; none with nothing to cut between.
fn camera_cut_rows(cuts: Vec<crate::cameras::PaletteCut>, connected: bool) -> Vec<Row> {
    cuts.into_iter()
        .map(|cut| {
            Row::new(
                if cut.close_up {
                    format!("camera-cut-close-{}", cut.id)
                } else {
                    format!("camera-cut-{}", cut.id)
                },
                "Session",
                videorc_app_core::cameras::copy::cut_to(&cut.name),
                Command::CutToCamera {
                    id: cut.id,
                    close_up: cut.close_up,
                },
                connected,
            )
            .keywords(&["camera", "switch camera", "angle", "close-up"])
            .shortcut(cut.key)
            .context("Camera")
        })
        .collect()
}

/// Plan 279 M8: with two or more ready cameras.
fn camera_sync_row(can_check: Option<bool>) -> Option<Row> {
    Some(
        Row::new(
            "camera-sync-check",
            "Session",
            videorc_app_core::cameras::sync_copy::CHECK_COMMAND,
            Command::CheckCameraSync,
            can_check?,
        )
        .keywords(&["camera", "lip sync", "delay", "late", "clap"])
        .context("Sources"),
    )
}

/// Plan 263 R4: "Turn on ring light" or "Turn off ring light", and "Ring
/// light settings".
fn ring_light_rows(state: crate::ring_light::PaletteState) -> Vec<Row> {
    use crate::ring_light::PaletteState;
    const KEYWORDS: [&str; 6] = [
        "light",
        "lamp",
        "face",
        "edge light",
        "glow",
        "screen light",
    ];
    let on = state == PaletteState::On;
    vec![
        Row::new(
            "ring-light",
            "Session",
            if on {
                RING_LIGHT_TURN_OFF
            } else {
                RING_LIGHT_TURN_ON
            },
            Command::RingLight(!on),
            state != PaletteState::Unavailable,
        )
        .keywords(&KEYWORDS)
        .context("Studio"),
        Row::new(
            "ring-light-settings",
            "Session",
            crate::ring_light::ui::SETTINGS_LABEL,
            Command::RingLightSettings,
            true,
        )
        .keywords(&KEYWORDS)
        .context("Studio"),
    ]
}

/// Plan 269 S2: "Focus zoom in" or "Focus zoom out", and "Focus zoom
/// settings".
fn focus_zoom_rows(state: crate::focus_zoom::PaletteState) -> Vec<Row> {
    use crate::focus_zoom::PaletteState;
    use videorc_app_core::studio::focus_zoom::{PALETTE_IN, PALETTE_OUT, SETTINGS_LABEL};
    const KEYWORDS: [&str; 5] = ["zoom", "magnify", "pointer", "cursor", "code"];
    let on = state == PaletteState::On;
    vec![
        Row::new(
            "focus-zoom",
            "Session",
            if on { PALETTE_OUT } else { PALETTE_IN },
            Command::FocusZoom(!on),
            state != PaletteState::Unavailable,
        )
        .keywords(&KEYWORDS)
        .context("Studio"),
        Row::new(
            "focus-zoom-settings",
            "Session",
            SETTINGS_LABEL,
            Command::FocusZoomSettings,
            true,
        )
        .keywords(&KEYWORDS)
        .context("Studio"),
    ]
}

/// Plan 283: Blind spots on or off, a look at it now, and its settings; none
/// where the outline can't be drawn.
fn blind_spots_rows(state: Option<bool>) -> Vec<Row> {
    use videorc_app_core::blind_spots::copy;
    const KEYWORDS: [&str; 6] = [
        "blind spot",
        "camera covers",
        "outline",
        "hidden behind camera",
        "overlap",
        "peek",
    ];
    let Some(on) = state else {
        return Vec::new();
    };
    [
        (
            "blind-spots",
            if on {
                copy::PALETTE_OFF
            } else {
                copy::PALETTE_ON
            },
            Command::BlindSpots(!on),
        ),
        (
            "blind-spots-peek",
            copy::PEEK_LABEL,
            Command::BlindSpotsPeek,
        ),
        (
            "blind-spots-settings",
            copy::SETTINGS_LABEL,
            Command::BlindSpotsSettings,
        ),
    ]
    .into_iter()
    .map(|(id, words, command)| {
        Row::new(id, "Session", words, command, true)
            .keywords(&KEYWORDS)
            .context("Studio")
    })
    .collect()
}

/// Plan 274 S2: "Turn Point on" or "Turn Point off", "Point here" (off
/// while a mark can't show) and "Point settings".
fn point_rows(state: crate::point::PaletteState) -> Vec<Row> {
    use videorc_app_core::studio::point::{KEY_LABEL, PALETTE_OFF, PALETTE_ON, SETTINGS_LABEL};
    const KEYWORDS: [&str; 6] = [
        "point",
        "circle",
        "pointer",
        "look at this",
        "mark",
        "highlight",
    ];
    vec![
        Row::new(
            "point",
            "Session",
            if state.on { PALETTE_OFF } else { PALETTE_ON },
            Command::Point(!state.on),
            true,
        )
        .keywords(&KEYWORDS)
        .context("Studio"),
        Row::new(
            "point-here",
            "Session",
            KEY_LABEL,
            Command::PointHere,
            state.can_mark,
        )
        .keywords(&KEYWORDS)
        .context("Studio"),
        Row::new(
            "point-settings",
            "Session",
            SETTINGS_LABEL,
            Command::PointSettings,
            true,
        )
        .keywords(&KEYWORDS)
        .context("Studio"),
    ]
}

const RING_LIGHT_TURN_ON: &str = "Turn on ring light";
const RING_LIGHT_TURN_OFF: &str = "Turn off ring light";

/// The two Background rows' ids (P089, P090).
const CAMERA_BACKGROUND_ROW: &str = "camera-background";
const GREEN_SCREEN_ROW: &str = "green-screen";

/// `command-palette.tsx:578-603` (plan 215 D6): the Stream Manager's Hide
/// from stream by state; a platform that can't hide a window keeps the row,
/// off, with the reason as its context.
fn stream_manager_hidden_command(
    hidden: bool,
    method: HideMethod,
) -> (String, bool, Option<&'static str>) {
    let label = if hidden {
        format!("Show {STREAM_MANAGER} on stream")
    } else {
        format!("Hide {STREAM_MANAGER} from stream")
    };
    let unsupported = method == HideMethod::Unsupported;
    (
        label,
        !unsupported,
        unsupported.then_some(capture_protection::UNSUPPORTED_REASON),
    )
}

/// `WINDOW_NAMES.streamManager`.
const STREAM_MANAGER: &str = "Stream Manager";

/// `VIDEORC_CAMERA_COPY.turnOn` / `.turnOff` (`virtual-camera-view.ts`).
const CAMERA_TURN_ON: &str = "Turn Videorc Camera on";
const CAMERA_TURN_OFF: &str = "Turn Videorc Camera off";
/// `VIDEORC_CAMERA_SWITCH_TOAST_ID` (`use-virtual-camera.ts`): one failure
/// toast for the switch, wherever it was pressed.
const CAMERA_SWITCH_TOAST_ID: &str = "virtual-camera-switch";
#[derive(Clone)]
struct Row {
    id: String,
    group: &'static str,
    /// The words on the row.
    label: String,
    /// cmdk's `value`: the footer's words and what search matches.
    value: String,
    /// The secondary context after the title (`Context`).
    context: Option<&'static str>,
    /// The key that runs it, as an accelerator (`CommandShortcut`).
    shortcut: Option<String>,
    /// The look or the switch in use wears the check: `Some` on a row that
    /// can wear one (the Appearance group), read as checked or not; `None`
    /// on every other row.
    checked: Option<RowCheck>,
    keywords: Vec<String>,
    command: Command,
    enabled: bool,
    /// The row's glyph (`<XIcon className="size-4" />` before the title).
    icon: Option<IconName>,
}
impl Row {
    fn new(
        id: impl Into<String>,
        group: &'static str,
        label: impl Into<String>,
        command: Command,
        enabled: bool,
    ) -> Self {
        let label = label.into();
        let icon = command_icon(&command);
        Self {
            icon,
            id: id.into(),
            group,
            value: label.clone(),
            label,
            context: None,
            shortcut: None,
            checked: None,
            keywords: Vec::new(),
            command,
            enabled,
        }
    }
    fn keywords(mut self, words: &[&str]) -> Self {
        self.keywords = words.iter().map(|s| s.to_string()).collect();
        self
    }
    fn value(mut self, value: impl Into<String>) -> Self {
        self.value = value.into();
        self
    }
    fn context(mut self, context: &'static str) -> Self {
        self.context = Some(context);
        self
    }
    fn shortcut(mut self, accelerator: Option<String>) -> Self {
        self.shortcut = accelerator.filter(|accelerator| !accelerator.is_empty());
        self
    }
    fn checked(mut self, check: RowCheck) -> Self {
        self.checked = Some(check);
        self
    }
    fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }
}

/// The microphone row's glyph: the microphone, as the Studio's mute button
/// draws it (`MuteToggle`), never a speaker (release check e24c). It shows
/// what the row will do: struck to mute, plain to unmute.
fn microphone_icon(muted: bool) -> IconName {
    if muted {
        IconName::Microphone
    } else {
        IconName::MicrophoneSlash
    }
}

/// Each command's glyph in Electron's palette (`command-palette.tsx`, the
/// aliases in `icons.tsx`). Hide screen has none there. Mute picks its
/// microphone at the row, from the microphone's state.
fn command_icon(command: &Command) -> Option<IconName> {
    Some(match command {
        Command::Page(page) => crate::app::shell::page_icon(*page),
        Command::Settings(_) | Command::Setup => IconName::GearSix,
        Command::Preview => IconName::Eye,
        Command::StreamManager | Command::Chat => IconName::ChatCircle,
        Command::Notes => IconName::NotePencil,
        Command::CaptionsReader => IconName::ClosedCaptioning,
        Command::Notifications => IconName::Bell,
        Command::Record => IconName::Record,
        Command::GoLive => IconName::Broadcast,
        Command::HideScreen => return None,
        Command::Stop | Command::StopAllSounds | Command::StopCountdown => IconName::Stop,
        Command::StartCountdown => IconName::ArrowCounterClockwise,
        Command::Microphone => microphone_icon(false),
        Command::Clip(_) => IconName::Scissors,
        Command::Scene(_) | Command::AddScene => IconName::SquaresFour,
        Command::SceneBackground => IconName::SlidersHorizontal,
        // `EditIcon`, `LivestreamIcon` and `TerminalIcon`.
        Command::EditScene => IconName::PencilSimple,
        Command::DestinationsView(_) => IconName::Broadcast,
        Command::ConnectAgent => IconName::Terminal,
        Command::Theme(ThemeChoice::Light) => IconName::SunFill,
        Command::Theme(ThemeChoice::Dark) => IconName::MoonFill,
        Command::Theme(ThemeChoice::System) => IconName::Desktop,
        Command::PlaySound(_) => IconName::SpeakerHigh,
        // Electron draws the streamer's own Buddy picture (`OwnBuddyIcon`);
        // the Avatar page's glyph stands in.
        Command::AvatarTab(_) => IconName::Smiley,
        Command::SidekickTab(_) => IconName::UserSound,
        Command::VideorcCamera(_)
        | Command::CameraBackground(_)
        | Command::CutToCamera { .. }
        | Command::CheckCameraSync => IconName::VideoCamera,
        Command::RingLight(_) | Command::RingLightSettings => IconName::Lightbulb,
        Command::BlindSpots(_) | Command::BlindSpotsPeek | Command::BlindSpotsSettings => {
            IconName::FrameCorners
        }
        Command::FocusZoom(_) | Command::FocusZoomSettings => IconName::MagnifyingGlassPlus,
        Command::Point(_) | Command::PointHere | Command::PointSettings => IconName::Crosshair,
        Command::StopAgents => IconName::Stop,
        // `HiddenFromStreamIcon` (Phosphor's EyeClosed).
        Command::StreamManagerHidden(_) => IconName::EyeClosed,
        Command::Banner { .. } | Command::HideAllBanners => IconName::ImageSquare,
    })
}

/// Which windows are open when Search opens: their rows say Open or Close.
/// A row that wears the check when on: one of a group where one is on (the
/// theme in use) or a switch on its own (Chat in Studio).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RowCheck {
    Radio(bool),
    Toggle(bool),
}
impl RowCheck {
    fn on(self) -> bool {
        match self {
            RowCheck::Radio(on) | RowCheck::Toggle(on) => on,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct OpenWindows {
    pub preview: bool,
    pub notes: bool,
    pub stream_manager: bool,
    /// The Stream Manager's Hide from stream and how this platform hides a
    /// window (P100); none before its window module is installed.
    pub stream_manager_hidden: Option<(bool, HideMethod)>,
}
impl EventEmitter<Command> for CommandPalette {}
pub struct CommandPalette {
    studio: Arc<Studio<BackendClient>>,
    runtime: tokio::runtime::Handle,
    pub handle: DialogHandle,
    input: Entity<InputState>,
    rows: Vec<Row>,
    selected: usize,
    scroll: ScrollHandle,
    notifications_available: bool,
    dialogs: Option<Entity<crate::screens::dialogs::DialogsHost>>,
    /// Soundboard pads for ⌘K Sounds (P103); refreshed when Search opens.
    board: Option<SoundboardState>,
    windows: OpenWindows,
    /// Videorc Camera's status for its row; read when Search opens.
    camera: Option<VirtualCameraStatus>,
    /// What ⌘K reads each time Search opens, each `None` until this
    /// opening's own read answers, so a row never shows the last opening's
    /// state: `agents.status` for Stop agents (P094), `banners.list` for the
    /// Banners group (P102), `screen.privacy.get`'s `hidden` for Hide/Show
    /// screen (P088).
    reads: OpenReads,
    /// Which opening the reads belong to: an answer for an earlier one is
    /// dropped.
    opening: u64,
    /// The view tests' Studio state in place of the Studio's own, whose
    /// backend never starts (so its settings never hydrate).
    #[cfg(test)]
    snapshot: Option<videorc_app_core::studio::StudioSnapshot>,
}

/// One opening's backend reads (see [`CommandPalette::load_states`]).
#[derive(Clone, Debug, Default, PartialEq)]
struct OpenReads {
    agents: Option<AgentsState>,
    banners: Option<Vec<PaletteBanner>>,
    screen_hidden: Option<bool>,
}

impl OpenReads {
    /// Stop agents shows once `agents.status` says Agents is on.
    fn agents_on(&self) -> bool {
        self.agents.as_ref().is_some_and(|agents| agents.enabled)
    }

    /// The Hide/Show screen row's words once `screen.privacy.get` answered;
    /// offline it stays "Hide screen", off, as before.
    fn screen_row(&self, connected: bool) -> Option<&'static str> {
        match self.screen_hidden {
            Some(hidden) => Some(screen_privacy_action_label(hidden)),
            None if !connected => Some(screen_privacy_action_label(false)),
            None => None,
        }
    }

    /// The Banners group's rows once `banners.list` answered.
    fn banner_rows(&self) -> Vec<(String, Command)> {
        self.banners
            .as_deref()
            .map(banner_commands)
            .unwrap_or_default()
    }
}
impl CommandPalette {
    pub fn new(
        studio: Arc<Studio<BackendClient>>,
        runtime: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search commands…"));
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.selected = 0;
                    this.rows.clear();
                    this.refresh(cx);
                }
                InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } => this.run_selected(window, cx),
                _ => {}
            },
        )
        .detach();
        let mut changes = studio.watch();
        cx.spawn(async move |entity, cx| {
            while changes.changed().await.is_ok() {
                changes.borrow_and_update();
                if entity
                    .update(cx, |this, cx| {
                        if this.handle.is_open() {
                            this.refresh(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            studio,
            runtime,
            handle: DialogHandle::new(false),
            input,
            rows: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            notifications_available: false,
            dialogs: None,
            board: None,
            windows: OpenWindows::default(),
            camera: None,
            reads: OpenReads::default(),
            opening: 0,
            #[cfg(test)]
            snapshot: None,
        }
    }

    fn snapshot(&self) -> videorc_app_core::studio::StudioSnapshot {
        #[cfg(test)]
        if let Some(snapshot) = &self.snapshot {
            return snapshot.clone();
        }
        self.studio.snapshot()
    }

    /// What ⌘K reads from the backend each time Search opens, the three at
    /// once, each row following its own answer: `agents.status` (P094),
    /// `banners.list` (P102) and `screen.privacy.get` (P088). A failed
    /// agents or banners read leaves its rows out for this opening; a failed
    /// privacy read still shows "Hide screen", as before the read.
    fn load_states(&mut self, cx: &mut Context<Self>) {
        self.opening += 1;
        self.reads = OpenReads::default();
        if !self.studio.is_connected() {
            return;
        }
        let opening = self.opening;
        let studio = self.studio.clone();
        let agents = self.runtime.spawn(async move {
            studio
                .backend()
                .request("agents.status", json!({}))
                .await
                .ok()
                .map(|status| AgentsState::read(&status))
        });
        let studio = self.studio.clone();
        let banners = self
            .runtime
            .spawn(async move { studio.banners().await.ok().map(parse_banners) });
        let studio = self.studio.clone();
        let privacy = self.runtime.spawn(async move {
            studio
                .backend()
                .request(SCREEN_PRIVACY_GET_METHOD, Value::Null)
                .await
                .ok()
                .map(|privacy| screen_hidden_of(Some(&privacy)))
                .or(Some(screen_hidden_of(None)))
        });
        self.take_read(opening, agents, |reads, agents| reads.agents = agents, cx);
        self.take_read(
            opening,
            banners,
            |reads, banners| reads.banners = banners,
            cx,
        );
        self.take_read(
            opening,
            privacy,
            |reads, hidden| reads.screen_hidden = hidden,
            cx,
        );
    }

    /// One read's answer, kept when it belongs to this opening.
    fn take_read<T: Send + 'static>(
        &mut self,
        opening: u64,
        job: tokio::task::JoinHandle<Option<T>>,
        keep: fn(&mut OpenReads, Option<T>),
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let Ok(Some(answer)) = job.await else {
                return;
            };
            let _ = this.update(cx, |palette, cx| {
                if palette.opening != opening {
                    return;
                }
                keep(&mut palette.reads, Some(answer));
                if palette.handle.is_open() {
                    palette.refresh(cx);
                }
            });
        })
        .detach();
    }

    /// Videorc Camera's status (`virtualCamera.status`), for its row.
    fn load_camera(&mut self, cx: &mut Context<Self>) {
        if !self.studio.is_connected() {
            return;
        }
        let client = self.studio.backend().clone();
        let job = self.runtime.spawn(async move {
            client
                .request("virtualCamera.status", json!({}))
                .await
                .ok()
                .and_then(|value| serde_json::from_value::<VirtualCameraStatus>(value).ok())
        });
        cx.spawn(async move |this, cx| {
            let status = job.await.ok().flatten();
            let _ = this.update(cx, |palette, cx| {
                palette.camera = status;
                if palette.handle.is_open() {
                    palette.refresh(cx);
                }
            });
        })
        .detach();
    }

    fn load_board(&mut self, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { studio.backend().sounds_list().await })
                .await;
            let _ = this.update(cx, |palette, cx| {
                if let Ok(Ok(board)) = result {
                    palette.board = Some(board);
                    if palette.handle.is_open() {
                        palette.refresh(cx);
                    }
                }
            });
        })
        .detach();
    }
    /// The sidebar's visibility changed while Search may be open.
    pub fn refresh_page_shortcuts(&mut self, cx: &mut Context<Self>) {
        if self.handle.is_open() {
            self.refresh(cx);
        }
    }

    pub fn set_notifications_available(&mut self) {
        self.notifications_available = true;
    }
    /// The shell says which windows are open before Search opens.
    pub fn set_open_windows(&mut self, windows: OpenWindows) {
        self.windows = windows;
    }
    /// Where ⌘K's Record says why it was refused: in the start-blocked
    /// dialog once the main window bound it, else in the Studio's card and
    /// toast.
    fn record_refusal_shown(&self) -> RefusalShown {
        RefusalShown::with_dialog(self.dialogs.is_some())
    }

    pub fn bind_dialogs(&mut self, dialogs: Entity<crate::screens::dialogs::DialogsHost>) {
        self.dialogs = Some(dialogs);
    }
    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.handle.is_open() {
            self.handle.close(window, cx);
        } else {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.selected = 0;
            self.load_board(cx);
            self.load_camera(cx);
            self.load_states(cx);
            self.refresh(cx);
            self.handle.open(window, cx);
            cx.on_next_frame(window, |this, window, cx| {
                this.input.read(cx).focus_handle(cx).focus(window, cx);
            });
        }
        cx.notify();
    }
    fn catalogue(&self) -> Vec<Row> {
        let s = self.snapshot();
        let connected = self.studio.is_connected();
        // In an open talk-show room the room's reasons gate the starts, not
        // the local scene's sources (plan 224 C-G6). Go Live's checks hold
        // both starts while they run (B-14).
        let go_live_pending = self.studio.go_live_now().pending;
        let view = self.studio.with_cloud(|cloud| {
            TransportView::from_snapshot_in_room(
                &s,
                &StartGates::of_snapshot(&s),
                go_live_pending,
                cloud,
            )
        });
        let globals = s.settings.studio.global_shortcuts();
        let record_key = shortcut_accelerator("record-toggle");
        // Session: the transport's starts or its stop, in its words, then
        // Hide screen, the mute and the clips.
        let mut rows = vec![if view.active {
            Row::new(
                "stop",
                "Session",
                view.stop_label,
                Command::Stop,
                view.record_enabled,
            )
            .keywords(&["stop", "end", "recording", "livestream"])
            .shortcut(record_key)
        } else {
            Row::new(
                "record",
                "Session",
                START_RECORDING_COMMAND,
                Command::Record,
                view.record_enabled,
            )
            .keywords(&["record"])
            .shortcut(record_key)
        }];
        if !view.active {
            rows.push(
                Row::new(
                    "go-live",
                    "Session",
                    GO_LIVE_COMMAND,
                    Command::GoLive,
                    // Go Live's own state, never Record's (a cloud recording
                    // running in an open room blocks Record, not Go Live).
                    connected && view.go_live_command_enabled(),
                )
                .keywords(&["stream", "livestream", "broadcast"]),
            );
        }
        // P088: Hide screen or Show screen, by the backend's state once it
        // answered.
        if let Some(label) = self.reads.screen_row(connected) {
            rows.push(
                Row::new(
                    "hide-screen",
                    "Session",
                    label,
                    Command::HideScreen,
                    connected,
                )
                .shortcut(screen_hide_accelerator(
                    globals
                        .get("screenHideToggle")
                        .and_then(serde_json::Value::as_str),
                )),
            );
        }
        // P089 + P090 (plan 258 S5): the camera's Background as the Studio's
        // Camera row picks it, only with a camera.
        let camera_id = s.settings.capture.sources.camera_id.as_deref();
        let background = camera_background_view::background_for(
            s.settings.studio.get("cameraBackgrounds"),
            camera_id,
            s.settings.capture.camera_name.as_deref(),
            &s.sources.devices.devices,
        );
        let room_open = talk_show_room(self.studio.cloud_now().status.as_ref()).open;
        let effect_reason = camera_background_view::platform_reason(Some(
            crate::app::hotkeys::node_platform(),
        ))
        .or(camera_background_view::effects_lock(
            room_open,
            crate::cameras::background_limit(camera_id),
        ));
        for (id, label, choice) in camera_background_commands(
            camera_id.is_some_and(|id| !id.is_empty()),
            &background,
            &s.settings.capture_doc["layout"],
            effect_reason,
        ) {
            let words: &[&str] = if id == GREEN_SCREEN_ROW {
                &camera_background_view::GREEN_SCREEN_KEYWORDS
            } else {
                &camera_background_view::KEYWORDS
            };
            rows.push(
                Row::new(
                    id,
                    "Session",
                    label,
                    Command::CameraBackground(choice),
                    connected,
                )
                .keywords(words)
                .context("Camera"),
            );
        }
        rows.extend(camera_cut_rows(crate::cameras::palette_cuts(), connected));
        rows.extend(camera_sync_row(crate::cameras::palette_sync_check()));
        // Plan 263 R4: the ring light's two rows; the toggle is off while
        // the platform can't draw it, its settings always open.
        rows.extend(ring_light_rows(crate::ring_light::palette_state()));
        // Plan 269 S2: Focus zoom in or out (off while nothing can be
        // zoomed), and its settings.
        rows.extend(focus_zoom_rows(crate::focus_zoom::palette_state()));
        rows.extend(blind_spots_rows(crate::blind_spots::palette_state()));
        // Plan 274 S2: Point on or off, Point here and its settings.
        rows.extend(point_rows(crate::point::palette_state()));
        // Plan 214 E2 (`command-palette.tsx:356-380`): a mirror of Output →
        // Videorc Camera, never where the camera is hidden, off while it
        // can't run.
        let camera = OutputCameraView::of(
            self.camera.as_ref(),
            connected,
            crate::app::hotkeys::node_platform(),
        );
        if !camera.hidden {
            rows.push(
                Row::new(
                    "videorc-camera",
                    "Session",
                    if camera.checked {
                        CAMERA_TURN_OFF
                    } else {
                        CAMERA_TURN_ON
                    },
                    Command::VideorcCamera(!camera.checked),
                    !camera.disabled,
                )
                .keywords(&[
                    "camera",
                    "virtual camera",
                    "webcam",
                    "meet",
                    "zoom",
                    "teams",
                    "discord",
                    "facetime",
                    "other apps",
                ])
                // U17: a row that can't run says why where it says where.
                .context(
                    videorc_app_core::studio::virtual_camera::palette_disabled_reason(
                        &camera,
                        connected,
                        crate::app::hotkeys::node_platform(),
                    )
                    .unwrap_or("Output"),
                ),
            );
        }
        rows.push(
            Row::new(
                "mic",
                "Session",
                if s.settings.capture.audio.microphone_muted {
                    "Unmute microphone"
                } else {
                    "Mute microphone"
                },
                Command::Microphone,
                connected,
            )
            .icon(microphone_icon(s.settings.capture.audio.microphone_muted))
            .keywords(&["mic", "microphone", "audio", "mute", "silence"])
            .shortcut(bound_accelerator(&globals, "micToggle")),
        );
        if view.active || s.clips.state == videorc_app_core::protocol::ReplayBufferState::On {
            let clips: [(u32, &str, &str, &[&str]); 2] = [
                (
                    30,
                    "Save a 30-second clip",
                    "clipMark",
                    &["clip", "replay", "marker", "moment", "30", "seconds"],
                ),
                (
                    60,
                    "Save a 1-minute clip",
                    "clipMarkLong",
                    &["clip", "replay", "marker", "moment", "60", "minute", "long"],
                ),
            ];
            for (seconds, label, key, words) in clips {
                rows.push(
                    Row::new(
                        format!("clip-{seconds}"),
                        "Session",
                        label,
                        Command::Clip(seconds),
                        connected,
                    )
                    .keywords(words)
                    .shortcut(bound_accelerator(&globals, key)),
                );
            }
        }
        // P094 (plan 209 D12): every agent cut and Agents off, from anywhere,
        // while Agents is on.
        if self.reads.agents_on() {
            rows.push(
                Row::new(
                    "stop-agents",
                    "Session",
                    STOP_AGENTS_COMMAND,
                    Command::StopAgents,
                    connected,
                )
                .keywords(&[
                    "agents",
                    "ai",
                    "mcp",
                    "claude",
                    "cursor",
                    "codex",
                    "disconnect",
                    "off",
                ]),
            );
        }
        // Pages: one verb for every page, in sidebar order, Health last.
        // The shell routes every page, as its sidebar row does.
        // `command-palette.tsx:444`: Guests only while it is available
        // (`guestsVisible`), as its sidebar row.
        let guests = videorc_app_core::livestream::cloud_status::guests_visible(
            self.studio.cloud_now().status.as_ref(),
        );
        for page in nav::SIDEBAR_ORDER.into_iter().chain([PageId::Diagnostics]) {
            if page == PageId::Guests && !guests {
                continue;
            }
            rows.push(
                Row::new(
                    format!("page-{}", page.id()),
                    "Pages",
                    page.label(),
                    Command::Page(page),
                    true,
                )
                .value(format!("Open {}", page.label()))
                .keywords(page_keywords(page))
                .shortcut(page.accelerator(guests)),
            );
            // `command-palette.tsx:459-470`: Edit scene under Scene.
            if page == PageId::Layouts {
                rows.push(
                    Row::new(
                        "edit-scene",
                        "Pages",
                        scenes_section::copy::EDIT_SCENE,
                        Command::EditScene,
                        true,
                    )
                    .keywords(&["edit", "move camera", "resize", "freeform", "position"])
                    .context("Scene"),
                );
            }
            // `command-palette.tsx:471-487`: Background settings under Scene.
            if page == PageId::Layouts {
                let mut words: Vec<&str> = camera_background_view::KEYWORDS.to_vec();
                words.extend(camera_background_view::GREEN_SCREEN_KEYWORDS);
                words.extend(["blur strength", "similarity", "spill", "smoothness"]);
                rows.push(
                    Row::new(
                        "scene-background",
                        "Pages",
                        camera_background_view::SETTINGS_LABEL,
                        Command::SceneBackground,
                        true,
                    )
                    .keywords(&words)
                    .context("Scene"),
                );
            }
        }
        // `command-palette.tsx:490-510`: Destinations' Upcoming and Discord
        // tabs.
        rows.push(
            Row::new(
                "destinations-upcoming",
                "Pages",
                "Upcoming events",
                Command::DestinationsView(DestinationsView::Upcoming),
                true,
            )
            .value("Open Upcoming events")
            .keywords(&["schedule", "livestream", "events", "calendar"])
            .context("Destinations"),
        );
        rows.push(
            Row::new(
                "destinations-discord",
                "Pages",
                livestream_copy::DISCORD,
                Command::DestinationsView(DestinationsView::Discord),
                true,
            )
            .value(format!("Open {}", livestream_copy::DISCORD))
            .keywords(&[
                "discord",
                "webhook",
                "announce",
                "server",
                "go live post",
                "ping",
            ])
            .context("Destinations"),
        );
        rows.push(
            Row::new(
                "notifications",
                "Pages",
                "Open notifications",
                Command::Notifications,
                self.notifications_available,
            )
            .keywords(&["bell", "alerts", "problems", "warnings", "unread", "inbox"])
            .shortcut(shortcut_accelerator("notifications")),
        );
        // Windows: each by its one name, in the Window menu's order.
        let open_or_close = |open: bool, name: &str| {
            if open {
                format!("Close {name}")
            } else {
                format!("Open {name}")
            }
        };
        rows.push(
            Row::new(
                "preview",
                "Windows",
                open_or_close(self.windows.preview, "Preview"),
                Command::Preview,
                // Every platform has a Preview window: macOS's layer, Linux's
                // child and Windows' GPUI image (`preview/windows.rs`, gap L1).
                true,
            )
            .keywords(&["monitor", "stage", "window"])
            .shortcut(shortcut_accelerator("preview-window")),
        );
        rows.push(
            Row::new(
                "notes",
                "Windows",
                open_or_close(self.windows.notes, "Notes"),
                Command::Notes,
                true,
            )
            .keywords(&["script", "teleprompter", "window"])
            .shortcut(shortcut_accelerator("notes-window")),
        );
        rows.push(
            Row::new(
                "manager",
                "Windows",
                open_or_close(self.windows.stream_manager, "Stream Manager"),
                Command::StreamManager,
                true,
            )
            .keywords(&["chat", "comments", "activity", "viewers", "window", "buddy"])
            .shortcut(shortcut_accelerator("comments-window")),
        );
        // P100 (plan 215 D6): the Stream Manager's Hide from stream, with
        // the window closed too (the switch is remembered).
        if let Some((hidden, method)) = self.windows.stream_manager_hidden {
            let (label, enabled, reason) = stream_manager_hidden_command(hidden, method);
            let mut row = Row::new(
                "manager-hidden-from-stream",
                "Windows",
                label,
                Command::StreamManagerHidden(!hidden),
                enabled,
            )
            .keywords(&["chat", "window", "capture", "hidden", "private", "pin"]);
            if let Some(reason) = reason {
                row = row.context(reason);
            }
            rows.push(row);
        }
        rows.push(
            Row::new(
                "captions-reader",
                "Windows",
                "Open Captions reader",
                Command::CaptionsReader,
                true,
            )
            .keywords(&["subtitles", "window", "reader"])
            .shortcut(shortcut_accelerator("captions-window")),
        );
        // Scenes: Studio's Add scene… (plan 231 D14), then each scene.
        if !s.scenes.scenes.is_empty() {
            rows.push(
                Row::new(
                    "add-scene",
                    "Scenes",
                    "Add scene…",
                    Command::AddScene,
                    !s.scenes.read_only,
                )
                .keywords(&[
                    "new scene",
                    "scene",
                    "app",
                    "window",
                    "display",
                    "camera only",
                ])
                .context("Studio"),
            );
        }
        for scene in &s.scenes.scenes {
            rows.push(
                Row::new(
                    format!("scene-{}", scene.id),
                    "Scenes",
                    format!("Switch to {}", scene.name),
                    Command::Scene(scene.id.clone()),
                    connected,
                )
                .keywords(&["scene", "layout"])
                .context("Scene"),
            );
        }
        // Banners (P102, plan 186 S7): each banner by its verb now, then Hide
        // all banners while any shows.
        for (label, command) in self.reads.banner_rows() {
            let (id, words): (String, &[&str]) = match &command {
                Command::Banner { id, .. } => (
                    format!("banner-{id}"),
                    &["banner", "sponsor", "logo", "image", "overlay"],
                ),
                _ => (
                    "hide-all-banners".to_string(),
                    &["banners", "off", "clear", "remove"],
                ),
            };
            rows.push(Row::new(id, "Banners", label, command, connected).keywords(words));
        }
        // Sounds (P103): each pad with its Studio key, then Stop all.
        if let Some(board) = &self.board {
            for sound in &board.sounds {
                rows.push(
                    Row::new(
                        format!("sound-{}", sound.id),
                        "Sounds",
                        format!("Play sound: {}", sound.name),
                        Command::PlaySound(sound.id.clone()),
                        connected,
                    )
                    .keywords(&["sound", "soundboard", "sfx", "effect", "play"])
                    .shortcut(sound.hotkey.clone()),
                );
            }
            if !board.sounds.is_empty() {
                rows.push(
                    Row::new(
                        "stop-sounds",
                        "Sounds",
                        "Stop all sounds",
                        Command::StopAllSounds,
                        connected,
                    )
                    .keywords(&["sounds", "soundboard", "stop", "silence"]),
                );
            }
        }
        // Plan 268 C3: the countdown (the Takeover section's popover is its
        // home and sets its title, length and end).
        rows.push(
            Row::new(
                "countdown-start",
                "Takeover",
                "Start countdown",
                Command::StartCountdown,
                connected,
            )
            .keywords(&["countdown", "starting soon", "timer", "intro", "takeover"]),
        );
        rows.push(
            Row::new(
                "countdown-stop",
                "Takeover",
                "Stop countdown",
                Command::StopCountdown,
                connected,
            )
            .keywords(&["countdown", "starting soon", "timer", "stop"]),
        );
        // Avatar and Sidekick: every tab one jump away (plans 239, 150).
        for (index, (id, label)) in AVATAR_TABS.into_iter().enumerate() {
            rows.push(
                Row::new(
                    format!("avatar-{id}"),
                    "Avatar",
                    label,
                    Command::AvatarTab(index),
                    true,
                )
                .value(format!("Open Avatar → {label}"))
                .keywords(avatar_keywords(id))
                .context("Avatar"),
            );
        }
        for (index, (id, label)) in SIDEKICK_TABS.into_iter().enumerate() {
            rows.push(
                Row::new(
                    format!("sidekick-{id}"),
                    "Sidekick",
                    label,
                    Command::SidekickTab(index),
                    true,
                )
                .value(format!("Open Sidekick → {label}"))
                .keywords(sidekick_keywords(id))
                .context("Sidekick"),
            );
        }
        // Settings: every tab one jump away, then Run setup again….
        for tab in videorc_app_core::settings_page::TABS {
            let words: &[&str] = match tab {
                SettingsTab::General => &["theme", "startup", "animate", "preferences"],
                SettingsTab::Permissions => &[
                    "camera access",
                    "screen recording",
                    "microphone access",
                    "system access",
                ],
                SettingsTab::Shortcuts => &["keyboard", "keys", "hotkeys", "bindings"],
                SettingsTab::Remote => &[
                    "phone",
                    "stream deck",
                    "pair",
                    "control",
                    "agents",
                    "ai",
                    "mcp",
                ],
                SettingsTab::About => &["version", "update", "release notes", "support bundle"],
                // Plan 285: hidden, so never in `TABS`.
                SettingsTab::Ai => &[],
            };
            rows.push(
                Row::new(
                    format!("settings-{}", tab.id()),
                    "Settings",
                    tab.label(),
                    Command::Settings(tab),
                    true,
                )
                .value(format!("Open Settings → {}", tab.label()))
                .keywords(words)
                .context("Settings")
                .shortcut(if tab == SettingsTab::Shortcuts {
                    shortcut_accelerator("shortcuts-page")
                } else {
                    None
                }),
            );
        }
        // Plan 209 S7: Settings → Remote at Agents, with the dialog open.
        rows.push(
            Row::new(
                "connect-agent",
                "Settings",
                agents_copy::CONNECT_COMMAND,
                Command::ConnectAgent,
                true,
            )
            .keywords(&[
                "agent", "ai", "mcp", "claude", "cursor", "codex", "vs code", "connect",
            ])
            .context("Settings → Remote"),
        );
        // `firstRunReplayLocked`: setup waits for a recording or livestream,
        // never the Clips ring.
        if !s.session.is_session_active() {
            rows.push(
                Row::new(
                    "setup",
                    "Settings",
                    "Run setup again…",
                    Command::Setup,
                    connected,
                )
                .keywords(&["first-run", "welcome", "onboarding", "permissions", "setup"])
                .context("Settings"),
            );
        }
        // Appearance: the look in use wears the check (plan 174 A-9).
        let theme = ThemeChoice::parse(s.settings.theme.as_deref());
        for (choice, label, value) in [
            (ThemeChoice::Light, "Light", "Light theme"),
            (ThemeChoice::Dark, "Dark", "Dark theme"),
            (ThemeChoice::System, "System", "System theme"),
        ] {
            let words: &[&str] = if choice == ThemeChoice::System {
                &["theme", "appearance", "mode", "automatic"]
            } else {
                &["theme", "appearance", "mode"]
            };
            rows.push(
                Row::new(
                    format!("theme-{}", choice.as_str()),
                    "Appearance",
                    label,
                    Command::Theme(choice),
                    s.settings.hydrated,
                )
                .value(value)
                .keywords(words)
                .checked(RowCheck::Radio(theme == choice)),
            );
        }
        rows.push(
            Row::new(
                "chat",
                "Appearance",
                "Chat in Studio",
                Command::Chat,
                s.settings.hydrated,
            )
            .keywords(&["chat", "comments", "messages", "studio"])
            .checked(RowCheck::Toggle(studio_chat_on(&s))),
        );
        rows
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value();
        let all = self.catalogue();
        let selected_id = self.rows.get(self.selected).map(|r| r.id.clone());
        let indices = videorc_app_core::command_score::filter_sorted(
            all.iter().map(|r| {
                (
                    r.value.as_str(),
                    r.keywords.iter().map(String::as_str).collect(),
                )
            }),
            query.as_ref(),
        );
        // cmdk keeps a group's rows under its one heading: the groups in the
        // order of their best match, each group's rows in theirs.
        let mut groups: Vec<&'static str> = Vec::new();
        for &index in &indices {
            if !groups.contains(&all[index].group) {
                groups.push(all[index].group);
            }
        }
        self.rows = groups
            .iter()
            .flat_map(|group| {
                indices
                    .iter()
                    .filter(|&&index| all[index].group == *group)
                    .map(|&index| all[index].clone())
                    .collect::<Vec<_>>()
            })
            .collect();
        self.selected = selected_id
            .and_then(|id| self.rows.iter().position(|r| r.id == id))
            .unwrap_or(0)
            .min(self.rows.len().saturating_sub(1));
        cx.notify();
    }
    fn run_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(self.selected).cloned() else {
            return;
        };
        if !self
            .catalogue()
            .iter()
            .any(|r| r.id == row.id && r.enabled && r.command == row.command)
        {
            return;
        }
        self.handle.close(window, cx);
        let studio = self.studio.clone();
        let command = row.command;
        match command {
            Command::Page(_)
            | Command::Settings(_)
            | Command::Setup
            | Command::Preview
            | Command::StreamManager
            | Command::Notes
            | Command::CaptionsReader
            | Command::AddScene
            | Command::SceneBackground
            | Command::EditScene
            | Command::DestinationsView(_)
            | Command::ConnectAgent
            | Command::AvatarTab(_)
            | Command::SidekickTab(_)
            | Command::Notifications => cx.emit(command),
            Command::GoLive | Command::HideScreen => {
                let action = if command == Command::GoLive {
                    "stream-toggle"
                } else {
                    "screen-hide-toggle"
                };
                StudioActions {
                    studio,
                    runtime: self.runtime.clone(),
                }
                .run(action);
            }
            Command::RingLight(on) => crate::ring_light::set_on(on, cx),
            Command::CutToCamera { id, close_up } => {
                if let Some(cameras) = crate::cameras::controller(cx) {
                    cameras.read(cx).cut(&id, close_up);
                }
            }
            Command::CheckCameraSync => {
                cx.emit(Command::Page(PageId::Sources));
                crate::cameras::sync::request_check(cx);
            }
            Command::BlindSpots(on) => crate::blind_spots::set_on(on, cx),
            Command::BlindSpotsPeek => crate::blind_spots::peek(cx),
            Command::FocusZoom(on) => crate::focus_zoom::set_on(on, cx),
            Command::FocusZoomSettings => {
                cx.emit(Command::Page(PageId::Studio));
                crate::focus_zoom::request_settings(cx);
            }
            Command::Point(on) => crate::point::set_enabled(on, cx),
            Command::PointHere => crate::point::point_here(cx),
            Command::PointSettings => {
                cx.emit(Command::Page(PageId::Studio));
                crate::point::request_settings(cx);
            }
            Command::BlindSpotsSettings => {
                cx.emit(Command::Page(PageId::Studio));
                crate::blind_spots::request_settings(cx);
            }
            Command::RingLightSettings => {
                cx.emit(Command::Page(PageId::Studio));
                crate::ring_light::request_settings(cx);
            }
            // P100: the open window's own switch, or the remembered one.
            Command::StreamManagerHidden(hidden) => {
                crate::screens::stream_manager::window::set_hidden_from_stream(hidden, cx);
            }
            _ => {
                if command == Command::Stop {
                    cx.emit(Command::Page(PageId::Studio));
                }
                let dialogs = self.dialogs.clone();
                if command == Command::Record {
                    // A refusal reads once: in the dialog when it is bound,
                    // else in the Studio's card and toast.
                    let shown = self.record_refusal_shown();
                    cx.spawn(async move |_, cx| {
                        let outcome = start_recording_shown(&studio, shown).await;
                        if let videorc_app_core::StartOutcome::Refused { message } = outcome
                            && let Some(dialogs) = dialogs
                        {
                            dialogs.update(cx, |dialogs, cx| {
                                dialogs.queue_start_blocked(message, cx);
                            });
                        }
                    })
                    .detach();
                    return;
                }
                self.runtime.spawn(async move {
                    match command {
                        Command::Stop => {
                            studio.request_stop(StopOrigin::Palette).await;
                        }
                        Command::Microphone => {
                            studio
                                .set_microphone_muted(
                                    videorc_app_core::studio::MicrophoneMode::Toggle,
                                )
                                .await;
                        }
                        Command::Clip(seconds) => {
                            studio.mark_clip(Some(seconds)).await;
                        }
                        Command::Scene(id) => {
                            studio.apply_saved_scene_by_id(&id).await;
                        }
                        Command::Theme(theme) => {
                            let _ = studio
                                .write_settings(vec![families::write_theme(theme.as_str())])
                                .await;
                        }
                        Command::Chat => {
                            let value = studio_chat_on(&studio.snapshot());
                            let _ = studio
                                .update_studio_settings(|settings| {
                                    settings.set("studioChat", serde_json::json!(!value))
                                })
                                .await;
                        }
                        Command::PlaySound(id) => {
                            let _ = studio
                                .backend()
                                .sounds_request("sounds.play", json!({ "id": id }))
                                .await;
                        }
                        Command::StopAllSounds => {
                            let _ = studio
                                .backend()
                                .sounds_request("sounds.stop", json!({}))
                                .await;
                        }
                        Command::StartCountdown => {
                            let then = studio.scenes().on_stream_id.unwrap_or_else(|| {
                                videorc_app_core::studio::countdown::STAY_VALUE.to_string()
                            });
                            let params = videorc_app_core::studio::countdown::start_params(
                                videorc_app_core::studio::countdown::DEFAULT_TITLE,
                                videorc_app_core::studio::countdown::DEFAULT_LENGTH_MS,
                                videorc_app_core::studio::countdown::STILL_VALUE,
                                &then,
                            );
                            let started = studio.backend().request("countdown.start", params).await;
                            if started.is_err_and(|error| {
                                error.code == fixed_picture::TAKEOVER_REFUSED_CODE
                            }) {
                                studio.post_notice(vec![fixed_picture::takeover_notice()]);
                            }
                        }
                        Command::StopCountdown => {
                            let _ = studio.backend().request("countdown.stop", json!({})).await;
                        }
                        // `camera.setOn(on, { toastFailure: true })`: the
                        // Output page follows `virtualCamera.changed`.
                        Command::VideorcCamera(on) => {
                            let set = studio
                                .backend()
                                .request("virtualCamera.set", json!({ "on": on }))
                                .await;
                            if let Err(error) = set {
                                let context = UserErrorContext {
                                    action: if on { "turn on" } else { "turn off" },
                                    object: "Videorc Camera",
                                };
                                if let Some(command) = toast_user_error(
                                    Failure::Rpc(&error),
                                    context,
                                    CAMERA_SWITCH_TOAST_ID,
                                ) {
                                    studio.post_press_answers(vec![command]);
                                }
                            }
                        }
                        // P089 + P090: `background.choose(next)` on the
                        // selected camera's background now.
                        Command::CameraBackground(choice) => {
                            let snapshot = studio.snapshot();
                            let current = camera_background_view::background_for(
                                snapshot.settings.studio.get("cameraBackgrounds"),
                                snapshot.settings.capture.sources.camera_id.as_deref(),
                                snapshot.settings.capture.camera_name.as_deref(),
                                &snapshot.sources.devices.devices,
                            );
                            let next =
                                camera_background_view::background_for_choice(&current, &choice);
                            studio.apply_camera_background(&next).await;
                        }
                        // P094: a failed stop is `toastUserError(error,
                        // { action: 'stop', object: 'the agents' })`.
                        Command::StopAgents => {
                            if let Err(error) = studio.backend().agents_stop().await {
                                let context = UserErrorContext {
                                    action: "stop",
                                    object: "the agents",
                                };
                                if let Some(command) =
                                    backend_error_toast(&error, studio.is_connected(), context)
                                {
                                    studio.post_press_answers(vec![command]);
                                }
                            }
                        }
                        // P102: the picture is the confirmation; a refusal
                        // is the Studio's toast.
                        Command::Banner { id, show } => {
                            if show {
                                studio.show_banner(&id).await;
                            } else {
                                studio.hide_banner(&id).await;
                            }
                        }
                        Command::HideAllBanners => {
                            studio.hide_all_banners().await;
                        }
                        _ => {}
                    }
                });
            }
        }
        cx.notify();
    }
}
impl CommandPalette {
    /// The list child that holds row `row`: each group adds its heading, and
    /// every group after the first a separator, before its rows.
    fn child_index(&self, row: usize) -> usize {
        let mut index = 0;
        let mut group = None;
        for (at, entry) in self.rows.iter().enumerate() {
            if group != Some(entry.group) {
                index += if group.is_some() { 2 } else { 1 };
                group = Some(entry.group);
            }
            if at == row {
                return index;
            }
            index += 1;
        }
        index
    }
}
impl Render for CommandPalette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = current(window, cx).theme();
        let mut list = CommandList::new("command-results", &self.scroll);
        // The search field keeps the focus (typing, the caret) while the
        // selected row is what a screen reader reads: each row is an option
        // node, and the selected one is the field's active descendant
        // (cmdk's `aria-activedescendant` on its input), so arrowing through
        // the results reads each row (the Linux Orca run, 2026-12-05).
        let search_focus = self.input.read(cx).focus_handle(cx);
        if self.rows.is_empty() {
            list = list.child(CommandEmpty::new("No results found."));
        }
        let mut group = None;
        for (index, row) in self.rows.iter().enumerate() {
            if group != Some(row.group) {
                // `CommandSeparator` between groups (`my-1 h-px`), with each
                // group's own 6 px pad around it.
                if group.is_some() {
                    list = list.child(div().flex_none().py(px(6.)).child(CommandSeparator::new()));
                }
                list = list.child(CommandGroup::new(row.group));
                group = Some(row.group);
            }
            let selected = index == self.selected;
            let mut item = CommandItem::new(SharedString::from(row.id.clone()), row.label.clone())
                .selected(selected)
                .disabled(!row.enabled);
            if let Some(glyph) = row.icon {
                item = item.icon(glyph);
            }
            if let Some(context) = row.context {
                // A disabled row's context is why it is off ("This system
                // cannot hide a window from screen capture."): cmdk reads it
                // with the row, and gpui names no node from child text (P100).
                if !row.enabled {
                    item = item.accessibility_description(context);
                }
                item = item.child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .text_color(hsla(t.muted_foreground))
                        .child(context),
                );
            }
            if let Some(accelerator) = &row.shortcut {
                // `CommandShortcut`: at the end, the key's chip.
                item = item.child(
                    div()
                        .ml_auto()
                        .flex_none()
                        .child(ShortcutKeys::accelerator(accelerator.clone())),
                );
            } else if row.checked.is_some_and(RowCheck::on) {
                item = item.child(div().ml_auto().flex_none().child(icon(
                    IconName::Check,
                    16.,
                    hsla(t.foreground),
                )));
            }
            let item = item.on_click(cx.listener(move |this, _, window, cx| {
                this.selected = index;
                this.run_selected(window, cx);
            }));
            list = list.child(result_option(
                index,
                SharedString::from(row.label.clone()),
                selected,
                (!row.enabled).then_some(row.context),
                row.checked,
                &search_focus,
                item,
            ));
        }
        let footer = self
            .rows
            .get(self.selected)
            .map(|r| r.value.clone())
            .unwrap_or_default();
        command_dialog("command-palette", &self.handle).child(
            div()
                .key_context("CommandPalette")
                .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if this.input.update(cx, |input, cx| {
                        input.marked_text_range(window, cx).is_some()
                    }) {
                        return;
                    }
                    let delta = match event.keystroke.key.as_str() {
                        "up" => -1isize,
                        "down" => 1,
                        _ => return,
                    };
                    if event.keystroke.modifiers.control
                        || event.keystroke.modifiers.platform
                        || event.keystroke.modifiers.alt
                    {
                        return;
                    }
                    if !this.rows.is_empty() {
                        for _ in 0..this.rows.len() {
                            this.selected = (this.selected as isize + delta)
                                .rem_euclid(this.rows.len() as isize)
                                as usize;
                            if this.rows[this.selected].enabled {
                                break;
                            }
                        }
                        let child = this.child_index(this.selected);
                        this.scroll.scroll_to_item(child);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }))
                .child(CommandInput::new(&self.input))
                .child(list)
                // `CommandFooter`: the selected action, then the key that
                // runs it.
                .child(
                    CommandFooter::new()
                        .child(div().min_w(px(0.)).truncate().child(
                            videorc_kit::label::static_text_with_id(
                                "command-palette-footer",
                                footer,
                            ),
                        ))
                        .child(div().flex_none().child(ShortcutKeys::keystrokes("enter"))),
                ),
        )
    }
}
/// One result as an option node around its row: named by the row's label,
/// selected with it, and the search field's active descendant while it is
/// the selected one, so a screen reader reads it as the arrows reach it.
/// A row that is off is an option that is off, with why as its description
/// (cmdk's `aria-disabled` item reads its context with it, P100): the option
/// is what a screen reader reads, not the row inside it. `off`: `None` a
/// working row, `Some(None)` off with no reason, `Some(Some(reason))` off
/// with its reason. `checked`: `Some` on a row that can wear the check,
/// read as checked or not; `None` on every other row.
/// A row that wears the check is a menu item radio (the theme) or check box
/// (Chat in Studio) with its toggled state and no selected one, as the
/// dropdown menus' check rows are: every platform reads that state there. On
/// an option it was lost: Windows (accesskit_windows 0.34
/// `is_toggle_pattern_supported`) drops the Toggle pattern of a node that
/// has the SelectionItem one, which an option with a selected state has, and
/// macOS reads an option as static text. The highlight still reads, as the
/// active descendant whatever the role.
/// The box adds no layout: it is the row's full width and never shrinks.
pub(crate) fn result_option(
    index: usize,
    label: SharedString,
    selected: bool,
    off: Option<Option<&'static str>>,
    checked: Option<RowCheck>,
    search_focus: &gpui::FocusHandle,
    row: impl IntoElement,
) -> impl IntoElement {
    let role = match checked {
        None => gpui::Role::ListBoxOption,
        Some(RowCheck::Radio(_)) => gpui::Role::MenuItemRadio,
        Some(RowCheck::Toggle(_)) => gpui::Role::MenuItemCheckBox,
    };
    div()
        .id(("command-option", index))
        .role(role)
        .aria_label(label)
        .when_some(checked, |option, check| {
            option.aria_toggled(if check.on() {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
        })
        .when(checked.is_none(), |option| option.aria_selected(selected))
        .when_some(off.flatten(), |option, reason| {
            option.aria_description(reason)
        })
        .when(selected, |option| {
            option.aria_active_descendant_of(search_focus)
        })
        .w_full()
        .flex_none()
        .child(row)
        .a11y_disabled(off.is_some())
}

/// `studioChatOn`: Chat in Studio unless it was turned off.
fn studio_chat_on(snapshot: &videorc_app_core::studio::StudioSnapshot) -> bool {
    snapshot
        .settings
        .studio
        .doc()
        .get("studioChat")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true)
}
/// `AVATAR_KEYWORDS`.
fn avatar_keywords(id: &str) -> &'static [&'static str] {
    match id {
        "profile" => &[
            "persona",
            "name",
            "personality",
            "look",
            "my avatars",
            "library",
            "buddy",
            "pet",
        ],
        "greetings" => &["welcome", "follow", "sub", "raid", "lines"],
        _ => &[],
    }
}
/// `BUDDY_KEYWORDS`.
fn sidekick_keywords(id: &str) -> &'static [&'static str] {
    match id {
        "live" => &["overview", "sidekick live", "status", "listen", "cloud ai"],
        "chat" => &["posting", "suggest", "bubble", "moderation"],
        "community" => &["regulars", "viewers", "people", "link", "forget"],
        "voice" => &["commands", "speak", "listen"],
        "reports" => &["summary", "stream report"],
        "clean-cut" => &["edit", "export", "cut", "recording"],
        _ => &[],
    }
}
/// `PAGE_KEYWORDS`: what people type for a page that is not its name.
fn page_keywords(page: PageId) -> &'static [&'static str] {
    match page {
        PageId::Studio => &["record", "go live", "stage", "transport"],
        PageId::Avatar => &[
            "character",
            "mascot",
            "pet",
            "alive",
            "bubble",
            "greetings",
            "sidekick",
        ],
        PageId::Ai => &[
            "assistant",
            "ai",
            "chat",
            "moderation",
            "voice",
            "reports",
            "clean cut",
        ],
        PageId::Guests => &["guest", "invite", "room", "talk show", "co-host", "link"],
        PageId::Sources => &[
            "camera",
            "microphone",
            "screen",
            "window",
            "devices",
            "audio",
            "mixer",
        ],
        PageId::Layouts => &[
            "layout",
            "layouts",
            "composition",
            "background",
            "takeover",
            "presets",
            "edit scene",
            "scene editor",
        ],
        PageId::Assets => &[
            "assets",
            "backgrounds",
            "overlays",
            "pictures",
            "takeovers",
            "banners",
        ],
        PageId::Sounds => &[
            "assets",
            "soundboard",
            "sound effects",
            "sfx",
            "import sounds",
        ],
        PageId::Live => &[
            "livestream",
            "stream key",
            "youtube",
            "twitch",
            "kick",
            "schedule",
            "go live",
            "channels",
        ],
        PageId::Captions => &["subtitles", "transcription"],
        PageId::Recording => &[
            "recording",
            "quality",
            "resolution",
            "folder",
            "file",
            "storage",
        ],
        PageId::Library => &["recordings", "clips", "markers", "history"],
        PageId::Settings => &[
            "preferences",
            "keyboard",
            "shortcuts",
            "permissions",
            "updates",
            "about",
        ],
        PageId::Diagnostics => &[
            "diagnostics",
            "support bundle",
            "logs",
            "problem",
            "bug",
            "report",
            "checks",
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real palette, open, over a Studio whose backend never starts.
    /// The runtime must outlive the window.
    fn open_palette(
        cx: &mut gpui::TestAppContext,
    ) -> (
        tokio::runtime::Runtime,
        Entity<CommandPalette>,
        &mut gpui::VisualTestContext,
    ) {
        use videorc_app_core::{BackendState, ClientConfig, StudioConfig};
        cx.update(videorc_kit::init);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let studio = {
            let _entered = runtime.enter();
            let (_, backend) = tokio::sync::watch::channel(BackendState::Starting {
                generation: 0,
                attempt: None,
            });
            let (client, _) = BackendClient::start(backend, ClientConfig::default());
            Arc::new(Studio::new(Arc::new(client), StudioConfig::default()))
        };
        let handle = runtime.handle().clone();
        let (palette, window) =
            cx.add_window_view(|window, cx| CommandPalette::new(studio, handle, window, cx));
        window.update(|window, _| window.activate_a11y_in_process());
        palette.update_in(window, |palette, window, cx| palette.toggle(window, cx));
        window.run_until_parked();
        (runtime, palette, window)
    }

    #[test]
    fn each_ready_camera_has_a_cut_with_its_own_key() {
        let cut = |id: &str, key: Option<&str>| crate::cameras::PaletteCut {
            id: id.into(),
            close_up: false,
            name: format!("{id} camera"),
            key: key.map(Into::into),
        };
        assert!(camera_cut_rows(Vec::new(), true).is_empty());
        let rows = camera_cut_rows(vec![cut("Desk", None), cut("Wide", Some("F13"))], true);
        let labels: Vec<_> = rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(labels, ["Cut to Desk camera", "Cut to Wide camera"]);
        let to_wide = |close_up| Command::CutToCamera {
            id: "Wide".into(),
            close_up,
        };
        assert_eq!(rows[1].command, to_wide(false));
        // The camera's close-up is a row of its own.
        let close = crate::cameras::PaletteCut {
            close_up: true,
            ..cut("Wide", None)
        };
        let both = camera_cut_rows(vec![cut("Wide", None), close], true);
        assert_eq!(both[1].command, to_wide(true));
        assert_ne!(both[0].id, both[1].id);
        assert_eq!(rows[0].shortcut, None);
        assert!(rows[1].shortcut.is_some());
    }

    #[test]
    fn the_sync_check_is_listed_only_with_cameras_to_line_up() {
        assert!(camera_sync_row(None).is_none());
        let row = camera_sync_row(Some(false)).unwrap();
        assert_eq!(row.label, "Check camera sync…");
        assert_eq!(row.command, Command::CheckCameraSync);
    }

    /// The settings as hydrated: `videorc.theme` (`None` the default) and
    /// Chat in Studio. The palette reads them again, as a Studio change makes
    /// it do while it is open.
    fn set_appearance(
        palette: &Entity<CommandPalette>,
        theme: Option<&str>,
        chat: bool,
        window: &mut gpui::VisualTestContext,
    ) {
        palette.update(window, |palette, cx| {
            let mut snapshot = palette.studio.snapshot();
            snapshot.settings.hydrated = true;
            snapshot.settings.theme = theme.map(str::to_string);
            snapshot.settings.studio.set("studioChat", json!(chat));
            palette.snapshot = Some(snapshot);
            palette.refresh(cx);
        });
        window.run_until_parked();
    }

    /// One result row's node as the platform adapters get it (the
    /// AccessKit node, before any adapter maps it).
    #[derive(Debug)]
    struct ResultNode {
        label: String,
        role: String,
        toggled: Option<String>,
        selected: Option<bool>,
    }

    const RESULT_ROLES: [&str; 3] = ["ListBoxOption", "MenuItemRadio", "MenuItemCheckBox"];

    fn a11y_dump(window: &mut gpui::VisualTestContext) -> Value {
        window.run_until_parked();
        let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
        serde_json::from_str(&dump).unwrap()
    }

    fn result_node(aria: &Value) -> ResultNode {
        ResultNode {
            label: aria["label"].as_str().unwrap_or_default().to_string(),
            role: aria["role"].as_str().unwrap_or_default().to_string(),
            toggled: aria["toggled"].as_str().map(str::to_string),
            selected: aria["selected"].as_bool(),
        }
    }

    fn result_nodes(window: &mut gpui::VisualTestContext) -> Vec<ResultNode> {
        let dump = a11y_dump(window);
        dump["nodes"]
            .as_object()
            .unwrap()
            .values()
            .map(|node| result_node(&node["aria"]))
            .filter(|node| RESULT_ROLES.contains(&node.role.as_str()))
            .collect()
    }

    fn node<'a>(nodes: &'a [ResultNode], label: &str) -> &'a ResultNode {
        let found: Vec<_> = nodes.iter().filter(|node| node.label == label).collect();
        assert_eq!(found.len(), 1, "one {label:?} result in {nodes:?}");
        found[0]
    }

    /// What Narrator and NVDA read as checked, by accesskit_windows 0.34.0's
    /// rules (`node.rs`): the Toggle pattern only when the node has a toggled
    /// state and no SelectionItem pattern (`is_toggle_pattern_supported`);
    /// SelectionItem is there for a radio or menu item radio with a toggled
    /// state, and for an option (list item, tab, tree item) with a selected
    /// one (`is_selection_item_pattern_supported`); on a radio it reads the
    /// toggled state, on the others the selected one (`is_selected`). `None`:
    /// no pattern carries the check. W194 round 2: an option with both
    /// states read nothing.
    fn uia_checked(node: &ResultNode) -> Option<bool> {
        let toggled = node.toggled.as_deref().map(|toggled| toggled == "True");
        let radio = matches!(node.role.as_str(), "RadioButton" | "MenuItemRadio");
        let selection_item = if radio {
            toggled.is_some()
        } else {
            matches!(
                node.role.as_str(),
                "ListBoxOption" | "ListItem" | "MenuListOption" | "Tab" | "TreeItem"
            ) && node.selected.is_some()
        };
        if toggled.is_some() && !selection_item {
            return toggled;
        }
        if radio { toggled } else { None }
    }

    /// A check row: a menu item radio or check box (macOS AXMenuItem, AT-SPI
    /// radio or check menu item, UIA SelectionItem or Toggle from its toggled
    /// state) with no selected state, read checked as `on` everywhere.
    fn assert_check_row(nodes: &[ResultNode], label: &str, role: &str, on: bool) {
        let row = node(nodes, label);
        assert_eq!(row.role, role, "{row:?}");
        let toggled = if on { "True" } else { "False" };
        assert_eq!(row.toggled.as_deref(), Some(toggled), "{row:?}");
        assert_eq!(
            row.selected, None,
            "a check row has no selected state: {row:?}"
        );
        assert_eq!(uia_checked(row), Some(on), "Windows reads it: {row:?}");
    }

    fn assert_appearance(nodes: &[ResultNode], theme: &str, chat: bool) {
        for label in ["Light", "Dark", "System"] {
            assert_check_row(nodes, label, "MenuItemRadio", label == theme);
        }
        assert_check_row(nodes, "Chat in Studio", "MenuItemCheckBox", chat);
    }

    /// Plan 265 follow-up: ⌘K's refused Record reads once. With the main
    /// window's dialogs bound it is the start-blocked dialog only; before
    /// that the Studio's "Couldn't start" card and toast are where it shows.
    #[gpui::test]
    fn a_refused_record_reads_in_the_dialog_once_one_is_bound(cx: &mut gpui::TestAppContext) {
        let (_runtime, palette, window) = open_palette(cx);
        let shown = |window: &mut gpui::VisualTestContext| {
            window.update(|_, cx| palette.read(cx).record_refusal_shown())
        };
        assert_eq!(shown(window), RefusalShown::CardAndToast, "no host yet");
        let dialogs = window.update(|_, cx| {
            let (studio, runtime) = {
                let palette = palette.read(cx);
                (palette.studio.clone(), palette.runtime.clone())
            };
            let controls = crate::app::bridge::mirror(
                cx,
                studio.watch(),
                crate::screens::studio::transport::SessionControls::of,
            );
            cx.new(|cx| crate::screens::dialogs::DialogsHost::new(studio, runtime, controls, cx))
        });
        palette.update(window, |palette, _| palette.bind_dialogs(dialogs));
        assert_eq!(shown(window), RefusalShown::InDialog, "the host is bound");
    }

    /// Gap L1: the Preview row opens the Preview window on every platform
    /// (Windows has one since plan 260 S2.3b), never a dead row.
    #[gpui::test]
    fn the_preview_row_is_enabled_on_every_platform(cx: &mut gpui::TestAppContext) {
        let (_runtime, palette, window) = open_palette(cx);
        let row = window.update(|_, cx| {
            palette
                .read(cx)
                .catalogue()
                .into_iter()
                .find(|row| row.id == "preview")
                .map(|row| (row.enabled, row.command == Command::Preview))
        });
        assert_eq!(row, Some((true, true)));
    }

    /// W194: the check glyph on the theme in use and on Chat in Studio is
    /// what a screen reader reads too, on every platform, and follows the
    /// settings; every other row stays an option with no checked state.
    #[gpui::test]
    fn the_appearance_rows_read_checked_as_their_check_shows(cx: &mut gpui::TestAppContext) {
        let (_runtime, palette, window) = open_palette(cx);
        set_appearance(&palette, Some("system"), true, window);
        let nodes = result_nodes(window);
        assert_appearance(&nodes, "System", true);
        let check_rows = ["Light", "Dark", "System", "Chat in Studio"];
        let others: Vec<_> = nodes
            .iter()
            .filter(|node| !check_rows.contains(&node.label.as_str()))
            .collect();
        assert!(!others.is_empty(), "{nodes:?}");
        for other in &others {
            assert_eq!(other.role, "ListBoxOption", "{other:?}");
            assert_eq!(other.toggled, None, "no other row reads checked: {other:?}");
            assert!(other.selected.is_some(), "an option says if it is selected");
        }

        set_appearance(&palette, Some("light"), false, window);
        assert_appearance(&result_nodes(window), "Light", false);

        // Nothing stored is Dark (`ThemeChoice::parse`).
        set_appearance(&palette, None, true, window);
        assert_appearance(&result_nodes(window), "Dark", true);
    }

    /// The highlight still reads on a check row: arrowing onto a theme row
    /// makes it the search field's active descendant, as an option is.
    #[gpui::test]
    fn the_highlighted_check_row_is_the_search_fields_active_descendant(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_runtime, palette, window) = open_palette(cx);
        set_appearance(&palette, Some("system"), true, window);
        window.update(|window, cx| {
            let focus = palette.read(cx).input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        });
        let active = |window: &mut gpui::VisualTestContext| {
            let dump = a11y_dump(window);
            let id = dump["active_descendant_focus"]
                .as_str()
                .unwrap()
                .to_string();
            result_node(&dump["nodes"][&id]["aria"])
        };
        let first = active(window);
        assert_eq!(first.role, "ListBoxOption", "{first:?}");
        assert_eq!(first.selected, Some(true), "{first:?}");
        for (label, role) in [
            ("Light", "MenuItemRadio"),
            ("Chat in Studio", "MenuItemCheckBox"),
        ] {
            palette.update(window, |palette, cx| {
                palette.selected = palette.rows.iter().position(|r| r.label == label).unwrap();
                cx.notify();
            });
            let row = active(window);
            assert_eq!(
                (row.label.as_str(), row.role.as_str()),
                (label, role),
                "{row:?}"
            );
        }
    }

    fn banner(id: &str, name: &str, shown: bool) -> PaletteBanner {
        PaletteBanner {
            id: id.into(),
            name: name.into(),
            shown,
        }
    }

    #[test]
    fn banners_read_from_the_list_or_its_wrapper() {
        let list = json!([
            {"id": "b1", "name": "Sponsor", "shown": true},
            {"id": "b2", "name": "Logo", "shown": false},
        ]);
        let want = vec![banner("b1", "Sponsor", true), banner("b2", "Logo", false)];
        assert_eq!(parse_banners(list.clone()), want);
        assert_eq!(parse_banners(json!({ "banners": list })), want);
        assert!(parse_banners(json!({"nope": true})).is_empty());
    }

    #[test]
    fn each_banner_says_its_verb_now_and_hide_all_only_while_one_shows() {
        // P102 (`command-palette.tsx:660-686`).
        let rows = banner_commands(&[banner("b1", "Sponsor", true), banner("b2", "Logo", false)]);
        assert_eq!(
            rows,
            vec![
                (
                    "Hide banner: Sponsor".to_string(),
                    Command::Banner {
                        id: "b1".into(),
                        show: false
                    }
                ),
                (
                    "Show banner: Logo".to_string(),
                    Command::Banner {
                        id: "b2".into(),
                        show: true
                    }
                ),
                ("Hide all banners".to_string(), Command::HideAllBanners),
            ]
        );
        let none_shown = banner_commands(&[banner("b2", "Logo", false)]);
        assert_eq!(none_shown.len(), 1);
        assert!(banner_commands(&[]).is_empty(), "no banners, no group");
    }

    #[test]
    fn the_camera_background_rows_need_a_camera_and_follow_the_state() {
        let off = json!({"mode": "off", "blurPct": 70});
        let blur = json!({"mode": "blur", "blurPct": 70});
        let unkeyed = json!({"cameraChromaKeyEnabled": false});
        let green_on = json!({"cameraChromaKeyEnabled": true, "cameraChromaKeyColor": "#00FF00"});
        let blue_on = json!({"cameraChromaKeyEnabled": true, "cameraChromaKeyColor": "#0000ff"});
        // No camera: neither row (`cameraPicked`).
        assert!(camera_background_commands(false, &off, &unkeyed, None).is_empty());
        // P089 + P090 on macOS with a camera.
        assert_eq!(
            camera_background_commands(true, &off, &unkeyed, None),
            vec![
                (
                    CAMERA_BACKGROUND_ROW,
                    "Blur background".to_string(),
                    ChoiceId::StrongBlur
                ),
                (
                    GREEN_SCREEN_ROW,
                    "Turn on green screen".to_string(),
                    ChoiceId::Green
                ),
            ]
        );
        // An effect on: the command turns it off.
        assert_eq!(
            camera_background_commands(true, &blur, &unkeyed, None)[0],
            (
                CAMERA_BACKGROUND_ROW,
                "Turn off background effect".to_string(),
                ChoiceId::Off
            )
        );
        // A keyed screen turns off, in its own colour.
        assert_eq!(
            camera_background_commands(true, &off, &green_on, None)[1],
            (
                GREEN_SCREEN_ROW,
                "Turn off green screen".to_string(),
                ChoiceId::Off
            )
        );
        assert_eq!(
            camera_background_commands(true, &off, &blue_on, None)[1].1,
            "Turn off blue screen"
        );
        // Where an effect can't run (Windows, Linux, an open room) the blur
        // command goes unless one is on; the green screen stays.
        let reason = Some("Background effects come to Linux in a later update.");
        let keyed_only = camera_background_commands(true, &off, &green_on, reason);
        assert_eq!(keyed_only.len(), 1);
        assert_eq!(
            keyed_only[0],
            (
                GREEN_SCREEN_ROW,
                "Turn off green screen".to_string(),
                ChoiceId::Off
            )
        );
        assert_eq!(
            camera_background_commands(true, &blur, &unkeyed, reason)[0].2,
            ChoiceId::Off,
            "turning an effect off always can"
        );
    }

    #[test]
    fn the_stream_manager_row_says_hide_or_show_and_is_off_where_it_cannot_hide() {
        // P100 (`command-palette.tsx:578-603`).
        assert_eq!(
            stream_manager_hidden_command(false, HideMethod::CaptureFilter),
            ("Hide Stream Manager from stream".to_string(), true, None)
        );
        assert_eq!(
            stream_manager_hidden_command(true, HideMethod::CaptureFilter).0,
            "Show Stream Manager on stream"
        );
        assert_eq!(
            stream_manager_hidden_command(false, HideMethod::Unsupported),
            (
                "Hide Stream Manager from stream".to_string(),
                false,
                Some("This system cannot hide a window from screen capture.")
            )
        );
    }

    #[test]
    fn a_failed_privacy_read_still_says_hide_screen() {
        assert!(screen_hidden_of(Some(&json!({"hidden": true}))));
        assert!(!screen_hidden_of(Some(&json!({"hidden": false}))));
        // Failed, or no `hidden` in the answer: shown, so "Hide screen".
        assert!(!screen_hidden_of(None));
        assert!(!screen_hidden_of(Some(&json!({}))));
        let failed = OpenReads {
            screen_hidden: Some(screen_hidden_of(None)),
            ..OpenReads::default()
        };
        assert_eq!(failed.screen_row(true), Some("Hide screen"));
    }

    #[test]
    fn rows_from_the_backend_wait_for_this_openings_own_answer() {
        // Nothing read yet (Search just opened): no Stop agents, no Banners,
        // no Hide screen while connected, so no stale row from the last time.
        let fresh = OpenReads::default();
        assert!(!fresh.agents_on());
        assert!(fresh.banner_rows().is_empty());
        assert_eq!(fresh.screen_row(true), None);
        // Offline the Hide screen row stays, off, as before.
        assert_eq!(fresh.screen_row(false), Some("Hide screen"));
        // Each row follows its own answer.
        let read = OpenReads {
            agents: Some(AgentsState::read(&json!({"enabled": true}))),
            banners: Some(vec![banner("b1", "Sponsor", true)]),
            screen_hidden: Some(true),
        };
        assert!(read.agents_on());
        assert_eq!(read.banner_rows().len(), 2);
        assert_eq!(read.screen_row(true), Some("Show screen"));
        let agents_off = OpenReads {
            agents: Some(AgentsState::read(&json!({"enabled": false}))),
            ..OpenReads::default()
        };
        assert!(!agents_off.agents_on());
    }

    #[test]
    fn every_new_command_wears_electrons_glyph() {
        assert_eq!(
            command_icon(&Command::CameraBackground(ChoiceId::Green)),
            Some(IconName::VideoCamera)
        );
        assert_eq!(command_icon(&Command::StopAgents), Some(IconName::Stop));
        assert_eq!(
            command_icon(&Command::StreamManagerHidden(true)),
            Some(IconName::EyeClosed)
        );
        assert_eq!(
            command_icon(&Command::HideAllBanners),
            Some(IconName::ImageSquare)
        );
    }

    /// Release check e24c: Mute microphone wore a speaker while the Studio's
    /// mute button had moved to the microphone. Struck to mute, plain to
    /// unmute; never a speaker.
    #[test]
    fn the_microphone_row_wears_the_microphone_not_a_speaker() {
        assert_eq!(microphone_icon(false), IconName::MicrophoneSlash);
        assert_eq!(microphone_icon(true), IconName::Microphone);
        assert_eq!(
            command_icon(&Command::Microphone),
            Some(IconName::MicrophoneSlash)
        );
    }
}
