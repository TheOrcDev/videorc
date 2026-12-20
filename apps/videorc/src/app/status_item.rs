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

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use chrono::Utc;
use gpui::{App, AsyncApp, WeakEntity};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use videorc_app_core::desktop::status_item::{
    OpenedStop, StatusItemClick, StatusItemCommand, StatusItemModel,
};
use videorc_app_core::studio::{StopOutcome, StopTarget};
use videorc_app_core::{StartOutcome, StopOrigin};
use videorc_protocol::RecordingState;

use crate::app::exit::ExitGuard;
use crate::app::shell::until_next_clock_tick;
use crate::screens::dialogs::DialogsHost;
use crate::screens::studio::transport::{
    AppStudio, RecordOrigin, RefusalShown, start_recording_shown, talk_show_of,
};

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
    run_commands(receiver, setup.clone(), cx);
    follow(setup.studio, PlatformItem { sender }, cx);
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
    sender: UnboundedSender<StatusItemClick>,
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
fn follow<H: ItemHost + 'static>(studio: Arc<AppStudio>, host: H, cx: &mut App) {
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
                        .with_room_recording(show_id, room.recording_run),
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

/// Runs each command the menu sends, on the main thread, until the item's
/// sender is gone.
fn run_commands(mut receiver: UnboundedReceiver<StatusItemClick>, setup: Setup, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(click) = receiver.recv().await {
            let setup = setup.clone();
            cx.update(|cx| run(click, setup, cx));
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
    ShowMainWindow,
    Quit,
}

fn call_for(command: StatusItemCommand) -> MenuCall {
    match command {
        StatusItemCommand::Record => MenuCall::Start,
        StatusItemCommand::Stop => MenuCall::Stop(StopOrigin::MenuBar),
        StatusItemCommand::StopCloudRecording => MenuCall::StopCloudRecording,
        StatusItemCommand::OpenVideorc => MenuCall::ShowMainWindow,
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
/// one whose dimmed row it replaced. Pure.
fn click_means_its_row(call: MenuCall, opened: &OpenedStop, forces: bool) -> bool {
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
        MenuCall::ShowMainWindow | MenuCall::Quit => true,
    }
}

/// One command from the menu.
fn run(click: StatusItemClick, setup: Setup, cx: &mut App) {
    let StatusItemClick { command, opened } = click;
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
        MenuCall::ShowMainWindow => ExitGuard::show_main_window(cx),
        // As the App menu's Quit: deferred out of this update, and asking
        // first while on air.
        MenuCall::Quit => cx.defer(ExitGuard::request_quit),
    }
}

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
        let opened = |target: Option<&StopTarget>, offered| OpenedStop {
            target: target.cloned(),
            recording_run: None,
            offered,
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
