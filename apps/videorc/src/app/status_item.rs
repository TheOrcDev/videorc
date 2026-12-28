//! The menu bar item's GPUI side (plan 265): follows the Studio into the
//! core's model (`desktop::status_item`) and hands each change to the
//! platform (`platform::install_status_item` and friends; macOS's
//! `NSStatusItem` so far), and runs the commands its menu sends back.
//!
//! - The model is the Studio's snapshot with the talk-show room's outputs
//!   and Go Live's checks, as the Studio's transport reads them; the status
//!   line's clock is read again on each second while it pulses.
//! - Show Videorc in the menu bar (`showMenuBarItem`, on unless turned off)
//!   puts the item in and takes it out. Nothing shows until the settings
//!   have been read once, so an item turned off never flashes at launch; a
//!   reconnect keeps the last answer.
//! - Start recording is the Studio's `start_recording_for_dialog`; a refusal
//!   brings the main window forward with its start-blocked dialog, as ⌘K's
//!   does, and reads only there (no "Couldn't start" card or toast too).
//!   Before the main window's dialogs are bound it is `start_recording`, whose
//!   card and toast say it instead (`RefusalShown`). Stop
//!   asks first while on air (`StopOrigin::MenuBar`), and the question
//!   brings the main window forward so it can be answered. Quit is the exit
//!   guard's, which asks first while on air.
//! - Hide screen and Show screen are the Studio's own presses
//!   (`press_screen_privacy`), each naming what it asks for, never a toggle:
//!   a hide always hides, and a show only ends the hide its menu opened on.
//! - Open Notes and Open Stream Manager go through each window's own `show`,
//!   which keeps Notes out of a running capture, then bring the app forward
//!   once that window is on screen: the main window stays where it is.
//! - Show last recording is read from the Library's list when the connection
//!   comes up, when a session ends or its MP4 is done, and each time the menu
//!   opens. Nothing polls.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use chrono::Utc;
use gpui::{App, AppContext, AsyncApp, Context, Entity, WeakEntity, WindowHandle};
use tokio::runtime::Handle;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, watch};
use videorc_app_core::desktop::menu::WindowId;
use videorc_app_core::desktop::status_item::{
    LAST_RECORDING_SAVING, LastRecording, OpenedMenu, StatusItemClick, StatusItemCommand,
    StatusItemEvent, StatusItemFacts, StatusItemModel, last_recording, newest_recording,
};
use videorc_app_core::library::view::is_finalizing;
use videorc_app_core::notices::{NoticeCommand, SESSION_LIST_PAGE_LIMIT, ToastRequest};
use videorc_app_core::studio::clips::DEFAULT_CLIP_SECONDS;
use videorc_app_core::studio::scene_on_stream::{HeardScreenPrivacy, screen_privacy_outcome};
use videorc_app_core::studio::screen_privacy_press::ScreenPrivacyPress;
use videorc_app_core::studio::{MicrophoneMode, StopOutcome, StopTarget};
use videorc_app_core::{BackendEvent, StartOutcome, StopOrigin};
use videorc_protocol::{
    RecordingFinalizationState, RecordingState, ScreenPrivacy, SessionListItem, SessionListPage,
};

use crate::app::exit::ExitGuard;
use crate::app::menus::window_enabled;
use crate::app::shell::until_next_clock_tick;
use crate::screens::dialogs::DialogsHost;
use crate::screens::library::files::Files;
use crate::screens::screen_privacy::{self, ShowsScreenPrivacy};
use crate::screens::studio::transport::{
    AppStudio, RecordOrigin, RefusalShown, start_recording_shown, talk_show_of,
};
use crate::screens::{notes, stream_manager};

/// The main window's dialogs, once it has them: a refused start shows its
/// reason there.
pub type DialogsSlot = Rc<RefCell<Option<WeakEntity<DialogsHost>>>>;

/// What the item drives.
#[derive(Clone)]
pub struct Setup {
    pub studio: Arc<AppStudio>,
    /// The core's runtime, where every Studio call runs.
    pub runtime: Handle,
    pub dialogs: DialogsSlot,
    /// Names a recording's file, for Show last recording.
    pub files: Arc<Files>,
}

/// Hide screen's state for the menu, heard as every other view hears it.
struct MenuPrivacy {
    heard: HeardScreenPrivacy,
    now: watch::Sender<ScreenPrivacy>,
    _follow: Option<gpui::Task<()>>,
}

impl ShowsScreenPrivacy for MenuPrivacy {
    fn heard_privacy(&mut self) -> &mut HeardScreenPrivacy {
        &mut self.heard
    }

    fn privacy_moved(&mut self, _cx: &mut Context<Self>) {
        self.now.send_replace(self.heard.now().clone());
    }
}

/// What the menu shows past the Studio's snapshot, and who keeps it.
struct Extras {
    privacy: watch::Receiver<ScreenPrivacy>,
    last_recording: watch::Receiver<LastRecording>,
}

/// Starts following the Studio into the menu bar and running its menu's
/// commands. Call once, after the main window opened. Off a platform with
/// a menu bar item (`settings_page::menu_bar_item_supported`), nothing
/// starts.
pub fn install(setup: Setup, cx: &mut App) {
    if !videorc_app_core::settings_page::menu_bar_item_supported(
        crate::app::hotkeys::node_platform(),
    ) {
        return;
    }
    let (sender, receiver) = unbounded_channel();
    let (hidden, privacy_now) = watch::channel(ScreenPrivacy::default());
    let privacy = cx.new(|cx| {
        let mut view = MenuPrivacy {
            heard: HeardScreenPrivacy::default(),
            now: hidden,
            _follow: None,
        };
        let (studio, runtime) = (setup.studio.clone(), setup.runtime.clone());
        view._follow = Some(screen_privacy::watch(&mut view, studio, runtime, cx));
        view
    });
    let look = Arc::new(Notify::new());
    let last_recording = follow_last_recording(&setup, look.clone());
    run_events(receiver, setup.clone(), privacy, look, cx);
    let extras = Extras {
        privacy: privacy_now,
        last_recording,
    };
    follow(setup.studio, extras, PlatformItem { sender }, cx);
}

/// The menu bar item as the follower sees it, so its rules are tested
/// without AppKit.
pub trait ItemHost {
    /// Puts the item in the menu bar; false when it could not.
    fn install(&mut self) -> bool;
    fn update(&mut self, model: &StatusItemModel);
    fn remove(&mut self);
}

/// The platform's item.
struct PlatformItem {
    sender: UnboundedSender<StatusItemEvent>,
}

impl ItemHost for PlatformItem {
    fn install(&mut self) -> bool {
        crate::platform::install_status_item(self.sender.clone())
    }

    fn update(&mut self, model: &StatusItemModel) {
        crate::platform::update_status_item(model);
    }

    fn remove(&mut self) {
        crate::platform::remove_status_item();
    }
}

/// One reading of what the item should be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// The Studio's settings have been read (`settings.hydrated`).
    pub hydrated: bool,
    /// `StudioSettings::show_menu_bar_item`, meaningful once hydrated.
    pub show: bool,
    pub model: StatusItemModel,
}

/// What the app last handed the platform, and the rules for the next
/// reading: install on the setting, remove off it, push only a changed
/// model.
pub struct Follower<H: ItemHost> {
    host: H,
    /// The setting as last read from hydrated settings; `None` until then.
    wanted: Option<bool>,
    installed: bool,
    /// The platform refused the item; not asked again until the setting is
    /// turned off and on.
    refused: bool,
    shown: Option<StatusItemModel>,
}

impl<H: ItemHost> Follower<H> {
    pub fn new(host: H) -> Self {
        Self {
            host,
            wanted: None,
            installed: false,
            refused: false,
            shown: None,
        }
    }

    pub fn apply(&mut self, reading: Reading) {
        if reading.hydrated {
            self.wanted = Some(reading.show);
        }
        if self.wanted != Some(true) {
            self.refused = false;
            if self.installed {
                self.host.remove();
                self.installed = false;
                self.shown = None;
            }
            return;
        }
        if !self.installed {
            if self.refused {
                return;
            }
            if !self.host.install() {
                self.refused = true;
                eprintln!("[videorc-app] The menu bar item could not be added to the menu bar.");
                return;
            }
            self.installed = true;
            self.shown = None;
        }
        if self.shown.as_ref() != Some(&reading.model) {
            self.host.update(&reading.model);
            self.shown = Some(reading.model);
        }
    }
}

/// Follows the Studio, the talk-show room and Go Live's checks until the
/// Studio's channels close, and the status line's clock on each second
/// while it pulses.
fn follow<H: ItemHost + 'static>(
    studio: Arc<AppStudio>,
    mut extras: Extras,
    host: H,
    cx: &mut App,
) {
    let mut snapshots = studio.watch();
    let mut cloud = studio.cloud();
    let mut go_live = studio.go_live();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut follower = Follower::new(host);
        loop {
            let now = Utc::now();
            let (reading, started_at) = {
                let snapshot = snapshots.borrow_and_update();
                let cloud_state = cloud.borrow_and_update();
                let room = talk_show_of(&cloud_state);
                let talk_show = room.transport_outputs();
                let show_id = cloud_state
                    .status
                    .as_ref()
                    .and_then(|status| status.show.as_ref())
                    .map(|show| show.id.clone())
                    .filter(|id| !id.is_empty());
                let go_live_pending = go_live.borrow_and_update().pending;
                let facts = StatusItemFacts {
                    screen: extras.privacy.borrow_and_update().clone(),
                    last_recording: *extras.last_recording.borrow_and_update(),
                    notes: window_enabled(WindowId::Notes),
                    stream_manager: window_enabled(WindowId::StreamManager),
                    room_open: talk_show.is_some(),
                };
                (
                    Reading {
                        hydrated: snapshot.settings.hydrated,
                        show: snapshot.settings.studio.show_menu_bar_item(),
                        model: StatusItemModel::from_snapshot(
                            &snapshot,
                            &cloud_state,
                            talk_show.as_ref(),
                            go_live_pending,
                            now,
                        )
                        .with_room_recording(show_id, room.recording_run)
                        .with_actions(&snapshot, &facts),
                    },
                    snapshot.session.status.started_at.clone(),
                )
            };
            let tick = reading
                .model
                .pulse
                .then(|| until_next_clock_tick(started_at.as_deref(), now));
            // On the foreground thread with no `App` borrowed: the AppKit
            // calls never re-enter GPUI.
            follower.apply(reading);
            let executor = cx.background_executor().clone();
            let clock = async move {
                match tick {
                    Some(wait) => executor.timer(wait).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                changed = snapshots.changed() => if changed.is_err() { break },
                changed = cloud.changed() => if changed.is_err() { break },
                changed = go_live.changed() => if changed.is_err() { break },
                changed = extras.privacy.changed() => if changed.is_err() { break },
                changed = extras.last_recording.changed() => if changed.is_err() { break },
                () = clock => {}
            }
        }
        // The Studio's channels close only as the app goes: the item leaves
        // with the process, never through a removal that would forget its
        // ⌘-drag position (plan 265).
        drop(follower);
    })
    .detach();
}

/// The Library's rows, newest first: its first page.
async fn sessions(studio: &AppStudio) -> Result<Vec<SessionListItem>, String> {
    let page = studio
        .backend()
        .request(
            "sessions.list",
            serde_json::json!({ "limit": SESSION_LIST_PAGE_LIMIT }),
        )
        .await
        .map_err(|error| error.message)?;
    serde_json::from_value::<SessionListPage>(page)
        .map(|page| page.items)
        .map_err(|error| error.to_string())
}

/// The newest finished recording, and its file while it is there. An error
/// when the Library did not answer.
async fn find_last_recording(
    studio: &AppStudio,
    files: &Files,
) -> Result<(LastRecording, Option<PathBuf>), String> {
    let sessions = sessions(studio).await?;
    let status = studio.snapshot().session.status;
    let newest = newest_recording(&sessions, &status);
    let path = match newest {
        // Until its MP4 is saved the file it would name is not the one to
        // show.
        Some(session) if !is_finalizing(session) => files.path(&session.id).await.ok(),
        _ => None,
    };
    Ok((last_recording(newest, path.is_some()), path))
}

/// Whether `event` can change which recording is the newest finished one, or
/// whether its file is ready. A saving MP4's progress past its start can't.
fn moves_last_recording(event: &BackendEvent) -> bool {
    match event {
        BackendEvent::Ready(_)
        | BackendEvent::EventsLagged(_)
        | BackendEvent::ClientLagged { .. } => true,
        BackendEvent::RecordingStatus(status) => {
            matches!(status.state, RecordingState::Idle | RecordingState::Failed)
        }
        BackendEvent::RecordingFinalization(finalization) => {
            finalization.state != RecordingFinalizationState::Finalizing
                || finalization.progress_percent.unwrap_or(0) == 0
        }
        _ => false,
    }
}

/// Reads the last recording on each event that can move it and each `look`
/// (the menu opened). A read that fails keeps the last answer.
fn follow_last_recording(setup: &Setup, look: Arc<Notify>) -> watch::Receiver<LastRecording> {
    let (sender, receiver) = watch::channel(LastRecording::None);
    let events = setup.studio.backend().subscribe();
    let kick = look.clone();
    setup.runtime.spawn(async move {
        let mut events = events;
        loop {
            match events.recv().await {
                Ok(event) if !moves_last_recording(&event) => {}
                Ok(_) | Err(RecvError::Lagged(_)) => kick.notify_one(),
                Err(RecvError::Closed) => break,
            }
        }
    });
    let studio = setup.studio.clone();
    let files = setup.files.clone();
    // The connection may be up already.
    look.notify_one();
    setup.runtime.spawn(async move {
        loop {
            tokio::select! {
                () = look.notified() => {}
                () = sender.closed() => break,
            }
            if let Ok((now, _)) = find_last_recording(&studio, &files).await {
                sender.send_if_modified(|last| std::mem::replace(last, now) != now);
            }
        }
    });
    receiver
}

/// Runs each event the menu sends, on the main thread, until the item's
/// sender is gone.
fn run_events(
    mut receiver: UnboundedReceiver<StatusItemEvent>,
    setup: Setup,
    privacy: Entity<MenuPrivacy>,
    look: Arc<Notify>,
    cx: &mut App,
) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(event) = receiver.recv().await {
            match event {
                StatusItemEvent::Opened => look.notify_one(),
                // With no `App` borrowed, as the follower's own updates.
                StatusItemEvent::Closed => crate::platform::settle_status_item(),
                StatusItemEvent::Click(click) => {
                    let setup = setup.clone();
                    let privacy = privacy.clone();
                    cx.update(|cx| run(click, setup, privacy, cx));
                }
            }
        }
    })
    .detach();
}

/// What a menu command does, apart from how it is run, so the mapping (above
/// all the Stop origin that makes End livestream ask first) is pinned by a
/// test. Pure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuCall {
    Start,
    Stop(StopOrigin),
    StopCloudRecording,
    /// Hide screen: at once, whatever the state is by now.
    HideScreen,
    /// Show screen, for the hide the menu opened on only.
    ShowScreen,
    /// Mute or unmute by name, never a toggle.
    Microphone(MicrophoneMode),
    /// Save clip, of the shortcut's length.
    SaveClip(u32),
    SwitchScene,
    ShowMainWindow,
    ShowNotes,
    ShowStreamManager,
    ShowLastRecording,
    Quit,
}

fn call_for(command: StatusItemCommand) -> MenuCall {
    match command {
        StatusItemCommand::Record => MenuCall::Start,
        StatusItemCommand::Stop => MenuCall::Stop(StopOrigin::MenuBar),
        StatusItemCommand::StopCloudRecording => MenuCall::StopCloudRecording,
        StatusItemCommand::HideScreen => MenuCall::HideScreen,
        StatusItemCommand::ShowScreen => MenuCall::ShowScreen,
        StatusItemCommand::MuteMicrophone => MenuCall::Microphone(MicrophoneMode::Mute),
        StatusItemCommand::UnmuteMicrophone => MenuCall::Microphone(MicrophoneMode::Unmute),
        StatusItemCommand::SaveClip => MenuCall::SaveClip(DEFAULT_CLIP_SECONDS),
        StatusItemCommand::SwitchScene => MenuCall::SwitchScene,
        StatusItemCommand::OpenVideorc => MenuCall::ShowMainWindow,
        StatusItemCommand::OpenNotes => MenuCall::ShowNotes,
        StatusItemCommand::OpenStreamManager => MenuCall::ShowStreamManager,
        StatusItemCommand::ShowLastRecording => MenuCall::ShowLastRecording,
        StatusItemCommand::Quit => MenuCall::Quit,
    }
}

/// Whether a click still means its row: a menu opened on one kind of row can
/// show another under the pointer by the click. Start recording is never for
/// a person who opened it to stop something, a Stop never for one who opened
/// it on Start recording, Stop never for the room's recording, nor the room's
/// Stop recording for a local session or a show the menu did not name. Which
/// session a Stop is for is the Studio's to check. `forces` is a Stop that is
/// a Force stop by now: only for a menu that opened with a stop on offer, not
/// one whose dimmed row it replaced. Show screen needs the hide its menu
/// opened on, and the Studio ends only that one. Every other row names what it
/// does and keeps its place while the menu is open. Pure.
fn click_means_its_row(call: MenuCall, opened: &OpenedMenu, forces: bool) -> bool {
    match call {
        MenuCall::Start => !opened.offered,
        MenuCall::Stop(_) => {
            (opened.offered || !forces)
                && matches!(
                    opened.target,
                    Some(StopTarget::Session(_) | StopTarget::Start(_))
                )
        }
        MenuCall::StopCloudRecording => matches!(opened.target, Some(StopTarget::Show(_))),
        MenuCall::ShowScreen => opened.hidden_since.is_some(),
        MenuCall::HideScreen
        | MenuCall::Microphone(_)
        | MenuCall::SaveClip(_)
        | MenuCall::SwitchScene
        | MenuCall::ShowMainWindow
        | MenuCall::ShowNotes
        | MenuCall::ShowStreamManager
        | MenuCall::ShowLastRecording
        | MenuCall::Quit => true,
    }
}

/// One command from the menu.
fn run(click: StatusItemClick, setup: Setup, privacy: Entity<MenuPrivacy>, cx: &mut App) {
    let StatusItemClick {
        command,
        opened,
        scene,
    } = click;
    let call = call_for(command);
    let forces = setup.studio.snapshot().session.status.state == RecordingState::Stopping;
    if !click_means_its_row(call, &opened, forces) {
        eprintln!(
            "[videorc-app] {}: the menu bar's row changed before the click; ignored",
            command.as_str()
        );
        return;
    }
    match call {
        MenuCall::Start => {
            let studio = setup.studio.clone();
            let bound = setup
                .dialogs
                .borrow()
                .as_ref()
                .and_then(WeakEntity::upgrade)
                .is_some();
            let shown = RefusalShown::with_dialog(bound);
            let job = setup
                .runtime
                .spawn(async move { start_recording_shown(&studio, shown).await });
            let dialogs = setup.dialogs.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                let Ok(outcome) = job.await else {
                    return;
                };
                eprintln!(
                    "[videorc-app] Record: {outcome:?} (from {})",
                    RecordOrigin::MenuBar
                );
                if let StartOutcome::Refused { message } = outcome {
                    cx.update(|cx| show_start_blocked(message, &dialogs, cx));
                }
            })
            .detach();
        }
        MenuCall::Stop(origin) => {
            let studio = setup.studio.clone();
            // Only what the menu showed: the Studio never stops one begun
            // since.
            let job = setup
                .runtime
                .spawn(async move { studio.request_stop_of(origin, opened.target).await });
            cx.spawn(async move |cx: &mut AsyncApp| {
                let Ok(outcome) = job.await else {
                    return;
                };
                eprintln!("[videorc-app] {}", stop_log_line(&outcome));
                if brings_window_forward(&outcome) {
                    // The End livestream question is the main window's.
                    cx.update(ExitGuard::show_main_window);
                }
            })
            .detach();
        }
        MenuCall::StopCloudRecording => {
            let show = match opened.target {
                Some(StopTarget::Show(show)) => Some(show),
                _ => None,
            };
            let run = opened.recording_run;
            let studio = setup.studio.clone();
            setup.runtime.spawn(async move {
                // Only the recording the menu showed: never one begun since.
                let stopped = studio.stop_cloud_recording_of(show, run).await;
                eprintln!(
                    "[videorc-app] Stop cloud recording: stopped={stopped} (from the menu bar)"
                );
            });
        }
        MenuCall::HideScreen => {
            press_screen(ScreenPrivacyPress::hidden(true), setup, privacy, cx);
        }
        MenuCall::ShowScreen => {
            // Checked with the engine as the press's turn comes: this app's
            // own reading can be behind a hide made just now.
            if let Some(generation) = opened.hidden_since {
                let press = ScreenPrivacyPress::ShowGeneration(generation);
                press_screen(press, setup, privacy, cx);
            }
        }
        MenuCall::Microphone(mode) => {
            let studio = setup.studio.clone();
            setup.runtime.spawn(async move {
                let done = studio.set_microphone_muted(mode).await;
                eprintln!("[videorc-app] Microphone: {mode:?} done={done} (from the menu bar)");
            });
        }
        MenuCall::SaveClip(seconds) => {
            let studio = setup.studio.clone();
            setup.runtime.spawn(async move {
                // Its answers are the Studio's own notices.
                studio.mark_clip(Some(seconds)).await;
            });
        }
        MenuCall::SwitchScene => {
            let on_stream = setup.studio.snapshot().scenes.on_stream_id;
            // The ticked scene is on stream already: applying it again would
            // drop changes not saved into it.
            if let Some(id) = scene.filter(|id| on_stream.as_ref() != Some(id)) {
                let studio = setup.studio.clone();
                setup.runtime.spawn(async move {
                    studio.apply_saved_scene_by_id(&id).await;
                });
            }
        }
        MenuCall::ShowMainWindow => ExitGuard::show_main_window(cx),
        MenuCall::ShowNotes => {
            notes::window::show(cx);
            front(notes::window::view(cx), cx);
        }
        MenuCall::ShowStreamManager => {
            stream_manager::window::show(cx);
            front(stream_manager::window::view(cx), cx);
        }
        MenuCall::ShowLastRecording => show_last_recording(setup, cx),
        // As the App menu's Quit: deferred out of this update, and asking
        // first while on air.
        MenuCall::Quit => cx.defer(ExitGuard::request_quit),
    }
}

/// Hide screen or Show screen, answered as the Studio's button is: a refused
/// hide says why, success is silent.
fn press_screen(
    press: ScreenPrivacyPress,
    setup: Setup,
    privacy: Entity<MenuPrivacy>,
    cx: &mut App,
) {
    let studio = setup.studio.clone();
    let turn = studio.screen_privacy_turn();
    let job = setup
        .runtime
        .spawn(async move { studio.press_screen_privacy(turn, press).await });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let Ok(answer) = job.await else {
            return;
        };
        let hiding = matches!(press, ScreenPrivacyPress::Hide(_));
        let outcome = screen_privacy_outcome(hiding, answer);
        if let Some(notice) = outcome.notice {
            setup.studio.post_press_answers(vec![notice]);
        }
        if let Some(now) = outcome.privacy {
            privacy.update(cx, |view, cx| screen_privacy::answered(view, now, cx));
        }
    })
    .detach();
}

/// Brings `window`, just shown, and the app forward: the click came from
/// another app. AppKit raises the key window with the app, so this waits
/// until `window` is on screen (Notes can open off screen until the capture
/// leaves it out) or the main window would come up instead.
fn front<V: gpui::Render>(window: Option<WindowHandle<V>>, cx: &mut App) {
    let Some(window) = window else {
        return;
    };
    if front_now(window, cx) != Front::Waiting {
        return;
    }
    let Ok(view) = window.entity(cx) else {
        return;
    };
    // Its view says so when it comes on screen.
    let waiting = Rc::new(RefCell::new(None));
    let done = waiting.clone();
    let subscription = cx.observe(&view, move |_, cx| {
        let done = done.clone();
        // After the window's own `activate_window`, which is queued too.
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.update(|cx| {
                if done.borrow().is_some() && front_now(window, cx) != Front::Waiting {
                    done.borrow_mut().take();
                }
            });
        })
        .detach();
    });
    *waiting.borrow_mut() = Some(subscription);
}

/// What became of a window to bring forward.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Front {
    Shown,
    /// Still held off screen.
    Waiting,
    /// Closed before it came up: the app stays where it is.
    Gone,
}

fn front_now<V: gpui::Render>(window: WindowHandle<V>, cx: &mut App) -> Front {
    let front = window
        .update(cx, |_, window, _| {
            if !crate::platform::unminimized_on_screen(window) {
                return Front::Waiting;
            }
            window.activate_window();
            Front::Shown
        })
        .unwrap_or(Front::Gone);
    if front == Front::Shown {
        // Queued behind `activate_window`, so that window is the key one.
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.update(|cx| crate::platform::activate_with_key_window(cx));
        })
        .detach();
    }
    front
}

/// Show last recording: the newest finished one as the click lands, in the
/// file manager.
fn show_last_recording(setup: Setup, cx: &mut App) {
    let studio = setup.studio.clone();
    let files = setup.files.clone();
    let job = setup
        .runtime
        .spawn(async move { find_last_recording(&studio, &files).await });
    cx.spawn(async move |cx: &mut AsyncApp| match job.await {
        Ok(Ok((LastRecording::Ready, Some(path)))) => cx.update(|cx| cx.reveal_path(&path)),
        // Stopped since the menu opened.
        Ok(Ok((LastRecording::Saving, _))) => {
            setup.studio.post_press_answers(vec![NoticeCommand::Show(
                ToastRequest::info(LAST_RECORDING_SAVING).finish(),
            )]);
        }
        other => {
            let found = other.map(|found| found.map(|(last, _)| last));
            eprintln!("[videorc-app] Show last recording: {found:?} (from the menu bar)");
            setup.studio.post_press_answers(vec![NoticeCommand::Show(
                ToastRequest::warning(COULDNT_OPEN_RECORDING).finish(),
            )]);
        }
    })
    .detach();
}

/// The Library's words when a recording's file doesn't open.
const COULDNT_OPEN_RECORDING: &str = "Couldn't open the recording.";

/// A stop that waits on the End livestream question needs the main window
/// in front; one that stopped (or armed) does not.
fn brings_window_forward(outcome: &StopOutcome) -> bool {
    matches!(outcome, StopOutcome::Confirm(_))
}

/// The log line for a menu bar Stop: a stale one (the session the menu showed
/// had ended by the click) says it was ignored, never that it stopped.
fn stop_log_line(outcome: &StopOutcome) -> String {
    match outcome {
        StopOutcome::Stale => {
            "Stop: ignored, what the menu showed had already ended (from the menu bar)".to_string()
        }
        outcome => format!("Stop: {outcome:?} (from the menu bar)"),
    }
}

/// A refused start, as ⌘K shows it: the main window, and its reason in the
/// start-blocked dialog.
fn show_start_blocked(message: String, dialogs: &DialogsSlot, cx: &mut App) {
    ExitGuard::show_main_window(cx);
    let host = dialogs.borrow().as_ref().and_then(WeakEntity::upgrade);
    match host {
        Some(host) => host.update(cx, |dialogs, cx| dialogs.queue_start_blocked(message, cx)),
        None => eprintln!("[videorc-app] Record refused (from the menu bar): {message}"),
    }
}

#[cfg(test)]
mod tests {
    use videorc_app_core::desktop::status_item::{StatusItemEntry, StatusItemIcon};
    use videorc_app_core::studio::session::{StopConfirmation, StopDecision, stop_decision};

    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Call {
        Install,
        Update(StatusItemModel),
        Remove,
    }

    #[derive(Default)]
    struct FakeHost {
        calls: Vec<Call>,
        refuse: bool,
    }

    impl ItemHost for FakeHost {
        fn install(&mut self) -> bool {
            self.calls.push(Call::Install);
            !self.refuse
        }
        fn update(&mut self, model: &StatusItemModel) {
            self.calls.push(Call::Update(model.clone()));
        }
        fn remove(&mut self) {
            self.calls.push(Call::Remove);
        }
    }

    fn model(word: &str) -> StatusItemModel {
        StatusItemModel {
            icon: StatusItemIcon::Idle,
            label: format!("Videorc, {word}"),
            entries: vec![StatusItemEntry::Line {
                title: word.to_string(),
            }],
            pulse: false,
            stop_target: None,
            recording_run: None,
            offers_stop: false,
            hidden_since: None,
        }
    }

    fn reading(hydrated: bool, show: bool, word: &str) -> Reading {
        Reading {
            hydrated,
            show,
            model: model(word),
        }
    }

    fn calls(follower: &mut Follower<FakeHost>) -> Vec<Call> {
        std::mem::take(&mut follower.host.calls)
    }

    #[test]
    fn nothing_shows_until_the_settings_have_been_read() {
        let mut follower = Follower::new(FakeHost::default());
        // `show` defaults to on, but an install turned off must not flash.
        follower.apply(reading(false, true, "Connecting…"));
        assert_eq!(calls(&mut follower), []);
        follower.apply(reading(true, true, "Ready"));
        assert_eq!(
            calls(&mut follower),
            [Call::Install, Call::Update(model("Ready"))]
        );
    }

    #[test]
    fn an_item_turned_off_never_shows_and_comes_back_when_turned_on() {
        let mut follower = Follower::new(FakeHost::default());
        follower.apply(reading(true, false, "Ready"));
        assert_eq!(calls(&mut follower), []);
        follower.apply(reading(true, true, "Ready"));
        assert_eq!(
            calls(&mut follower),
            [Call::Install, Call::Update(model("Ready"))]
        );
        follower.apply(reading(true, false, "Ready"));
        assert_eq!(calls(&mut follower), [Call::Remove]);
        // Back on: the whole model again, on a fresh item.
        follower.apply(reading(true, true, "Ready"));
        assert_eq!(
            calls(&mut follower),
            [Call::Install, Call::Update(model("Ready"))]
        );
    }

    #[test]
    fn only_a_changed_model_reaches_the_platform() {
        let mut follower = Follower::new(FakeHost::default());
        follower.apply(reading(true, true, "Ready"));
        calls(&mut follower);
        follower.apply(reading(true, true, "Ready"));
        assert_eq!(calls(&mut follower), [], "an unchanged reading");
        follower.apply(reading(true, true, "Recording 0:01"));
        assert_eq!(
            calls(&mut follower),
            [Call::Update(model("Recording 0:01"))]
        );
    }

    #[test]
    fn a_reconnect_keeps_the_last_answer() {
        let mut follower = Follower::new(FakeHost::default());
        follower.apply(reading(true, true, "Ready"));
        calls(&mut follower);
        // The settings read again after a reconnect: the item stays, and
        // says so.
        follower.apply(reading(false, true, "Videorc is reconnecting…"));
        assert_eq!(
            calls(&mut follower),
            [Call::Update(model("Videorc is reconnecting…"))]
        );
        let mut off = Follower::new(FakeHost::default());
        off.apply(reading(true, false, "Ready"));
        off.apply(reading(false, true, "Videorc is reconnecting…"));
        assert_eq!(calls(&mut off), [], "still off while unread");
    }

    #[test]
    fn a_refused_item_is_asked_again_only_after_the_switch_turns_again() {
        let mut follower = Follower::new(FakeHost {
            refuse: true,
            ..FakeHost::default()
        });
        follower.apply(reading(true, true, "Ready"));
        follower.apply(reading(true, true, "Recording 0:01"));
        assert_eq!(calls(&mut follower), [Call::Install], "asked once");
        follower.apply(reading(true, false, "Ready"));
        follower.apply(reading(true, true, "Ready"));
        assert_eq!(calls(&mut follower), [Call::Install], "asked again");
    }

    #[test]
    fn only_the_end_livestream_question_brings_the_window_forward() {
        assert!(!brings_window_forward(&StopOutcome::Stopped(true)));
        assert!(!brings_window_forward(&StopOutcome::Stopped(false)));
        assert!(!brings_window_forward(&StopOutcome::Armed));
        assert!(!brings_window_forward(&StopOutcome::Stale));
        assert!(brings_window_forward(&StopOutcome::Confirm(
            StopConfirmation {
                origin: StopOrigin::MenuBar,
                session_id: Some("live".into()),
                platforms: vec!["YouTube".into()],
                also_records: true,
            }
        )));
    }

    #[test]
    fn a_stale_stop_logs_as_ignored() {
        let line = stop_log_line(&StopOutcome::Stale);
        assert!(line.starts_with("Stop: ignored"), "{line}");
        assert!(!line.contains("Stopped"), "{line}");
        assert_eq!(
            stop_log_line(&StopOutcome::Stopped(true)),
            "Stop: Stopped(true) (from the menu bar)"
        );
    }

    #[test]
    fn each_menu_command_maps_to_its_studio_call() {
        assert_eq!(call_for(StatusItemCommand::Record), MenuCall::Start);
        assert_eq!(
            call_for(StatusItemCommand::Stop),
            MenuCall::Stop(StopOrigin::MenuBar)
        );
        assert_eq!(
            call_for(StatusItemCommand::StopCloudRecording),
            MenuCall::StopCloudRecording
        );
        assert_eq!(
            call_for(StatusItemCommand::OpenVideorc),
            MenuCall::ShowMainWindow
        );
        assert_eq!(call_for(StatusItemCommand::Quit), MenuCall::Quit);
    }

    #[test]
    fn a_click_on_a_row_that_changed_under_the_pointer_does_nothing() {
        let session = StopTarget::Session("a".into());
        let start = StopTarget::Start(1);
        let show = StopTarget::Show("show-a".into());
        let opened = |target: Option<&StopTarget>, offered| OpenedMenu {
            target: target.cloned(),
            recording_run: None,
            offered,
            hidden_since: None,
        };
        let targets = [None, Some(&session), Some(&start), Some(&show)];
        let means = |call| {
            targets
                .map(|target| click_means_its_row(call, &opened(target, target.is_some()), false))
        };
        assert_eq!(means(MenuCall::Start), [true, false, false, false]);
        // Opened on a dimmed "Stopping…" or "Starting…": the Start recording
        // that follows is what the person waited for.
        for target in [&session, &start, &show] {
            assert!(click_means_its_row(
                MenuCall::Start,
                &opened(Some(target), false),
                false
            ));
        }
        // So is the Stop a failed stop brings back, but never a Force stop,
        // which is for a menu that opened with a stop on offer.
        let stop = MenuCall::Stop(StopOrigin::MenuBar);
        for target in [&session, &start] {
            assert!(click_means_its_row(
                stop,
                &opened(Some(target), false),
                false
            ));
            assert!(!click_means_its_row(
                stop,
                &opened(Some(target), false),
                true
            ));
            assert!(click_means_its_row(stop, &opened(Some(target), true), true));
        }
        assert!(click_means_its_row(
            MenuCall::StopCloudRecording,
            &opened(Some(&show), false),
            true
        ));
        assert_eq!(
            means(MenuCall::Stop(StopOrigin::MenuBar)),
            [false, true, true, false],
            "opened on Start recording, it stops nothing"
        );
        assert_eq!(
            means(MenuCall::StopCloudRecording),
            [false, false, false, true]
        );
        assert_eq!(means(MenuCall::ShowMainWindow), [true; 4]);
        assert_eq!(means(MenuCall::Quit), [true; 4]);
    }

    #[test]
    fn every_quick_action_names_what_it_does_never_a_toggle() {
        use StatusItemCommand as C;
        for (command, call) in [
            (C::HideScreen, MenuCall::HideScreen),
            (C::ShowScreen, MenuCall::ShowScreen),
            (
                C::MuteMicrophone,
                MenuCall::Microphone(MicrophoneMode::Mute),
            ),
            (
                C::UnmuteMicrophone,
                MenuCall::Microphone(MicrophoneMode::Unmute),
            ),
            // The shortcut's 30 seconds.
            (C::SaveClip, MenuCall::SaveClip(30)),
            (C::SwitchScene, MenuCall::SwitchScene),
            (C::OpenNotes, MenuCall::ShowNotes),
            (C::OpenStreamManager, MenuCall::ShowStreamManager),
            (C::ShowLastRecording, MenuCall::ShowLastRecording),
        ] {
            assert_eq!(call_for(command), call);
        }
    }

    #[test]
    fn show_screen_needs_a_menu_that_opened_on_a_hide() {
        let opened = |hidden_since| OpenedMenu {
            hidden_since,
            ..OpenedMenu::default()
        };
        let means = |call, hidden| click_means_its_row(call, &opened(hidden), false);
        assert!(means(MenuCall::ShowScreen, Some(3)));
        assert!(!means(MenuCall::ShowScreen, None));
        // A hide always runs.
        assert!(means(MenuCall::HideScreen, None));
        assert!(means(MenuCall::HideScreen, Some(3)));
    }

    #[test]
    fn only_an_end_or_a_finished_file_reads_the_last_recording_again() {
        use serde_json::json;
        let status = |state: &str| {
            let mut status = videorc_app_core::studio::session::initial_status();
            status.state = serde_json::from_value(json!(state)).unwrap();
            BackendEvent::RecordingStatus(Box::new(status))
        };
        assert!(moves_last_recording(&status("idle")));
        assert!(moves_last_recording(&status("failed")));
        assert!(!moves_last_recording(&status("recording")));
        let finalization = |state: &str, percent: u8| {
            BackendEvent::RecordingFinalization(Box::new(
                serde_json::from_value(
                    json!({ "sessionId": "a", "state": state, "progressPercent": percent, "updatedAt": "" }),
                )
                .unwrap(),
            ))
        };
        assert!(moves_last_recording(&finalization("finalizing", 0)));
        assert!(moves_last_recording(&finalization("finalized", 100)));
        assert!(moves_last_recording(&finalization("failed", 40)));
        assert!(!moves_last_recording(&finalization("finalizing", 40)));
        assert!(!moves_last_recording(&BackendEvent::Untyped {
            event: "preview.frameReady".into(),
            payload: serde_json::Value::Null,
        }));
    }

    #[test]
    fn the_menu_s_stop_asks_before_ending_a_livestream() {
        // The origin the menu's Stop carries is one that asks while live:
        // End livestream never ends a stream silently or only arms it.
        let MenuCall::Stop(origin) = call_for(StatusItemCommand::Stop) else {
            panic!("Stop is not a stop");
        };
        let now = std::time::Instant::now();
        assert_eq!(
            stop_decision(origin, true, None, now),
            StopDecision::Confirm
        );
        assert_eq!(
            stop_decision(origin, true, Some(now), now),
            StopDecision::Confirm
        );
        assert_eq!(stop_decision(origin, false, None, now), StopDecision::Stop);
    }

    #[test]
    fn a_record_from_the_menu_bar_names_it_in_the_log() {
        assert_eq!(RecordOrigin::MenuBar.to_string(), "the menu bar");
    }
}
