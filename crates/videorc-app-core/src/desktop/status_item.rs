//! The menu bar item (macOS's `NSStatusItem`; Windows' notification area and
//! Linux's tray later): its icon, its accessible name and its menu, as one
//! value the app hands the OS. Framework-free and pure; the AppKit calls are
//! `apps/videorc/src/platform/macos/status_item.rs`.
//!
//! Every word is one the app already says somewhere else, so the item never
//! disagrees with the Studio:
//!
//! - The status line is the status bar's ([`StatusBarView`]): the state word,
//!   "· Rec" on air while it records too, and the clock while it pulses.
//! - The primary action is Record's place in the transport
//!   ([`TransportView`], and the talk-show room's cloud recording first, as
//!   the Studio's Record button reads it): "Start recording" (⌘K's word) at
//!   idle, the stop control's words while a session runs ("Stop recording",
//!   "End livestream", "Stopping…", "Force stop", "Cancel livestream").
//! - A disabled Start recording says why on the line under it
//!   (`record_blocked`, verbatim), and End livestream says "Your recording
//!   stops too." when it does.
//!
//! Under them, the Studio's own quick actions ([`StatusItemModel::with_actions`]):
//! Hide screen or Show screen, Mute microphone (ticked while muted), Save
//! clip and Switch scene, then the doors: Open Videorc, Open Notes, Open
//! Stream Manager and Show last recording. The order never depends on the
//! state. One rule says what shows: an entry with nothing it could be about
//! is left out (Clips off, one scene, no microphone chosen, no recording
//! yet); one that is there but can't run now is dimmed, and the line under
//! it says why. While Videorc reconnects the status line is the reason.
//!
//! While the menu is open its rows stay where they are and keep what they do
//! ([`StatusItemModel::held_open`]); what changed meanwhile shows once it is
//! closed. Only the first action follows the Studio, as [`OpenedMenu`] says.
//!
//! A click on the item only opens its menu; nothing starts a recording but
//! the Start recording entry. Stop goes through `StopOrigin::MenuBar`, which
//! asks first while on air; Quit goes through the exit guard, which asks
//! first while on air too.

use chrono::{DateTime, Utc};

use videorc_protocol::cloud_recording_run::CloudRecordingRun;
use videorc_protocol::{
    RecordingState, RecordingStatus, ReplayBufferState, ScreenPrivacy, SessionListItem,
};

use crate::library::view::{is_finalizing, may_be_start_failed, session_mode_recorded};
use crate::livestream::go_live_copy::START_RECORDING_COMMAND;
use crate::studio::audio_mixer::copy::MUTE_MICROPHONE;
use crate::studio::clips::copy::SAVE_CLIP;
use crate::studio::cloud::CloudState;
use crate::studio::inspector::StartGates;
use crate::studio::remote::microphone_muted;
use crate::studio::scene_on_stream::{screen_privacy_action_label, screen_privacy_disabled_reason};
use crate::studio::screen_views::{STOP_CLOUD_RECORDING_LABEL, STOPPING_LABEL, TalkShowOutputs};
use crate::studio::session::{StopTarget, is_active_state, session_is_live};
use crate::studio::start_blocked_copy::ENGINE_STARTING;
use crate::studio::transport::{
    ALSO_RECORDS_LABEL, GoLiveButtonState, RecordButtonState, STARTING_LABEL, StatusBarView,
    TransportView,
};
use crate::studio::{Connection, StudioSnapshot};

pub use crate::settings_page::copy::{
    MENU_BAR_ITEM as MENU_BAR_ITEM_SETTING_LABEL,
    MENU_BAR_ITEM_DESCRIPTION as MENU_BAR_ITEM_SETTING_DESCRIPTION,
};
pub use crate::studio::settings::SHOW_MENU_BAR_ITEM_KEY;

/// The app's name, as the item's accessible name starts.
pub const APP_NAME: &str = "Videorc";
/// The door to the main window ("Open {window}", `ExitGuard::show_main_window`).
pub const OPEN_VIDEORC_LABEL: &str = "Open Videorc";
/// ⌘K's "Open {window}", by the windows' own names.
pub const OPEN_NOTES_LABEL: &str = "Open Notes";
/// The comments' window; its name everywhere is Stream Manager.
pub const OPEN_STREAM_MANAGER_LABEL: &str = "Open Stream Manager";
/// The scenes' submenu, by the words of the watchdog's fix.
pub const SWITCH_SCENE_LABEL: &str = "Switch scene";
/// Show in Finder on the newest finished recording.
pub const SHOW_LAST_RECORDING_LABEL: &str = "Show last recording";
/// Why Show last recording waits: the Library's word on the row.
pub const LAST_RECORDING_SAVING: &str = crate::library::copy::SAVING_MP4;
/// Why it can't: the Library's reason for a take whose file is gone.
pub const LAST_RECORDING_MISSING: &str = crate::library::noise::MISSING_REASON;
/// Quit, as the App menu's role reads it (`MenuRole::Quit.title("Videorc")`).
pub const QUIT_VIDEORC_LABEL: &str = "Quit Videorc";
/// Why Start recording waits while Go Live's checks run: the Studio shows
/// it beside Record ("Checking…" on Go Live), the menu has no Go Live row.
pub const GO_LIVE_CHECKS_WAIT: &str = "Wait for Go Live's checks to finish.";
/// The item's words when the OS can't draw its picture: never an empty,
/// invisible item.
pub const FALLBACK_TITLE: &str = APP_NAME;
/// The same, lit (a recording or a livestream runs). Never colour alone:
/// the status line has the word.
pub const FALLBACK_LIT_TITLE: &str = "\u{25CF} Videorc";
/// The status bar's word on air ([`crate::studio::transport::session_status`]).
const ON_AIR_WORD: &str = "On air";
/// The status bar's word while a file is written.
const RECORDING_WORD: &str = "Recording";
/// The status bar's word at rest.
const READY_WORD: &str = "Ready";
/// The status bar's word for a session that ended in a failure; it rests
/// too, so the room's state takes its place as it takes Ready's.
const FAILED_WORD: &str = "Failed";

/// The item's picture. Colour is information: idle is the system's tint,
/// red only while Record is lit or on air, never blinking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusItemIcon {
    /// Nothing is recorded or streamed (the Clips buffer included).
    Idle,
    /// Record is lit: a local recording starts, runs or stops, or the
    /// talk-show room's cloud recording runs.
    Recording,
    /// A livestream runs (a local Go Live, or the talk-show room's legs).
    OnAir,
}

/// The item's words in place of a picture the OS could not draw.
pub fn fallback_title(icon: StatusItemIcon) -> &'static str {
    match icon {
        StatusItemIcon::Idle => FALLBACK_TITLE,
        StatusItemIcon::Recording | StatusItemIcon::OnAir => FALLBACK_LIT_TITLE,
    }
}

impl StatusItemIcon {
    /// The smoke read-back's word.
    pub fn as_str(self) -> &'static str {
        match self {
            StatusItemIcon::Idle => "idle",
            StatusItemIcon::Recording => "recording",
            StatusItemIcon::OnAir => "onAir",
        }
    }
}

/// What a menu entry does when picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusItemCommand {
    /// `Studio::start_recording`; a refusal shows the main window and its
    /// start-blocked dialog.
    Record,
    /// `Studio::request_stop_of(StopOrigin::MenuBar, …)`; a question shows
    /// the main window.
    Stop,
    /// `Studio::stop_cloud_recording_of`: the talk-show room's recording.
    StopCloudRecording,
    /// `ScreenPrivacyPress::hidden(true)`: at once, never asking.
    HideScreen,
    /// `ScreenPrivacyPress::hidden(false)`, only for a menu that opened on
    /// this very hide ([`OpenedMenu::hidden_since`]).
    ShowScreen,
    /// Mute microphone while it is live. Mute and unmute are two commands, so
    /// a click never does the opposite of the tick it was aimed at.
    MuteMicrophone,
    /// Mute microphone while it is ticked.
    UnmuteMicrophone,
    /// `Studio::mark_clip` with the shortcut's length.
    SaveClip,
    /// `Studio::apply_saved_scene_by_id` with the row's scene
    /// ([`StatusItemClick::scene`]).
    SwitchScene,
    /// `ExitGuard::show_main_window`.
    OpenVideorc,
    /// The Notes window, and only it.
    OpenNotes,
    /// The Stream Manager window, and only it.
    OpenStreamManager,
    /// The newest finished recording in the file manager.
    ShowLastRecording,
    /// `ExitGuard::request_quit`, which asks first while on air.
    Quit,
}

impl StatusItemCommand {
    pub const ALL: [StatusItemCommand; 14] = [
        StatusItemCommand::Record,
        StatusItemCommand::Stop,
        StatusItemCommand::StopCloudRecording,
        StatusItemCommand::OpenVideorc,
        StatusItemCommand::Quit,
        StatusItemCommand::HideScreen,
        StatusItemCommand::ShowScreen,
        StatusItemCommand::MuteMicrophone,
        StatusItemCommand::UnmuteMicrophone,
        StatusItemCommand::SaveClip,
        StatusItemCommand::SwitchScene,
        StatusItemCommand::OpenNotes,
        StatusItemCommand::OpenStreamManager,
        StatusItemCommand::ShowLastRecording,
    ];

    /// The smoke read-back's word.
    pub fn as_str(self) -> &'static str {
        match self {
            StatusItemCommand::Record => "record",
            StatusItemCommand::Stop => "stop",
            StatusItemCommand::StopCloudRecording => "stopCloudRecording",
            StatusItemCommand::OpenVideorc => "openVideorc",
            StatusItemCommand::Quit => "quit",
            StatusItemCommand::HideScreen => "hideScreen",
            StatusItemCommand::ShowScreen => "showScreen",
            StatusItemCommand::MuteMicrophone => "muteMicrophone",
            StatusItemCommand::UnmuteMicrophone => "unmuteMicrophone",
            StatusItemCommand::SaveClip => "saveClip",
            StatusItemCommand::SwitchScene => "switchScene",
            StatusItemCommand::OpenNotes => "openNotes",
            StatusItemCommand::OpenStreamManager => "openStreamManager",
            StatusItemCommand::ShowLastRecording => "showLastRecording",
        }
    }

    /// The number a native menu item carries (`NSMenuItem.tag`) so its
    /// callback knows the command. Never 0, AppKit's default tag.
    pub fn tag(self) -> isize {
        match self {
            StatusItemCommand::Record => 1,
            StatusItemCommand::Stop => 2,
            StatusItemCommand::StopCloudRecording => 3,
            StatusItemCommand::OpenVideorc => 4,
            StatusItemCommand::Quit => 5,
            StatusItemCommand::HideScreen => 6,
            StatusItemCommand::ShowScreen => 7,
            StatusItemCommand::MuteMicrophone => 8,
            StatusItemCommand::UnmuteMicrophone => 9,
            StatusItemCommand::SaveClip => 10,
            StatusItemCommand::SwitchScene => 11,
            StatusItemCommand::OpenNotes => 12,
            StatusItemCommand::OpenStreamManager => 13,
            StatusItemCommand::ShowLastRecording => 14,
        }
    }

    /// The row it stands on: commands that take each other's place share one.
    fn row(self) -> Row {
        match self {
            StatusItemCommand::Record
            | StatusItemCommand::Stop
            | StatusItemCommand::StopCloudRecording => Row::Primary,
            StatusItemCommand::HideScreen | StatusItemCommand::ShowScreen => Row::Screen,
            StatusItemCommand::MuteMicrophone | StatusItemCommand::UnmuteMicrophone => {
                Row::Microphone
            }
            other => Row::Command(other),
        }
    }

    /// The command a native menu item's tag names, `None` for any other.
    pub fn from_tag(tag: isize) -> Option<Self> {
        Self::ALL.into_iter().find(|command| command.tag() == tag)
    }
}

/// A row's place in the menu, whatever it says now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Status,
    Primary,
    Screen,
    Microphone,
    Command(StatusItemCommand),
    Separator,
}

/// One scene in Switch scene.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusItemScene {
    pub id: String,
    pub name: String,
    /// On stream now: ticked.
    pub current: bool,
    pub enabled: bool,
}

/// One row of the item's menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusItemEntry {
    /// A disabled line of words (the status, a reason, a note).
    Line {
        title: String,
    },
    /// A command; a disabled one is shown dimmed and never runs.
    Action {
        title: String,
        command: StatusItemCommand,
        enabled: bool,
        /// Ticked (Mute microphone while muted).
        checked: bool,
    },
    /// Switch scene: every scene in the Studio's order. A long list scrolls,
    /// as any menu does.
    Scenes {
        title: String,
        scenes: Vec<StatusItemScene>,
        enabled: bool,
    },
    Separator,
}

impl StatusItemEntry {
    fn line(title: impl Into<String>) -> Self {
        StatusItemEntry::Line {
            title: title.into(),
        }
    }

    fn action(title: impl Into<String>, command: StatusItemCommand, enabled: bool) -> Self {
        StatusItemEntry::Action {
            title: title.into(),
            command,
            enabled,
            checked: false,
        }
    }

    /// The words a person reads (`None` for a separator).
    pub fn title(&self) -> Option<&str> {
        match self {
            StatusItemEntry::Line { title }
            | StatusItemEntry::Action { title, .. }
            | StatusItemEntry::Scenes { title, .. } => Some(title),
            StatusItemEntry::Separator => None,
        }
    }

    /// Whether picking it runs something.
    pub fn enabled(&self) -> bool {
        matches!(
            self,
            StatusItemEntry::Action { enabled: true, .. }
                | StatusItemEntry::Scenes { enabled: true, .. }
        )
    }

    /// The same kind of row in the same place: a line, a separator, the same
    /// scenes in the same order, or an action on the same row (Start
    /// recording and Stop recording share one). A menu whose rows all keep
    /// their kind has its words, ticks, states and commands set in place,
    /// never rebuilt.
    fn same_kind(&self, other: &Self) -> bool {
        match (self, other) {
            (StatusItemEntry::Line { .. }, StatusItemEntry::Line { .. })
            | (StatusItemEntry::Separator, StatusItemEntry::Separator) => true,
            (
                StatusItemEntry::Action { command: a, .. },
                StatusItemEntry::Action { command: b, .. },
            ) => a.row() == b.row(),
            (
                StatusItemEntry::Scenes { scenes: a, .. },
                StatusItemEntry::Scenes { scenes: b, .. },
            ) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.id == b.id),
            _ => false,
        }
    }

    /// The row this entry stands on (a line's is the row above it).
    fn row(&self) -> Option<Row> {
        match self {
            StatusItemEntry::Line { .. } => None,
            StatusItemEntry::Action { command, .. } => Some(command.row()),
            StatusItemEntry::Scenes { .. } => Some(Row::Command(StatusItemCommand::SwitchScene)),
            StatusItemEntry::Separator => Some(Row::Separator),
        }
    }

    /// This entry in an open menu, now that its row reads `now` (nothing
    /// there any more: None).
    fn held(&self, now: Option<&Self>) -> Self {
        match (self, now) {
            (StatusItemEntry::Separator, _) => StatusItemEntry::Separator,
            // The status and the reasons follow; one that no longer holds
            // goes quiet but keeps its place.
            (StatusItemEntry::Line { .. }, now) => {
                StatusItemEntry::line(now.and_then(Self::title).unwrap_or_default())
            }
            (StatusItemEntry::Action { command, .. }, Some(now))
                if command.row() == Row::Primary =>
            {
                now.clone()
            }
            (
                StatusItemEntry::Action { command, .. },
                Some(StatusItemEntry::Action {
                    command: now,
                    enabled,
                    ..
                }),
            ) => {
                let mut held = self.clone();
                // Hide screen stays Hide screen, and Mute microphone keeps
                // its tick, whoever pressed meanwhile; what the row does now
                // can only take its click away, never give one.
                if let StatusItemEntry::Action { enabled: held, .. } = &mut held {
                    *held = *enabled && (command == now || *held);
                }
                held
            }
            (
                StatusItemEntry::Scenes { title, scenes, .. },
                Some(StatusItemEntry::Scenes {
                    scenes: now,
                    enabled,
                    ..
                }),
            ) => StatusItemEntry::Scenes {
                title: title.clone(),
                enabled: *enabled,
                scenes: scenes
                    .iter()
                    .map(|scene| {
                        let now = now.iter().find(|now| now.id == scene.id);
                        StatusItemScene {
                            current: now.is_some_and(|now| now.current),
                            enabled: *enabled && now.is_some_and(|now| now.enabled),
                            ..scene.clone()
                        }
                    })
                    .collect(),
            },
            (held, _) => {
                let mut held = held.clone();
                match &mut held {
                    StatusItemEntry::Action { enabled, .. } => *enabled = false,
                    // The list can be open: its rows go dim too.
                    StatusItemEntry::Scenes {
                        enabled, scenes, ..
                    } => {
                        *enabled = false;
                        for scene in scenes {
                            scene.enabled = false;
                        }
                    }
                    StatusItemEntry::Line { .. } | StatusItemEntry::Separator => {}
                }
                held
            }
        }
    }
}

/// The menu bar item, as one value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusItemModel {
    pub icon: StatusItemIcon,
    /// The button's accessible name and tooltip: "Videorc, Recording". No
    /// clock: it would be read out again every second.
    pub label: String,
    pub entries: Vec<StatusItemEntry>,
    /// The status line's clock runs: the app asks again each second.
    pub pulse: bool,
    /// What the stop entry acts on, as the menu showed it: the local session
    /// (or the start that becomes it) for Stop, the talk show for the room's
    /// Stop recording ([`Self::with_room_recording`]). A click queued before that
    /// one ended never stops the next (`Studio::request_stop_of`). A dimmed
    /// "Starting…" names its start too: the Stop that takes its place is that
    /// start's. None while neither shows.
    pub stop_target: Option<StopTarget>,
    /// Which of the show's recordings the room's Stop recording is for
    /// (`CloudStatus.recording.run`): one show can record more than once.
    /// None otherwise, or while the cloud has not said.
    pub recording_run: Option<CloudRecordingRun>,
    /// The primary row offers a stop. False while it is a dimmed "Starting…"
    /// or "Stopping…", which nobody opens the menu to pick.
    pub offers_stop: bool,
    /// Show screen is on the menu, for the hide of this generation
    /// (`ScreenPrivacy::generation`). None while it reads Hide screen.
    pub hidden_since: Option<u64>,
}

/// What the menu tells the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusItemEvent {
    /// It opens: the app looks at the last recording again.
    Opened,
    /// It closed: what changed while it was open can show.
    Closed,
    Click(StatusItemClick),
}

/// A click on one of the menu's commands, with what the menu offered when it
/// opened ([`OpenedMenu`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusItemClick {
    pub command: StatusItemCommand,
    pub opened: OpenedMenu,
    /// The scene's id, for Switch scene only.
    pub scene: Option<String>,
}

/// What the Studio's snapshot doesn't hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusItemFacts {
    /// Hide screen's state, as every other view hears it.
    pub screen: ScreenPrivacy,
    pub last_recording: LastRecording,
    /// The windows this copy of Videorc has (`window_enabled`).
    pub notes: bool,
    pub stream_manager: bool,
    /// A talk show's room is open: its clips are saved in the cloud.
    pub room_open: bool,
}

/// The newest finished recording, as Show last recording needs it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LastRecording {
    /// None yet, or not read yet.
    #[default]
    None,
    Ready,
    /// Its MP4 is being saved.
    Saving,
    /// Its file is not where it was.
    Missing,
}

/// The newest recording that has ended, of the Library's rows: made here,
/// with a file of its own. Never the one running, an import, a copy or a cut
/// of another recording, or the Screen or Camera file beside a Combined one.
/// `status` is the Studio's session: once it has ended it still names the
/// recording it was, which is then the newest one.
pub fn newest_recording<'a>(
    sessions: &'a [SessionListItem],
    status: &RecordingStatus,
) -> Option<&'a SessionListItem> {
    let live = status
        .session_id
        .as_deref()
        .filter(|_| is_active_state(&status.state));
    sessions
        .iter()
        .filter(|session| {
            session_mode_recorded(&session.mode)
                && session.mode != "imported"
                && session.status != "running"
                && live != Some(session.id.as_str())
                && (session.mp4_path.is_some() || session.output_path.is_some())
                && !may_be_start_failed(session)
                && session.derived_from_session_id.is_none()
                && session.clean_cut_of_session_id.is_none()
                && session
                    .recording_role
                    .as_deref()
                    .is_none_or(|role| role == "combined")
        })
        .max_by(|a, b| a.started_at.cmp(&b.started_at))
}

/// What Show last recording says of `session`; `on_disk` is whether its file
/// is there.
pub fn last_recording(session: Option<&SessionListItem>, on_disk: bool) -> LastRecording {
    match session {
        None => LastRecording::None,
        Some(session) if is_finalizing(session) => LastRecording::Saving,
        Some(_) if on_disk => LastRecording::Ready,
        Some(_) => LastRecording::Missing,
    }
}

/// What an open menu's Stop and Show screen stay with. The menu's words follow the
/// Studio while it is open, so a recording that ends and another that begins
/// under the pointer read as one Stop row: the click means the one the person
/// opened the menu on, never a later one. A menu opened on Start recording
/// has none, so a Stop that shows up under the pointer stops nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenedMenu {
    /// What its Stop row is for.
    pub target: Option<StopTarget>,
    /// [`StatusItemModel::recording_run`] as it opened.
    pub recording_run: Option<CloudRecordingRun>,
    /// [`StatusItemModel::offers_stop`] as it opened: a Start recording that
    /// takes that row's place is not what the person came for, nor is a
    /// Force stop that takes a dimmed row's.
    pub offered: bool,
    /// [`StatusItemModel::hidden_since`] as it opened: Show screen shows only
    /// the hide the person saw, never one made since (a password manager's).
    pub hidden_since: Option<u64>,
}

impl OpenedMenu {
    /// The menu opens on `model`.
    pub fn on(model: &StatusItemModel) -> Self {
        Self {
            target: model.stop_target.clone(),
            recording_run: model.recording_run,
            offered: model.offers_stop,
            hidden_since: model.hidden_since,
        }
    }
}

impl StatusItemModel {
    /// The item for the Studio as it stands at `now`. `cloud` is the
    /// Studio's cloud state: in an open room the room's reasons gate Start
    /// recording, as they do the Studio's Record. `talk_show` is the room's
    /// transport outputs while it is open
    /// (`TalkShowRoomView::transport_outputs`); `go_live_pending` is Go
    /// Live's checks running, as the Studio's transport reads it.
    pub fn from_snapshot(
        snapshot: &StudioSnapshot,
        cloud: &CloudState,
        talk_show: Option<&TalkShowOutputs>,
        go_live_pending: bool,
        now: DateTime<Utc>,
    ) -> Self {
        let mut transport = TransportView::from_snapshot_in_room(
            snapshot,
            &StartGates::of_snapshot(snapshot),
            go_live_pending,
            cloud,
        );
        // A Go Live taking over from the Clips buffer shows the buffer's last
        // statuses. The Studio has its Go Live button for that; the menu has
        // this row only, so it says the start as it says Record's.
        if transport.record_state == RecordButtonState::Idle
            && snapshot.session.pending_intent.is_some()
        {
            transport.record_state = RecordButtonState::Starting;
        }
        // Record or Go Live on its way to the room: the Studio dims both
        // buttons, the menu says what it waits for. Which of the two it is
        // isn't known here, so the picture waits for the room's status.
        let room_starts =
            transport.record_state == RecordButtonState::Idle && cloud.room_start_pending;
        if room_starts {
            transport.record_state = RecordButtonState::Starting;
        }
        let status = StatusBarView::from_snapshot(snapshot, now);
        let mut model = Self::compose(
            &transport,
            &status,
            snapshot_on_air(snapshot),
            !room_starts && snapshot_records(snapshot),
            talk_show,
        );
        let starting = transport.record_state == RecordButtonState::Starting;
        let shows_session = model.entries.iter().any(|entry| {
            matches!(entry, StatusItemEntry::Action { command, .. }
                if *command == StatusItemCommand::Stop
                    || (starting && *command == StatusItemCommand::Record))
        });
        model.stop_target = if room_starts {
            // The Stop recording that takes this row's place is the room's.
            cloud
                .status
                .as_ref()
                .and_then(|status| status.show.as_ref())
                .map(|show| show.id.clone())
                .filter(|id| !id.is_empty())
                .map(StopTarget::Show)
        } else {
            shows_session
                .then(|| snapshot.session.stop_target.clone())
                .flatten()
        };
        model
    }

    /// The item from the transport's and the status bar's views. `on_air` is
    /// a local livestream running (the session's phase, whatever the socket
    /// says); the talk-show room's legs count too. `records` is whether the
    /// local session writes a file: a stream-only start or stop never shows
    /// the recording picture (D5).
    pub fn compose(
        transport: &TransportView,
        status: &StatusBarView,
        on_air: bool,
        records: bool,
        talk_show: Option<&TalkShowOutputs>,
    ) -> Self {
        let room_recording = talk_show.filter(|outputs| outputs.recording);
        let room_live = talk_show.is_some_and(|outputs| outputs.live);
        let on_air = on_air || room_live;
        let lit = (transport.record_state != RecordButtonState::Idle && records)
            || room_recording.is_some();
        let icon = if on_air {
            StatusItemIcon::OnAir
        } else if lit {
            StatusItemIcon::Recording
        } else {
            StatusItemIcon::Idle
        };

        // The status bar reads the local session only; while it rests (Ready,
        // or Failed until the next status), the room's own state is the
        // word, so the red picture never stands beside "Ready" or "Failed".
        let rests = status.label == READY_WORD || status.label == FAILED_WORD;
        let word = if rests && room_live {
            ON_AIR_WORD
        } else if rests && room_recording.is_some() {
            RECORDING_WORD
        } else if rests && transport.record_state == RecordButtonState::Starting {
            // A start the status does not show yet, or one taking over from
            // the Clips buffer, whose own statuses rest.
            STARTING_LABEL
        } else {
            status.label
        };
        let mut status_line = word.to_string();
        if status.also_records && word == status.label {
            status_line.push(' ');
            status_line.push_str(ALSO_RECORDS_LABEL);
        }
        if let Some(clock) = status.clock.as_deref().filter(|_| word == status.label) {
            status_line.push(' ');
            status_line.push_str(clock);
        }

        let mut entries = vec![StatusItemEntry::line(status_line)];
        let mut note = None;
        if let Some(outputs) = room_recording {
            // As the Studio's Record button: the room's recording first.
            entries.push(if outputs.stopping {
                StatusItemEntry::action(
                    STOPPING_LABEL,
                    StatusItemCommand::StopCloudRecording,
                    false,
                )
            } else {
                StatusItemEntry::action(
                    STOP_CLOUD_RECORDING_LABEL,
                    StatusItemCommand::StopCloudRecording,
                    true,
                )
            });
        } else {
            match transport.record_state {
                // Record's own start, before a session shows.
                RecordButtonState::Starting => entries.push(StatusItemEntry::action(
                    STARTING_LABEL,
                    StatusItemCommand::Record,
                    false,
                )),
                RecordButtonState::Running | RecordButtonState::Stopping => {
                    // "Stopping…" is busy in the Studio; a menu dims it.
                    let enabled = transport.record_enabled
                        && transport.record_state != RecordButtonState::Stopping;
                    entries.push(StatusItemEntry::action(
                        transport.stop_label,
                        StatusItemCommand::Stop,
                        enabled,
                    ));
                    note = transport.stop_note.map(str::to_string);
                }
                RecordButtonState::Idle => {
                    entries.push(StatusItemEntry::action(
                        START_RECORDING_COMMAND,
                        StatusItemCommand::Record,
                        transport.record_enabled,
                    ));
                    // A disabled control always says why. The gates name most
                    // reasons; Go Live's checks and a backend not yet read
                    // dim Record with none of theirs.
                    if !transport.record_enabled {
                        note = transport.record_blocked.clone().or_else(|| {
                            Some(
                                if transport.go_live_state == GoLiveButtonState::Checking {
                                    GO_LIVE_CHECKS_WAIT
                                } else {
                                    ENGINE_STARTING
                                }
                                .to_string(),
                            )
                        });
                    }
                }
            }
        }
        if let Some(note) = note.filter(|note| !note.trim().is_empty()) {
            entries.push(StatusItemEntry::line(note));
        }
        entries.extend([
            StatusItemEntry::Separator,
            StatusItemEntry::action(OPEN_VIDEORC_LABEL, StatusItemCommand::OpenVideorc, true),
            StatusItemEntry::Separator,
            StatusItemEntry::action(QUIT_VIDEORC_LABEL, StatusItemCommand::Quit, true),
        ]);

        Self {
            icon,
            label: accessible_name(word),
            entries,
            pulse: status.pulse,
            stop_target: None,
            recording_run: None,
            offers_stop: match room_recording {
                Some(outputs) => !outputs.stopping,
                None => transport.record_state == RecordButtonState::Running,
            },
            hidden_since: None,
        }
    }

    /// Adds the quick actions and the doors, in their one order.
    pub fn with_actions(mut self, snapshot: &StudioSnapshot, facts: &StatusItemFacts) -> Self {
        let connected = matches!(snapshot.connection, Connection::Connected { .. });
        let action = StatusItemEntry::action;
        let mut actions = Vec::new();

        let blocked = screen_privacy_disabled_reason(&facts.screen, connected);
        let hidden = facts.screen.hidden;
        actions.push(action(
            screen_privacy_action_label(hidden),
            if hidden {
                StatusItemCommand::ShowScreen
            } else {
                StatusItemCommand::HideScreen
            },
            blocked.is_none(),
        ));
        self.hidden_since = hidden.then_some(facts.screen.generation);
        // Reconnecting is the status line's to say, once.
        if let Some(reason) = blocked.filter(|_| connected) {
            actions.push(StatusItemEntry::line(reason));
        }

        let microphone = snapshot
            .settings
            .capture_doc
            .get("sources")
            .and_then(|sources| sources.get("microphoneId"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|id| !id.trim().is_empty());
        if microphone {
            let muted = microphone_muted(snapshot);
            actions.push(StatusItemEntry::Action {
                title: MUTE_MICROPHONE.to_string(),
                command: if muted {
                    StatusItemCommand::UnmuteMicrophone
                } else {
                    StatusItemCommand::MuteMicrophone
                },
                enabled: connected,
                checked: muted,
            });
        }

        // Only a clip that can be saved: while recording with Clips off, the
        // shortcut marks the recording and saves none.
        if snapshot.clips.state == ReplayBufferState::On || facts.room_open {
            actions.push(action(SAVE_CLIP, StatusItemCommand::SaveClip, connected));
        }

        let scenes = &snapshot.scenes;
        if scenes.scenes.len() > 1 {
            actions.push(StatusItemEntry::Scenes {
                title: SWITCH_SCENE_LABEL.to_string(),
                enabled: connected,
                scenes: scenes
                    .scenes
                    .iter()
                    .map(|scene| StatusItemScene {
                        id: scene.id.clone(),
                        name: scene.name.clone(),
                        current: scenes.on_stream_id.as_deref() == Some(scene.id.as_str()),
                        enabled: connected,
                    })
                    .collect(),
            });
        }

        let mut doors = vec![action(
            OPEN_VIDEORC_LABEL,
            StatusItemCommand::OpenVideorc,
            true,
        )];
        if facts.notes {
            doors.push(action(OPEN_NOTES_LABEL, StatusItemCommand::OpenNotes, true));
        }
        if facts.stream_manager {
            doors.push(action(
                OPEN_STREAM_MANAGER_LABEL,
                StatusItemCommand::OpenStreamManager,
                true,
            ));
        }
        if facts.last_recording != LastRecording::None {
            doors.push(action(
                SHOW_LAST_RECORDING_LABEL,
                StatusItemCommand::ShowLastRecording,
                connected && facts.last_recording == LastRecording::Ready,
            ));
            let reason = match facts.last_recording {
                LastRecording::Saving => Some(LAST_RECORDING_SAVING),
                LastRecording::Missing => Some(LAST_RECORDING_MISSING),
                LastRecording::None | LastRecording::Ready => None,
            };
            doors.extend(reason.map(StatusItemEntry::line));
        }

        let head = self
            .entries
            .iter()
            .position(|entry| *entry == StatusItemEntry::Separator)
            .unwrap_or(self.entries.len());
        self.entries.truncate(head);
        self.entries.push(StatusItemEntry::Separator);
        self.entries.append(&mut actions);
        self.entries.push(StatusItemEntry::Separator);
        self.entries.append(&mut doors);
        self.entries.extend([
            StatusItemEntry::Separator,
            action(QUIT_VIDEORC_LABEL, StatusItemCommand::Quit, true),
        ]);
        self
    }

    /// The menu that opened on this model stays open while the Studio moves on
    /// to `now`: the same rows in the same places, doing what they did when it
    /// opened. A row that can't run any more goes dim; a new one waits until
    /// the menu closes. The status line, the first action and its note follow.
    pub fn held_open(&self, now: &Self) -> Self {
        let mut row = Row::Status;
        let entries = self
            .entries
            .iter()
            .map(|entry| {
                let is_line = entry.row().is_none();
                row = entry.row().unwrap_or(row);
                entry.held(now.entry_on(row, is_line))
            })
            .collect();
        Self {
            entries,
            // The hide its Show screen is for, never a newer one.
            hidden_since: self.hidden_since,
            ..now.clone()
        }
    }

    /// The entry on `row`, or the line under it (the status line itself for
    /// [`Row::Status`]).
    fn entry_on(&self, row: Row, line: bool) -> Option<&StatusItemEntry> {
        let mut on = Row::Status;
        self.entries.iter().find(|entry| {
            on = entry.row().unwrap_or(on);
            on == row && entry.row().is_none() == line
        })
    }

    /// Names the cloud recording the room's Stop recording stops: its talk
    /// show (`show_id`, the cloud status's show) and which one it is (`run`),
    /// so a queued click never stops another show's, nor a later one of the
    /// same show. Leaves a model without that entry alone.
    pub fn with_room_recording(
        mut self,
        show_id: Option<String>,
        run: Option<CloudRecordingRun>,
    ) -> Self {
        let stops_room = self.entries.iter().any(|entry| {
            matches!(
                entry,
                StatusItemEntry::Action {
                    command: StatusItemCommand::StopCloudRecording,
                    ..
                }
            )
        });
        if stops_room {
            self.stop_target = show_id.map(StopTarget::Show);
            self.recording_run = run;
        }
        self
    }

    /// The command an enabled entry with these words runs, as a click on it
    /// would; why not otherwise (the smoke's `status-item-activate`, and a
    /// platform without a native read-back).
    pub fn activate(&self, title: &str) -> Result<StatusItemCommand, String> {
        // The status line may say the same word as a row ("Starting…"): the
        // row is the command.
        let mut named = self
            .entries
            .iter()
            .filter(|entry| entry.title() == Some(title));
        let entry = named
            .clone()
            .find(|entry| matches!(entry, StatusItemEntry::Action { .. }))
            .or_else(|| named.next())
            .ok_or_else(|| format!("The menu bar item has no \"{title}\" entry."))?;
        match entry {
            StatusItemEntry::Action {
                command,
                enabled: true,
                ..
            } => Ok(*command),
            StatusItemEntry::Action { .. } => Err(format!(
                "The menu bar item's \"{title}\" entry is disabled."
            )),
            _ => Err(format!(
                "The menu bar item's \"{title}\" entry is not a command."
            )),
        }
    }

    /// Whether `other`'s menu has the same rows in the same places, so only
    /// titles and enabled states change (no menu rebuild).
    pub fn same_shape(&self, other: &Self) -> bool {
        self.entries.len() == other.entries.len()
            && self
                .entries
                .iter()
                .zip(&other.entries)
                .all(|(a, b)| a.same_kind(b))
    }
}

/// A local livestream runs: the backend's status, never the Clips buffer.
fn snapshot_on_air(snapshot: &StudioSnapshot) -> bool {
    let status = &snapshot.session.status;
    !status.replay_only && session_is_live(status)
}

/// The local session writes a file: a recording does, a livestream alone
/// does not. A start or a stop is read from what this Studio's start asked
/// for; for a session it did not start, from the file its status names; the
/// saved mode only before any session is known.
fn snapshot_records(snapshot: &StudioSnapshot) -> bool {
    let session = &snapshot.session;
    match session.status.state {
        // The Clips buffer's own status can land while the start that takes
        // it over is pending: what that start asked for is read below.
        RecordingState::Recording if !session.status.replay_only => true,
        RecordingState::Streaming => false,
        _ => match session.pending_intent.or(session.intent) {
            Some(intent) => intent.record,
            // Never the Clips buffer's status, nor a session's that ended.
            None if session.owns_transport() && session.status.session_id.is_some() => {
                session.status.output_path.is_some()
            }
            None => snapshot.settings.capture.record_enabled,
        },
    }
}

/// "Videorc, {word}", like the bell's "Notifications, 2 unread"; a word that
/// already names the app ("Videorc is reconnecting…") stands alone.
fn accessible_name(word: &str) -> String {
    if word.starts_with(APP_NAME) {
        word.to_string()
    } else {
        format!("{APP_NAME}, {word}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::menu::MenuRole;
    use crate::studio::Connection;
    use crate::studio::session::{
        RECORDING_STOPS_TOO, SessionStartIntent, SessionState, initial_status,
    };
    use crate::studio::test_support::{health, ready_snapshot, set_status};
    use chrono::TimeZone;
    use std::time::Instant;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 8, 12, 0, 0).unwrap()
    }

    /// As the backend reports it: a session that records names its file, also
    /// while it stops.
    fn status(state: RecordingState, stream: bool) -> RecordingStatus {
        let records =
            state == RecordingState::Recording || (!stream && state != RecordingState::Streaming);
        RecordingStatus {
            state,
            output_path: records.then(|| "/tmp/take.mkv".to_string()),
            session_id: Some("s".to_string()),
            stream_url: stream.then(|| "rtmp://127.0.0.1/live".to_string()),
            ..initial_status()
        }
    }

    const THIRD_RUN: CloudRecordingRun = CloudRecordingRun {
        backend: 7,
        number: 3,
    };

    /// Running since 11:57:55, so the clock reads 2:05 at [`now`].
    fn running(state: RecordingState, stream: bool) -> StudioSnapshot {
        let mut status = status(state, stream);
        status.started_at = Some("2026-11-08T11:57:55Z".to_string());
        let mut snapshot = ready_snapshot();
        set_status(&mut snapshot, status);
        snapshot
    }

    fn model(snapshot: &StudioSnapshot) -> StatusItemModel {
        StatusItemModel::from_snapshot(snapshot, &CloudState::default(), None, false, now())
    }

    fn room(recording: bool, live: bool, stopping: bool) -> TalkShowOutputs {
        TalkShowOutputs {
            recording,
            live,
            stopping,
        }
    }

    /// Every row as a person reads it: a line's words, an action's words
    /// with "(off)" when disabled, and "separator".
    fn shape(model: &StatusItemModel) -> Vec<String> {
        model
            .entries
            .iter()
            .map(|entry| match entry {
                StatusItemEntry::Separator => "separator".to_string(),
                StatusItemEntry::Line { title } => format!("[{title}]"),
                StatusItemEntry::Action {
                    title,
                    enabled: true,
                    ..
                } => title.clone(),
                StatusItemEntry::Action { title, .. } => format!("{title} (off)"),
                StatusItemEntry::Scenes { title, .. } => format!("{title} >"),
            })
            .collect()
    }

    /// The primary action: the second row.
    fn primary(model: &StatusItemModel) -> (&str, StatusItemCommand, bool) {
        match &model.entries[1] {
            StatusItemEntry::Action {
                title,
                command,
                enabled,
                ..
            } => (title.as_str(), *command, *enabled),
            other => panic!("the second row is no action: {other:?}"),
        }
    }

    const TAIL: [&str; 4] = ["separator", "Open Videorc", "separator", "Quit Videorc"];

    fn with_tail(head: &[&str]) -> Vec<String> {
        head.iter()
            .chain(&TAIL)
            .map(|row| row.to_string())
            .collect()
    }

    #[test]
    fn idle_offers_start_recording() {
        let item = model(&ready_snapshot());
        assert_eq!(shape(&item), with_tail(&["[Ready]", "Start recording"]));
        assert_eq!(
            primary(&item),
            ("Start recording", StatusItemCommand::Record, true)
        );
        assert_eq!(item.icon, StatusItemIcon::Idle);
        assert_eq!(item.label, "Videorc, Ready");
        assert!(!item.pulse);
    }

    #[test]
    fn a_blocked_start_is_dimmed_and_says_why_verbatim() {
        let mut snapshot = ready_snapshot();
        snapshot.health = health(false);
        let reason =
            TransportView::from_snapshot(&snapshot, &StartGates::of_snapshot(&snapshot), false)
                .record_blocked
                .expect("a missing recorder blocks Record");
        let item = model(&snapshot);
        assert_eq!(
            shape(&item),
            with_tail(&["[Ready]", "Start recording (off)", &format!("[{reason}]")])
        );
        assert_eq!(
            reason,
            "Videorc's recorder isn't available. Export a support bundle from Health."
        );
        assert_eq!(item.icon, StatusItemIcon::Idle);
    }

    #[test]
    fn a_dropped_socket_dims_start_and_says_so() {
        let mut snapshot = ready_snapshot();
        snapshot.connection = Connection::Disconnected {
            reason: "x".to_string(),
        };
        let item = model(&snapshot);
        assert_eq!(item.entries[0].title(), Some("Videorc is reconnecting…"));
        let (title, command, enabled) = primary(&item);
        assert_eq!(
            (title, command),
            ("Start recording", StatusItemCommand::Record)
        );
        assert!(!enabled, "never a start over a dead socket");
        assert!(
            matches!(&item.entries[2], StatusItemEntry::Line { title } if !title.is_empty()),
            "the dimmed start says why: {:?}",
            shape(&item)
        );
        assert_eq!(
            item.label, "Videorc is reconnecting…",
            "no \"Videorc, Videorc\""
        );
        assert_eq!(item.icon, StatusItemIcon::Idle);
    }

    #[test]
    fn not_bootstrapped_dims_start() {
        let mut snapshot = ready_snapshot();
        snapshot.bootstrapped = false;
        let item = model(&snapshot);
        assert!(!primary(&item).2);
        assert_eq!(
            note_after_primary(&item),
            Some(ENGINE_STARTING),
            "a dimmed Start recording says why"
        );
    }

    #[test]
    fn record_s_own_start_reads_starting_and_takes_no_click() {
        let mut snapshot = ready_snapshot();
        snapshot.session.start_pending = true;
        snapshot.session.intent = Some(SessionStartIntent::RECORD);
        let item = model(&snapshot);
        assert_eq!(shape(&item), with_tail(&["[Starting…]", "Starting… (off)"]));
        assert_eq!(item.icon, StatusItemIcon::Recording, "Record is lit");
        assert_eq!(
            item.activate("Starting…"),
            Err("The menu bar item's \"Starting…\" entry is disabled.".to_string())
        );
    }

    #[test]
    fn a_start_the_session_shows_offers_its_stop() {
        // Owner Q156: the optimistic `starting` status holds the stop.
        let mut snapshot = running(RecordingState::Starting, false);
        snapshot.session.start_pending = true;
        snapshot.session.intent = Some(SessionStartIntent::RECORD);
        let item = model(&snapshot);
        assert_eq!(shape(&item), with_tail(&["[Starting…]", "Stop recording"]));
        assert_eq!(item.icon, StatusItemIcon::Recording);
        assert_eq!(item.label, "Videorc, Starting…");
    }

    #[test]
    fn recording_shows_the_clock_and_stop_recording() {
        let item = model(&running(RecordingState::Recording, false));
        assert_eq!(
            shape(&item),
            with_tail(&["[Recording 2:05]", "Stop recording"])
        );
        assert_eq!(
            primary(&item),
            ("Stop recording", StatusItemCommand::Stop, true)
        );
        assert_eq!(item.icon, StatusItemIcon::Recording);
        assert_eq!(item.label, "Videorc, Recording", "no clock in the name");
        assert!(item.pulse, "the clock ticks");
        // A second later the line reads a second more.
        let later = StatusItemModel::from_snapshot(
            &running(RecordingState::Recording, false),
            &CloudState::default(),
            None,
            false,
            now() + chrono::Duration::seconds(1),
        );
        assert_eq!(later.entries[0].title(), Some("Recording 2:06"));
        assert!(item.same_shape(&later) && item != later);
    }

    #[test]
    fn a_stop_in_flight_reads_stopping_dimmed() {
        let mut snapshot = running(RecordingState::Recording, false);
        snapshot.session.stop_pending = true;
        let item = model(&snapshot);
        assert_eq!(
            primary(&item),
            ("Stopping…", StatusItemCommand::Stop, false)
        );
        assert_eq!(item.icon, StatusItemIcon::Recording);
    }

    #[test]
    fn a_stop_that_overran_offers_force_stop() {
        let mut snapshot = running(RecordingState::Stopping, false);
        snapshot.session.stop_overrun = true;
        let item = model(&snapshot);
        assert_eq!(shape(&item), with_tail(&["[Stopping…]", "Force stop"]));
        assert_eq!(primary(&item).1, StatusItemCommand::Stop);
        assert_eq!(item.icon, StatusItemIcon::Recording);
        assert!(!item.pulse, "stopping never ticks");
    }

    #[test]
    fn on_air_offers_end_livestream_and_says_the_recording_stops_too() {
        let item = model(&running(RecordingState::Recording, true));
        assert_eq!(
            shape(&item),
            with_tail(&[
                "[On air · Rec 2:05]",
                "End livestream",
                "[Your recording stops too.]"
            ])
        );
        assert_eq!(item.entries[2].title(), Some(RECORDING_STOPS_TOO));
        assert_eq!(
            primary(&item),
            ("End livestream", StatusItemCommand::Stop, true)
        );
        assert_eq!(item.icon, StatusItemIcon::OnAir);
        assert_eq!(item.label, "Videorc, On air");
        assert!(item.pulse);

        // A livestream that writes no file: no "· Rec", no note.
        let item = model(&running(RecordingState::Streaming, true));
        assert_eq!(
            shape(&item),
            with_tail(&["[On air 2:05]", "End livestream"])
        );
        assert_eq!(item.icon, StatusItemIcon::OnAir);
    }

    #[test]
    fn a_go_live_still_starting_offers_cancel_livestream() {
        let mut snapshot = running(RecordingState::Starting, false);
        snapshot.session.start_pending = true;
        snapshot.session.intent = Some(SessionStartIntent::livestream(true));
        let item = model(&snapshot);
        assert_eq!(
            primary(&item),
            ("Cancel livestream", StatusItemCommand::Stop, true)
        );
        assert_eq!(
            item.icon,
            StatusItemIcon::Recording,
            "not on air yet, and it records too"
        );

        // A stream-only start writes no file: never the recording picture.
        snapshot.session.intent = Some(SessionStartIntent::livestream(false));
        let item = model(&snapshot);
        assert_eq!(
            primary(&item),
            ("Cancel livestream", StatusItemCommand::Stop, true)
        );
        assert_eq!(item.icon, StatusItemIcon::Idle);
    }

    #[test]
    fn a_stream_only_stop_never_shows_the_recording_picture() {
        let mut snapshot = running(RecordingState::Stopping, true);
        snapshot.session.intent = Some(SessionStartIntent::livestream(false));
        assert_eq!(model(&snapshot).icon, StatusItemIcon::Idle);
        // A recording's stop still does.
        snapshot.session.intent = Some(SessionStartIntent::RECORD);
        assert_eq!(model(&snapshot).icon, StatusItemIcon::Recording);
    }

    #[test]
    fn a_session_started_elsewhere_is_read_from_the_file_its_status_names() {
        // No intent of this Studio's, and the saved mode records.
        for state in [RecordingState::Starting, RecordingState::Stopping] {
            let mut snapshot = running(state.clone(), true);
            snapshot.session.intent = None;
            snapshot.settings.capture.record_enabled = true;
            snapshot.session.status.output_path = None;
            assert_eq!(
                model(&snapshot).icon,
                StatusItemIcon::Idle,
                "{state:?}: it only streams"
            );
            snapshot.settings.capture.record_enabled = false;
            snapshot.session.status.output_path = Some("/tmp/take.mkv".into());
            assert_eq!(
                model(&snapshot).icon,
                StatusItemIcon::Recording,
                "{state:?}: it writes a file"
            );
        }
    }

    #[test]
    fn the_clips_buffer_s_last_status_never_hides_what_a_start_asked_for() {
        // A start hands the buffer over: its statuses, with no file, land
        // while the start is pending. What the start asked for is the
        // picture, whatever the saved switch says.
        for (intent, icon) in [
            (SessionStartIntent::RECORD, StatusItemIcon::Recording),
            (
                SessionStartIntent::livestream(true),
                StatusItemIcon::Recording,
            ),
            (SessionStartIntent::livestream(false), StatusItemIcon::Idle),
        ] {
            let mut session = SessionState::new();
            let buffer = |state| RecordingStatus {
                replay_only: true,
                output_path: None,
                ..status(state, false)
            };
            session.apply_reported_status(buffer(RecordingState::Recording), Instant::now());
            assert!(session.begin_start(intent));
            session.mark_start_built();
            for state in [
                RecordingState::Recording,
                RecordingState::Stopping,
                RecordingState::Idle,
            ] {
                session.apply_reported_status(buffer(state.clone()), Instant::now());
                let mut snapshot = ready_snapshot();
                set_status(&mut snapshot, session.status().clone());
                snapshot.session.start_pending = session.start_pending();
                snapshot.session.intent = session.active_intent();
                snapshot.session.pending_intent = session.pending_intent();
                snapshot.settings.capture.record_enabled = !intent.record;
                let item = model(&snapshot);
                assert_eq!(item.icon, icon, "{intent:?} {state:?}");
                assert_eq!(item.label, "Videorc, Starting…", "{intent:?} {state:?}");
                assert_eq!(
                    primary(&item),
                    (STARTING_LABEL, StatusItemCommand::Record, false),
                    "{intent:?} {state:?}"
                );
            }
        }
    }

    #[test]
    fn a_stopping_status_that_names_no_session_is_read_from_the_saved_mode() {
        // The backend's answer while the last session finalizes.
        for (record_enabled, icon) in [
            (true, StatusItemIcon::Recording),
            (false, StatusItemIcon::Idle),
        ] {
            let mut snapshot = running(RecordingState::Stopping, false);
            snapshot.session.status.session_id = None;
            snapshot.session.status.output_path = None;
            snapshot.session.intent = None;
            snapshot.settings.capture.record_enabled = record_enabled;
            assert_eq!(model(&snapshot).icon, icon, "{record_enabled}");
        }
    }

    #[test]
    fn an_open_menu_s_stop_stays_with_the_session_it_opened_on() {
        let opened = OpenedMenu::on(&model(&running(RecordingState::Recording, false)));
        assert_eq!(opened.target, Some(StopTarget::Session("s".into())));
        assert!(opened.offered);
        // Opened on Start recording: no session, whatever begins since.
        let opened = OpenedMenu::on(&model(&ready_snapshot()));
        assert_eq!(opened, OpenedMenu::default());
        // Opened while a stop runs: that session's, for the Stop recording a
        // failed stop brings back, but no stop on offer.
        let mut stopping = running(RecordingState::Recording, false);
        stopping.session.stop_pending = true;
        let opened = OpenedMenu::on(&model(&stopping));
        assert_eq!(opened.target, Some(StopTarget::Session("s".into())));
        assert!(!opened.offered);
        // The room's the same.
        let item = StatusItemModel::from_snapshot(
            &ready_snapshot(),
            &CloudState::default(),
            Some(&room(true, false, true)),
            false,
            now(),
        )
        .with_room_recording(Some("show-a".into()), Some(THIRD_RUN));
        let opened = OpenedMenu::on(&item);
        assert_eq!(opened.target, Some(StopTarget::Show("show-a".into())));
        assert_eq!(opened.recording_run, Some(THIRD_RUN));
        assert!(!opened.offered);
        // A Force stop the person did see is on offer.
        let item = model(&running(RecordingState::Stopping, false));
        assert_eq!(
            primary(&item),
            ("Force stop", StatusItemCommand::Stop, true)
        );
        assert!(OpenedMenu::on(&item).offered);
    }

    #[test]
    fn a_dimmed_starting_row_names_its_start() {
        let mut session = SessionState::new();
        assert!(session.begin_start(SessionStartIntent::RECORD));
        let mut snapshot = ready_snapshot();
        set_status(&mut snapshot, session.status().clone());
        snapshot.session.start_pending = session.start_pending();
        snapshot.session.intent = session.active_intent();
        snapshot.session.pending_intent = session.pending_intent();
        snapshot.session.stop_target = session.stop_target();
        let item = model(&snapshot);
        assert_eq!(item.stop_target, Some(StopTarget::Start(1)));
    }

    #[test]
    fn the_stop_entry_names_the_session_it_acts_on() {
        let item = model(&running(RecordingState::Recording, false));
        assert_eq!(item.stop_target, Some(StopTarget::Session("s".into())));
        // A start the backend has not named yet is named by its number.
        let mut starting = running(RecordingState::Starting, false);
        starting.session.status.session_id = None;
        starting.session.start_pending = true;
        starting.session.stop_target = Some(StopTarget::Start(3));
        starting.session.intent = Some(SessionStartIntent::livestream(true));
        let item = model(&starting);
        assert_eq!(primary(&item).1, StatusItemCommand::Stop);
        assert_eq!(item.stop_target, Some(StopTarget::Start(3)));
        // Nothing to stop, nothing named.
        assert_eq!(model(&ready_snapshot()).stop_target, None);
        // The room's recording is not the local session.
        let item = StatusItemModel::from_snapshot(
            &ready_snapshot(),
            &CloudState::default(),
            Some(&room(true, false, false)),
            false,
            now(),
        );
        assert_eq!(item.stop_target, None);
    }

    #[test]
    fn the_room_s_stop_recording_names_its_show() {
        let recording = room(true, false, false);
        let item = StatusItemModel::from_snapshot(
            &ready_snapshot(),
            &CloudState::default(),
            Some(&recording),
            false,
            now(),
        )
        .with_room_recording(Some("show-a".into()), Some(THIRD_RUN));
        assert_eq!(item.stop_target, Some(StopTarget::Show("show-a".into())));
        assert_eq!(item.recording_run, Some(THIRD_RUN));
        // No room recording: the show is not the stop's.
        let item = model(&running(RecordingState::Recording, false))
            .with_room_recording(Some("show-a".into()), Some(THIRD_RUN));
        assert_eq!(item.stop_target, Some(StopTarget::Session("s".into())));
    }

    #[test]
    fn the_clips_buffer_reads_idle_never_recording() {
        let mut snapshot = running(RecordingState::Recording, false);
        snapshot.session.status.replay_only = true;
        let item = model(&snapshot);
        assert_eq!(shape(&item), with_tail(&["[Ready]", "Start recording"]));
        assert_eq!(item.icon, StatusItemIcon::Idle);
        assert_eq!(item.label, "Videorc, Ready");
        assert!(!item.pulse);
        assert!(
            item.entries.iter().all(|entry| !entry
                .title()
                .is_some_and(|title| title.contains("Recording"))),
            "{:?}",
            shape(&item)
        );
    }

    #[test]
    fn the_talk_show_room_s_cloud_recording_takes_record_s_place() {
        let snapshot = ready_snapshot();
        let recording = room(true, false, false);
        let item = StatusItemModel::from_snapshot(
            &snapshot,
            &CloudState::default(),
            Some(&recording),
            false,
            now(),
        );
        assert_eq!(shape(&item), with_tail(&["[Recording]", "Stop recording"]));
        assert_eq!(
            primary(&item),
            (
                "Stop recording",
                StatusItemCommand::StopCloudRecording,
                true
            )
        );
        assert_eq!(item.icon, StatusItemIcon::Recording);
        assert_eq!(item.label, "Videorc, Recording");

        let stopping = room(true, false, true);
        let item = StatusItemModel::from_snapshot(
            &snapshot,
            &CloudState::default(),
            Some(&stopping),
            false,
            now(),
        );
        assert_eq!(
            primary(&item),
            ("Stopping…", StatusItemCommand::StopCloudRecording, false)
        );

        // The room's legs on air: the On air picture and word.
        let live = room(true, true, false);
        let item = StatusItemModel::from_snapshot(
            &snapshot,
            &CloudState::default(),
            Some(&live),
            false,
            now(),
        );
        assert_eq!(item.icon, StatusItemIcon::OnAir);
        assert_eq!(item.entries[0].title(), Some("On air"));
        assert_eq!(item.label, "Videorc, On air");

        // An open room that records nothing leaves Record's place alone.
        let open = room(false, false, false);
        let item = StatusItemModel::from_snapshot(
            &snapshot,
            &CloudState::default(),
            Some(&open),
            false,
            now(),
        );
        assert_eq!(shape(&item), with_tail(&["[Ready]", "Start recording"]));
        assert_eq!(item.icon, StatusItemIcon::Idle);
    }

    #[test]
    fn the_room_s_state_replaces_a_failed_local_session_s_word() {
        let failed = running(RecordingState::Failed, false);
        // Alone, a failed session says so, and Record is back.
        let item = model(&failed);
        assert_eq!(item.entries[0].title(), Some("Failed"));
        assert_eq!(primary(&item).1, StatusItemCommand::Record);

        let live = room(false, true, false);
        let item = StatusItemModel::from_snapshot(
            &failed,
            &CloudState::default(),
            Some(&live),
            false,
            now(),
        );
        assert_eq!(item.icon, StatusItemIcon::OnAir);
        assert_eq!(item.entries[0].title(), Some("On air"));
        assert_eq!(item.label, "Videorc, On air");
        // The room's livestream ends in the Studio: no End livestream here.
        assert_eq!(primary(&item).1, StatusItemCommand::Record);

        let recording = room(true, false, false);
        let item = StatusItemModel::from_snapshot(
            &failed,
            &CloudState::default(),
            Some(&recording),
            false,
            now(),
        );
        assert_eq!(item.icon, StatusItemIcon::Recording);
        assert_eq!(item.entries[0].title(), Some("Recording"));
        assert_eq!(item.label, "Videorc, Recording");
    }

    #[test]
    fn an_open_room_s_reasons_gate_start_recording_never_this_computer_s() {
        let cloud = |starting: bool| {
            let mut cloud = CloudState::default();
            cloud.status = serde_json::from_value(serde_json::json!({
                "phase": "live", "show": { "id": "show-a", "kind": "talk" },
                "room": { "phase": "open", "connected": true, "live": false }
            }))
            .ok();
            assert!(cloud.status.is_some());
            cloud.room_start_pending = starting;
            cloud
        };
        let item = |snapshot: &StudioSnapshot, cloud: &CloudState| {
            StatusItemModel::from_snapshot(
                snapshot,
                cloud,
                Some(&room(false, false, false)),
                false,
                now(),
            )
        };
        // No FFmpeg here: the room records in the cloud, so Record works.
        let mut snapshot = ready_snapshot();
        snapshot.health = health(false);
        assert!(!primary(&model(&snapshot)).2, "closed, it can't record");
        let open = item(&snapshot, &cloud(false));
        assert_eq!(
            primary(&open),
            (START_RECORDING_COMMAND, StatusItemCommand::Record, true)
        );
        assert_eq!(note_after_primary(&open), None);
        // A Record or Go Live on its way to the room holds it, and says so.
        let starting = item(&snapshot, &cloud(true));
        assert_eq!(
            primary(&starting),
            (STARTING_LABEL, StatusItemCommand::Record, false)
        );
        assert_eq!(starting.entries[0].title(), Some(STARTING_LABEL));
        assert_eq!(note_after_primary(&starting), None);
        assert_eq!(starting.icon, StatusItemIcon::Idle);
        assert!(!starting.offers_stop);
        assert_eq!(
            starting.stop_target,
            Some(StopTarget::Show("show-a".into())),
            "the Stop recording that takes its place is this start's"
        );
    }

    #[test]
    fn go_live_s_checks_make_start_wait() {
        let item = StatusItemModel::from_snapshot(
            &ready_snapshot(),
            &CloudState::default(),
            None,
            true,
            now(),
        );
        assert!(!primary(&item).2);
        assert_eq!(
            note_after_primary(&item),
            Some(GO_LIVE_CHECKS_WAIT),
            "the menu has no Go Live row to say Checking…"
        );
    }

    /// The line right under the primary action, if any.
    fn note_after_primary(item: &StatusItemModel) -> Option<&str> {
        match item.entries.get(2) {
            Some(StatusItemEntry::Line { title }) => Some(title.as_str()),
            _ => None,
        }
    }

    #[test]
    fn the_fallback_words_name_the_app() {
        assert_eq!(fallback_title(StatusItemIcon::Idle), "Videorc");
        assert_eq!(
            fallback_title(StatusItemIcon::Recording),
            "\u{25CF} Videorc"
        );
        assert_eq!(fallback_title(StatusItemIcon::OnAir), "\u{25CF} Videorc");
    }

    #[test]
    fn the_icon_follows_the_state() {
        let cases = [
            (ready_snapshot(), StatusItemIcon::Idle),
            (
                running(RecordingState::Recording, false),
                StatusItemIcon::Recording,
            ),
            (
                running(RecordingState::Stopping, false),
                StatusItemIcon::Recording,
            ),
            (
                running(RecordingState::Recording, true),
                StatusItemIcon::OnAir,
            ),
            (
                running(RecordingState::Streaming, false),
                StatusItemIcon::OnAir,
            ),
            (running(RecordingState::Failed, false), StatusItemIcon::Idle),
        ];
        for (snapshot, icon) in cases {
            assert_eq!(
                model(&snapshot).icon,
                icon,
                "{:?}",
                snapshot.session.status.state
            );
        }
        // On air whatever the socket says: the word changes, the picture holds.
        let mut away = running(RecordingState::Recording, true);
        away.connection = Connection::Disconnected {
            reason: "x".to_string(),
        };
        assert_eq!(model(&away).icon, StatusItemIcon::OnAir);
        assert_eq!(StatusItemIcon::OnAir.as_str(), "onAir");
    }

    #[test]
    fn the_tail_opens_videorc_and_quits_through_the_exit_guard() {
        let item = model(&running(RecordingState::Recording, true));
        assert_eq!(
            item.activate("Open Videorc"),
            Ok(StatusItemCommand::OpenVideorc)
        );
        assert_eq!(item.activate("Quit Videorc"), Ok(StatusItemCommand::Quit));
        assert_eq!(item.activate("End livestream"), Ok(StatusItemCommand::Stop));
        assert!(
            item.activate("On air · Rec 2:05").is_err(),
            "a line runs nothing"
        );
        assert!(item.activate("Go live…").is_err(), "no such entry");
        assert_eq!(QUIT_VIDEORC_LABEL, MenuRole::Quit.title(APP_NAME));
    }

    #[test]
    fn the_shape_holds_while_only_words_change() {
        let idle = model(&ready_snapshot());
        let recording = model(&running(RecordingState::Recording, false));
        let live = model(&running(RecordingState::Recording, true));
        let room_recording = StatusItemModel::from_snapshot(
            &ready_snapshot(),
            &CloudState::default(),
            Some(&room(true, false, false)),
            false,
            now(),
        );
        let mut blocked = ready_snapshot();
        blocked.health = health(false);
        let blocked = model(&blocked);
        assert!(idle.same_shape(&idle.clone()));
        assert!(
            idle.same_shape(&recording),
            "Start becomes Stop on the same row"
        );
        assert!(!recording.same_shape(&live), "the note line comes");
        assert!(!idle.same_shape(&blocked), "the reason line comes");
        assert!(recording.same_shape(&room_recording));
    }

    #[test]
    fn commands_round_trip_through_their_tags() {
        for command in StatusItemCommand::ALL {
            assert_ne!(command.tag(), 0, "AppKit's default tag");
            assert_eq!(StatusItemCommand::from_tag(command.tag()), Some(command));
        }
        assert_eq!(StatusItemCommand::from_tag(0), None);
        assert_eq!(StatusItemCommand::from_tag(99), None);
        let words: Vec<&str> = StatusItemCommand::ALL.iter().map(|c| c.as_str()).collect();
        assert_eq!(
            words,
            [
                "record",
                "stop",
                "stopCloudRecording",
                "openVideorc",
                "quit",
                "hideScreen",
                "showScreen",
                "muteMicrophone",
                "unmuteMicrophone",
                "saveClip",
                "switchScene",
                "openNotes",
                "openStreamManager",
                "showLastRecording"
            ]
        );
    }

    // --- the quick actions and the doors ---

    use crate::scenes::model::SavedScene;

    fn facts() -> StatusItemFacts {
        StatusItemFacts {
            notes: true,
            stream_manager: true,
            last_recording: LastRecording::Ready,
            ..StatusItemFacts::default()
        }
    }

    fn with_scenes(snapshot: &mut StudioSnapshot, names: &[&str], on: usize) {
        snapshot.scenes.scenes = names
            .iter()
            .enumerate()
            .map(|(index, name)| SavedScene {
                id: format!("scene-{index}"),
                name: name.to_string(),
                created_at: String::new(),
                updated_at: String::new(),
                visual: serde_json::Value::Null,
                audio: None,
                cloud: None,
            })
            .collect();
        snapshot.scenes.on_stream_id = Some(format!("scene-{on}"));
    }

    /// A Studio with everything set up: a microphone, Clips on, two scenes.
    fn set_up(mut snapshot: StudioSnapshot) -> StudioSnapshot {
        snapshot.settings.capture_doc =
            serde_json::json!({ "sources": { "microphoneId": "mic-1" } });
        snapshot.clips.state = ReplayBufferState::On;
        with_scenes(&mut snapshot, &["Screen", "Camera"], 0);
        snapshot
    }

    fn full(snapshot: &StudioSnapshot, facts: &StatusItemFacts) -> StatusItemModel {
        model(snapshot).with_actions(snapshot, facts)
    }

    const ACTIONS: [&str; 5] = [
        "separator",
        "Hide screen",
        "Mute microphone",
        "Save clip",
        "Switch scene >",
    ];
    const DOORS: [&str; 7] = [
        "separator",
        "Open Videorc",
        "Open Notes",
        "Open Stream Manager",
        "Show last recording",
        "separator",
        "Quit Videorc",
    ];

    fn rows(parts: &[&[&str]]) -> Vec<String> {
        parts.concat().iter().map(|row| row.to_string()).collect()
    }

    fn entry<'a>(model: &'a StatusItemModel, title: &str) -> Option<&'a StatusItemEntry> {
        model
            .entries
            .iter()
            .find(|entry| entry.title() == Some(title))
    }

    fn checked(model: &StatusItemModel, title: &str) -> bool {
        matches!(
            entry(model, title),
            Some(StatusItemEntry::Action { checked: true, .. })
        )
    }

    #[test]
    fn the_menu_keeps_one_order_idle_recording_and_live() {
        let idle = full(&set_up(ready_snapshot()), &facts());
        assert_eq!(
            shape(&idle),
            rows(&[&["[Ready]", "Start recording"], &ACTIONS, &DOORS])
        );
        let recording = full(&set_up(running(RecordingState::Recording, false)), &facts());
        assert_eq!(
            shape(&recording),
            rows(&[&["[Recording 2:05]", "Stop recording"], &ACTIONS, &DOORS])
        );
        let live = full(&set_up(running(RecordingState::Recording, true)), &facts());
        assert_eq!(
            shape(&live),
            rows(&[
                &[
                    "[On air · Rec 2:05]",
                    "End livestream",
                    "[Your recording stops too.]"
                ],
                &ACTIONS,
                &DOORS
            ])
        );
        for item in [&idle, &recording, &live] {
            assert_eq!(
                item.activate("Hide screen"),
                Ok(StatusItemCommand::HideScreen)
            );
            assert_eq!(item.activate("Save clip"), Ok(StatusItemCommand::SaveClip));
            assert_eq!(
                item.activate("Open Notes"),
                Ok(StatusItemCommand::OpenNotes)
            );
            assert_eq!(
                item.activate("Open Stream Manager"),
                Ok(StatusItemCommand::OpenStreamManager)
            );
            assert_eq!(
                item.activate("Show last recording"),
                Ok(StatusItemCommand::ShowLastRecording)
            );
        }
    }

    #[test]
    fn what_there_is_nothing_for_is_left_out() {
        // A fresh Videorc: no microphone, Clips off, one scene, no recording.
        let mut snapshot = ready_snapshot();
        with_scenes(&mut snapshot, &["Screen"], 0);
        let item = full(
            &snapshot,
            &StatusItemFacts {
                last_recording: LastRecording::None,
                ..facts()
            },
        );
        assert_eq!(
            shape(&item),
            [
                "[Ready]",
                "Start recording",
                "separator",
                "Hide screen",
                "separator",
                "Open Videorc",
                "Open Notes",
                "Open Stream Manager",
                "separator",
                "Quit Videorc"
            ]
        );
        // A window this copy doesn't have.
        let item = full(&snapshot, &StatusItemFacts::default());
        assert!(entry(&item, "Open Notes").is_none());
        assert!(entry(&item, "Open Stream Manager").is_none());
        assert!(entry(&item, "Open Videorc").is_some());
    }

    #[test]
    fn save_clip_is_there_only_while_a_clip_can_be_saved() {
        let mut snapshot = set_up(running(RecordingState::Recording, false));
        for (state, there) in [
            (ReplayBufferState::Off, false),
            (ReplayBufferState::Starting, false),
            (ReplayBufferState::Error, false),
            (ReplayBufferState::On, true),
        ] {
            snapshot.clips.state = state;
            let item = full(&snapshot, &facts());
            assert_eq!(entry(&item, "Save clip").is_some(), there, "{state:?}");
        }
        // An open room's clips are the cloud's.
        snapshot.clips.state = ReplayBufferState::Off;
        let room = StatusItemFacts {
            room_open: true,
            ..facts()
        };
        assert!(entry(&full(&snapshot, &room), "Save clip").is_some());
    }

    #[test]
    fn mute_microphone_is_ticked_while_muted_wherever_that_was_pressed() {
        let mut snapshot = set_up(ready_snapshot());
        let item = full(&snapshot, &facts());
        assert!(!checked(&item, "Mute microphone"));
        assert_eq!(
            item.activate("Mute microphone"),
            Ok(StatusItemCommand::MuteMicrophone)
        );
        snapshot.settings.capture.audio.microphone_muted = true;
        let item = full(&snapshot, &facts());
        assert!(checked(&item, "Mute microphone"));
        assert_eq!(
            item.activate("Mute microphone"),
            Ok(StatusItemCommand::UnmuteMicrophone)
        );
        // While a session runs, what it applied counts, not the saved switch.
        let mut snapshot = set_up(running(RecordingState::Recording, false));
        snapshot.system_audio.applied_microphone_muted = Some(true);
        assert!(checked(&full(&snapshot, &facts()), "Mute microphone"));
        snapshot.settings.capture.audio.microphone_muted = true;
        snapshot.system_audio.applied_microphone_muted = Some(false);
        assert!(!checked(&full(&snapshot, &facts()), "Mute microphone"));
    }

    #[test]
    fn a_hidden_screen_reads_show_screen_for_that_hide() {
        let snapshot = set_up(running(RecordingState::Recording, true));
        let hidden = StatusItemFacts {
            screen: ScreenPrivacy {
                hidden: true,
                generation: 7,
                ..ScreenPrivacy::default()
            },
            ..facts()
        };
        let item = full(&snapshot, &hidden);
        assert!(entry(&item, "Hide screen").is_none());
        assert_eq!(
            item.activate("Show screen"),
            Ok(StatusItemCommand::ShowScreen)
        );
        assert_eq!(OpenedMenu::on(&item).hidden_since, Some(7));
        assert_eq!(
            OpenedMenu::on(&full(&snapshot, &facts())).hidden_since,
            None
        );
    }

    #[test]
    fn a_hide_that_would_be_refused_is_dimmed_with_the_studio_s_reason() {
        let reason = "Hide screen isn't available on this recording.";
        let mut facts = facts();
        facts.screen.unavailable = Some(reason.into());
        let snapshot = set_up(running(RecordingState::Recording, false));
        let item = full(&snapshot, &facts);
        assert_eq!(
            shape(&item)[2..5],
            [
                "separator".to_string(),
                "Hide screen (off)".into(),
                format!("[{reason}]")
            ]
        );
        // A hidden screen is never stuck behind it.
        facts.screen.hidden = true;
        assert!(full(&snapshot, &facts).activate("Show screen").is_ok());
    }

    #[test]
    fn switch_scene_lists_every_scene_in_order_with_the_one_on_stream_ticked() {
        let mut snapshot = set_up(ready_snapshot());
        let names: Vec<String> = (0..60).map(|index| format!("Scene {index}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        with_scenes(&mut snapshot, &names, 41);
        let item = full(&snapshot, &facts());
        let Some(StatusItemEntry::Scenes {
            scenes, enabled, ..
        }) = entry(&item, "Switch scene")
        else {
            panic!("no scenes: {:?}", shape(&item));
        };
        assert!(enabled);
        assert_eq!(
            scenes
                .iter()
                .map(|scene| scene.name.as_str())
                .collect::<Vec<_>>(),
            names,
            "all of them, in the Studio's order"
        );
        let ticked: Vec<&str> = scenes
            .iter()
            .filter(|scene| scene.current)
            .map(|scene| scene.id.as_str())
            .collect();
        assert_eq!(ticked, ["scene-41"]);
        // None, or only one, is nothing to switch to.
        for names in [&[][..], &["Only"][..]] {
            with_scenes(&mut snapshot, names, 0);
            assert!(entry(&full(&snapshot, &facts()), "Switch scene").is_none());
        }
    }

    #[test]
    fn show_last_recording_says_why_it_waits() {
        let snapshot = set_up(ready_snapshot());
        let tail = |last_recording| {
            let rows = shape(&full(
                &snapshot,
                &StatusItemFacts {
                    last_recording,
                    ..facts()
                },
            ));
            let from = rows.iter().position(|row| row == "Open Stream Manager");
            rows[from.unwrap() + 1..rows.len() - 2].to_vec()
        };
        assert_eq!(tail(LastRecording::None), Vec::<String>::new());
        assert_eq!(tail(LastRecording::Ready), ["Show last recording"]);
        assert_eq!(
            tail(LastRecording::Saving),
            ["Show last recording (off)", "[Saving MP4…]"]
        );
        assert_eq!(
            tail(LastRecording::Missing),
            [
                "Show last recording (off)",
                "[The local recording file is missing.]"
            ]
        );
    }

    #[test]
    fn while_videorc_reconnects_only_the_windows_and_quit_work() {
        let mut snapshot = set_up(running(RecordingState::Recording, false));
        snapshot.connection = Connection::Disconnected {
            reason: "x".to_string(),
        };
        let item = full(&snapshot, &facts());
        let on: Vec<&str> = item
            .entries
            .iter()
            .filter(|entry| entry.enabled())
            .filter_map(StatusItemEntry::title)
            .filter(|title| *title != "Stop recording")
            .collect();
        assert_eq!(
            on,
            [
                "Open Videorc",
                "Open Notes",
                "Open Stream Manager",
                "Quit Videorc"
            ]
        );
        let said = shape(&item)
            .iter()
            .filter(|row| row.contains("reconnecting"))
            .count();
        assert_eq!(said, 1, "the status line says it once: {:?}", shape(&item));
    }

    #[test]
    fn the_cloud_room_s_menu_has_the_same_actions() {
        let snapshot = set_up(ready_snapshot());
        let item = StatusItemModel::from_snapshot(
            &snapshot,
            &CloudState::default(),
            Some(&room(true, true, false)),
            false,
            now(),
        )
        .with_room_recording(Some("show-a".into()), Some(THIRD_RUN))
        .with_actions(&snapshot, &facts());
        assert_eq!(
            shape(&item),
            rows(&[&["[On air]", "Stop recording"], &ACTIONS, &DOORS])
        );
        assert_eq!(item.stop_target, Some(StopTarget::Show("show-a".into())));
    }

    // --- an open menu ---

    #[test]
    fn an_open_menu_keeps_its_rows_and_what_they_do() {
        let opened = full(&set_up(ready_snapshot()), &facts());
        // Meanwhile: live, with a note and a reason line, hidden and muted
        // elsewhere, Clips gone, the recording's file gone.
        let mut snapshot = set_up(running(RecordingState::Recording, true));
        snapshot.clips.state = ReplayBufferState::Off;
        snapshot.system_audio.applied_microphone_muted = Some(true);
        snapshot.scenes.on_stream_id = Some("scene-1".into());
        let mut later = facts();
        later.screen.hidden = true;
        later.screen.generation = 4;
        later.last_recording = LastRecording::Missing;
        let now = full(&snapshot, &later);
        assert_ne!(now.entries.len(), opened.entries.len());

        let held = opened.held_open(&now);
        assert!(opened.same_shape(&held), "nothing moves or is rebuilt");
        assert_eq!(
            shape(&held),
            rows(&[
                &["[On air · Rec 2:05]", "End livestream"],
                &[
                    "separator",
                    "Hide screen",
                    "Mute microphone",
                    "Save clip (off)",
                    "Switch scene >"
                ],
                &[
                    "separator",
                    "Open Videorc",
                    "Open Notes",
                    "Open Stream Manager",
                    "Show last recording (off)",
                    "separator",
                    "Quit Videorc"
                ]
            ])
        );
        // A click still hides and still mutes: never the opposite.
        assert_eq!(
            held.activate("Hide screen"),
            Ok(StatusItemCommand::HideScreen)
        );
        assert_eq!(
            held.activate("Mute microphone"),
            Ok(StatusItemCommand::MuteMicrophone)
        );
        assert!(!checked(&held, "Mute microphone"));
        assert_eq!(held.icon, StatusItemIcon::OnAir, "the picture follows");
        let Some(StatusItemEntry::Scenes { scenes, .. }) = entry(&held, "Switch scene") else {
            panic!("no scenes");
        };
        assert!(scenes[1].current && !scenes[0].current, "the tick follows");
        // Back as it was: everything works again.
        assert_eq!(opened.held_open(&opened), opened);
    }

    #[test]
    fn an_open_menu_s_show_screen_stays_with_its_own_hide() {
        let snapshot = set_up(ready_snapshot());
        let hidden = |generation| {
            let mut facts = facts();
            facts.screen.hidden = true;
            facts.screen.generation = generation;
            full(&snapshot, &facts)
        };
        let held = hidden(3).held_open(&hidden(5));
        assert_eq!(OpenedMenu::on(&held).hidden_since, Some(3));
        let held = full(&snapshot, &facts()).held_open(&hidden(5));
        assert_eq!(OpenedMenu::on(&held).hidden_since, None);
    }

    #[test]
    fn an_open_menu_dims_every_row_that_needs_a_connection() {
        let snapshot = set_up(ready_snapshot());
        let opened = full(&snapshot, &facts());
        // Hidden and muted elsewhere, then the connection drops.
        let mut away = snapshot.clone();
        away.settings.capture.audio.microphone_muted = true;
        away.connection = Connection::Disconnected {
            reason: "x".to_string(),
        };
        let mut later = facts();
        later.screen.hidden = true;
        let held = opened.held_open(&full(&away, &later));
        for title in [
            "Hide screen",
            "Mute microphone",
            "Save clip",
            "Switch scene",
            "Show last recording",
        ] {
            assert!(!entry(&held, title).unwrap().enabled(), "{title}");
        }
        assert_eq!(scenes_on(&held), [false, false], "the open list too");
        // The connection is back: so are they.
        let back = opened.held_open(&full(&snapshot, &later));
        assert!(entry(&back, "Hide screen").unwrap().enabled());
        assert_eq!(scenes_on(&back), [true, true]);
        // One scene left: the menu will leave the list out, so none is picked.
        let mut fewer = snapshot.clone();
        fewer.scenes.scenes.pop();
        assert_eq!(
            scenes_on(&opened.held_open(&full(&fewer, &facts()))),
            [false, false]
        );
    }

    fn scenes_on(model: &StatusItemModel) -> Vec<bool> {
        match entry(model, "Switch scene") {
            Some(StatusItemEntry::Scenes { scenes, .. }) => {
                scenes.iter().map(|scene| scene.enabled).collect()
            }
            other => panic!("no scenes: {other:?}"),
        }
    }

    #[test]
    fn an_open_menu_s_lines_go_quiet_but_keep_their_place() {
        let mut waiting = facts();
        waiting.last_recording = LastRecording::Saving;
        let opened = full(&set_up(running(RecordingState::Recording, true)), &waiting);
        let now = full(&set_up(ready_snapshot()), &facts());
        let held = opened.held_open(&now);
        assert!(opened.same_shape(&held));
        assert_eq!(shape(&held)[..3], ["[Ready]", "Start recording", "[]"]);
        let rows = shape(&held);
        assert_eq!(
            rows[rows.len() - 4..],
            ["Show last recording", "[]", "separator", "Quit Videorc"],
            "saved meanwhile: it works, and says nothing false"
        );
    }

    #[test]
    fn an_open_scene_list_keeps_its_scenes_and_dims_a_deleted_one() {
        let mut snapshot = set_up(ready_snapshot());
        with_scenes(&mut snapshot, &["A", "B", "C"], 0);
        let opened = full(&snapshot, &facts());
        // B is gone and a new one came first.
        snapshot.scenes.scenes.remove(1);
        let mut new = snapshot.scenes.scenes[0].clone();
        new.id = "scene-new".into();
        snapshot.scenes.scenes.insert(0, new);
        let held = opened.held_open(&full(&snapshot, &facts()));
        let Some(StatusItemEntry::Scenes { scenes, .. }) = entry(&held, "Switch scene") else {
            panic!("no scenes");
        };
        let read: Vec<(&str, bool)> = scenes
            .iter()
            .map(|scene| (scene.id.as_str(), scene.enabled))
            .collect();
        assert_eq!(
            read,
            [("scene-0", true), ("scene-1", false), ("scene-2", true)]
        );
    }

    // --- the newest recording ---

    fn take(id: &str, started_at: &str, overrides: serde_json::Value) -> SessionListItem {
        let mut row = serde_json::json!({
            "id": id,
            "title": id,
            "startedAt": started_at,
            "status": "completed",
            "mode": "record",
            "outputPath": format!("/tmp/{id}.mkv"),
            "healthEventCount": 0,
            "sessionLogCount": 0,
            "aiArtifactCount": 0,
            "commentCount": 0,
        });
        for (key, value) in overrides.as_object().unwrap() {
            row[key] = value.clone();
        }
        serde_json::from_value(row).unwrap()
    }

    /// The Studio's session, on the recording "live".
    fn session(state: RecordingState) -> RecordingStatus {
        RecordingStatus {
            session_id: Some("live".to_string()),
            ..status(state, false)
        }
    }

    #[test]
    fn the_last_recording_is_the_newest_finished_one_made_here() {
        use serde_json::json;
        let old = take("old", "2026-12-01T10:00:00Z", json!({}));
        let newest = |others: Vec<SessionListItem>| {
            let rows: Vec<_> = others.into_iter().chain([old.clone()]).collect();
            newest_recording(&rows, &session(RecordingState::Recording)).map(|row| row.id.clone())
        };
        let later = "2026-12-02T10:00:00Z";
        assert_eq!(newest(vec![]).as_deref(), Some("old"));
        for (why, overrides) in [
            ("newer", json!({})),
            (
                "a livestream that records",
                json!({ "mode": "record+stream" }),
            ),
            ("a Combined file", json!({ "recordingRole": "combined" })),
        ] {
            assert_eq!(
                newest(vec![take("new", later, overrides)]).as_deref(),
                Some("new"),
                "{why}"
            );
        }
        for (why, overrides) in [
            ("running", json!({ "status": "running" })),
            ("a livestream alone", json!({ "mode": "stream" })),
            ("an import", json!({ "mode": "imported" })),
            ("no file", json!({ "outputPath": null })),
            (
                "one that didn't start",
                json!({ "status": "failed", "sessionLogCount": 1 }),
            ),
            ("a copy", json!({ "derivedFromSessionId": "old" })),
            ("a clean cut", json!({ "cleanCutOfSessionId": "old" })),
            ("a Camera file", json!({ "recordingRole": "camera" })),
        ] {
            assert_eq!(
                newest(vec![take("new", later, overrides)]).as_deref(),
                Some("old"),
                "{why}"
            );
        }
        assert_eq!(
            newest(vec![take("live", later, json!({}))]).as_deref(),
            Some("old"),
            "the one being recorded is not finished"
        );
        assert!(newest_recording(&[], &session(RecordingState::Idle)).is_none());
    }

    /// The Studio's session keeps the id of the recording that just ended:
    /// that one is the newest, not one to pass over.
    #[test]
    fn a_recording_that_just_ended_is_the_last_one() {
        use serde_json::json;
        let rows = [
            take("live", "2026-12-02T10:00:00Z", json!({})),
            take("old", "2026-12-01T10:00:00Z", json!({})),
        ];
        let newest = |rows: &[SessionListItem], state| {
            newest_recording(rows, &session(state)).map(|row| row.id.clone())
        };
        for state in [RecordingState::Idle, RecordingState::Failed] {
            assert_eq!(newest(&rows, state.clone()).as_deref(), Some("live"));
            // The first recording of all.
            assert_eq!(newest(&rows[..1], state).as_deref(), Some("live"));
        }
        for state in [
            RecordingState::Starting,
            RecordingState::Recording,
            RecordingState::Streaming,
            RecordingState::Stopping,
        ] {
            assert_eq!(newest(&rows, state.clone()).as_deref(), Some("old"));
            assert_eq!(newest(&rows[..1], state), None);
        }
    }

    #[test]
    fn the_last_recording_waits_for_its_file() {
        use serde_json::json;
        let done = take("a", "2026-12-01T10:00:00Z", json!({}));
        let saving = take(
            "a",
            "2026-12-01T10:00:00Z",
            json!({ "finalizationState": "finalizing" }),
        );
        assert_eq!(last_recording(None, false), LastRecording::None);
        assert_eq!(last_recording(Some(&done), true), LastRecording::Ready);
        assert_eq!(last_recording(Some(&done), false), LastRecording::Missing);
        assert_eq!(last_recording(Some(&saving), true), LastRecording::Saving);
    }

    #[test]
    fn every_word_follows_the_copy_rules() {
        let snapshots = [
            ready_snapshot(),
            running(RecordingState::Recording, false),
            running(RecordingState::Recording, true),
            running(RecordingState::Stopping, false),
        ];
        let mut words: Vec<String> = snapshots
            .iter()
            .flat_map(|snapshot| {
                let item = model(snapshot);
                let mut words: Vec<String> = item
                    .entries
                    .iter()
                    .filter_map(|entry| entry.title().map(str::to_string))
                    .collect();
                words.push(item.label);
                words
            })
            .collect();
        words.extend(
            [
                MENU_BAR_ITEM_SETTING_LABEL,
                MENU_BAR_ITEM_SETTING_DESCRIPTION,
                OPEN_NOTES_LABEL,
                OPEN_STREAM_MANAGER_LABEL,
                SWITCH_SCENE_LABEL,
                SHOW_LAST_RECORDING_LABEL,
                LAST_RECORDING_SAVING,
                LAST_RECORDING_MISSING,
            ]
            .map(str::to_string),
        );
        for word in &words {
            assert!(!word.contains('\u{2014}'), "no em dash: {word}");
            assert!(!word.contains("..."), "one … character: {word}");
        }
        assert_eq!(SHOW_MENU_BAR_ITEM_KEY, "showMenuBarItem");
    }
}
