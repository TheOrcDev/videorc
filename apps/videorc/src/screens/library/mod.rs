//! Library projects app-core's list and action gates. The backend owns files,
//! pagination and finalization; this entity owns only the window's choices.
mod actions;
mod cloud;
mod cloud_archive;
mod cloud_iso;
mod cloud_markers;
pub mod files;
mod render;
mod rows;

use gpui::{Context, Entity, FocusHandle, Focusable, ScrollHandle, Window, prelude::*};
use std::{cell::RefCell, collections::BTreeSet, future::Future, rc::Rc, sync::Arc};
use videorc_app_core::library::{
    Library,
    page::{self as p, LibraryUi, LibraryView, MenuId},
    view as v,
};
use videorc_app_core::{
    BackendClient, Studio,
    studio::{StudioSnapshot, transport},
};
use videorc_kit::{command::InputEvent, dialog::DialogHandle, input::InputState};
use videorc_protocol::{CleanCutMode, RecordingStatus};

pub type Core = Library<BackendClient, files::Files>;
/// The Library's name as a user of the app-wide poster cache.
const POSTER_USER: &str = "library";
#[derive(Clone)]
pub struct Navigate(pub videorc_app_core::nav::PageId);
pub struct LibraryScreen {
    pub(crate) core: Arc<Core>,
    pub(crate) files: Arc<files::Files>,
    studio: Arc<Studio<BackendClient>>,
    pub(crate) runtime: tokio::runtime::Handle,
    ui: LibraryUi,
    player: Entity<crate::screens::session_player::Player>,
    search: Entity<InputState>,
    rename_input: Entity<InputState>,
    rename_dialog: DialogHandle,
    delete_dialog: DialogHandle,
    focus: FocusHandle,
    /// The list's focus came from a key (Electron's `focus-visible`): only
    /// then the active row shows its focus ring.
    keyboard_focus: bool,
    busy: BTreeSet<String>,
    message: Option<String>,
    cloud: videorc_app_core::library::cloud::CloudTab,
    cloud_watch: videorc_app_core::library::cloud::CloudRecordingWatch,
    cloud_poll_running: bool,
    cloud_shown: bool,
    active: bool,
    cloud_loading: bool,
    cloud_signed_in: Option<bool>,
    cloud_busy: BTreeSet<String>,
    cloud_epoch: u64,
    cloud_focus: FocusHandle,
    cloud_archive_vertical: bool,
    cloud_archive_availability: videorc_app_core::library::cloud_archive::ArchiveAvailability,
    cloud_archive_jobs: Vec<videorc_app_core::library::cloud_archive::CloudArchiveView>,
    cloud_archive_busy: bool,
    cloud_archive_error: Option<String>,
    /// Cloud -> Separate files: the shows last asked about their files.
    cloud_iso_shows: Vec<String>,
    /// The drawn list's scroll.
    scroll: ScrollHandle,
    /// How tall each row was when it was last drawn.
    row_heights: Rc<RefCell<rows::Heights>>,
    /// The last frame's rows, and what chose them: when the recordings
    /// themselves changed since, the rows in view keep their place.
    listed: (v::LibraryFilter, v::LibrarySort, String, Vec<String>),
    /// The row the next frame scrolls to: the arrow keys' or "show this
    /// recording"'s.
    show_row: Option<String>,
    /// How often the scroll to it was put right again: the rows it brings in
    /// can be taller than they counted for.
    show_tries: u8,
    /// Where the list stood while that row was not listed yet.
    show_from: Option<gpui::Pixels>,
    /// The recordings a test shows, with no backend to list them.
    #[cfg(test)]
    test_data: Option<videorc_app_core::library::LibraryData>,
    #[cfg(debug_assertions)]
    smoke_cloud_seed: Option<videorc_app_core::studio::cloud_clips::SmokeCloudLibrarySeed>,
    #[cfg(debug_assertions)]
    smoke_cloud_downloads: videorc_app_core::library::cloud::CloudDownloads,
    /// The app-wide poster cache (`app::posters`), shared with Clean cut.
    posters: Entity<crate::app::posters::Posters>,
    /// Cloud → a row's Show markers (P1363).
    markers_dialog: DialogHandle,
    markers: Option<cloud_markers::MarkersState>,
    /// Noise cleanup's Premium gate from the account's entitlements
    /// (`noiseCleanupGate`): its reason while locked, `None` when allowed.
    noise_locked: Option<String>,
    /// The chosen recordings folder and the recordings count its facts were
    /// last read for: the footer's free space, read again when either
    /// changes (`library-tab.tsx`'s `checkDirectory` effect).
    free_space_read: Option<(std::path::PathBuf, usize)>,
}
impl gpui::EventEmitter<Navigate> for LibraryScreen {}
/// A row's ⋯ → Sidekick report: Sidekick → Reports on that stream.
pub struct OpenSidekickReport(pub String);
impl gpui::EventEmitter<OpenSidekickReport> for LibraryScreen {}
/// A row's ⋯ → Make a clean cut… (`review: None`, the card on that
/// recording) or Review clean cut (its finished cut of that mode): Sidekick
/// → Clean cut, whose review goes back to this row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSidekickCleanCut {
    pub session_id: String,
    pub review: Option<CleanCutMode>,
}
impl gpui::EventEmitter<OpenSidekickCleanCut> for LibraryScreen {}
impl Focusable for LibraryScreen {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}
impl LibraryScreen {
    pub fn new(
        core: Arc<Core>,
        files: Arc<files::Files>,
        studio: Arc<Studio<BackendClient>>,
        runtime: tokio::runtime::Handle,
        logger: videorc_app_core::Logger,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The player for every page (Sidekick's Reports, the Clean cut
        // review): the same core, files and presenter rules as here.
        cx.set_global(crate::screens::session_player::Services {
            core: core.clone(),
            files: files.clone(),
            studio: studio.clone(),
            runtime: runtime.clone(),
            logger: logger.clone(),
        });
        let player = cx.new(|cx| {
            crate::screens::session_player::Player::new(
                core.clone(),
                files.clone(),
                studio.clone(),
                runtime.clone(),
                logger,
                window,
                cx,
            )
        });
        let posters = crate::app::posters::install(core.clone(), runtime.clone(), cx);
        cx.observe(&posters, |_, _, cx| cx.notify()).detach();
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(videorc_app_core::library::copy::SEARCH_PLACEHOLDER)
        });
        let rename_input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let query = this.search.read(cx).value().to_string();
                // Typed, not "show this recording" emptying the field.
                if query != this.ui.query {
                    this.show(None);
                }
                this.ui
                    .change_view(&this.core.data().sessions, None, Some(query));
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(
            &rename_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    if let Some(rename) = &mut this.ui.rename {
                        rename.draft = this.rename_input.read(cx).value().to_string();
                    }
                    cx.notify();
                }
                // Enter is the field's Confirm, answered in the rename dialog.
            },
        )
        .detach();
        let mut events = studio.backend().subscribe();
        cx.spawn(async move |entity, cx| {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        videorc_app_core::BackendEvent::ClientLagged { skipped }
                    }
                    Err(_) => break,
                };
                if let videorc_app_core::BackendEvent::Untyped { event, payload } = &event
                    && event == "cloud.state"
                {
                    let recording = payload.get("recording");
                    let active = recording
                        .and_then(|r| r.get("active"))
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    let since = recording
                        .and_then(|r| r.get("since"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string);
                    if entity
                        .update(cx, |this, cx| {
                            let stopped = this.cloud_watch.note(
                                active,
                                since.as_deref(),
                                chrono::Utc::now().timestamp_millis(),
                            );
                            this.cloud.note_stop(this.cloud_watch.last_stop());
                            if stopped && this.active && this.cloud_shown {
                                this.refresh_cloud_quiet(true, cx);
                                this.ensure_cloud_poll(cx);
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                    continue;
                }
                let refresh = matches!(
                    &event,
                    videorc_app_core::BackendEvent::Untyped { event, .. } if event == "account.changed"
                ) || matches!(
                    &event,
                    videorc_app_core::BackendEvent::Ready(_)
                        | videorc_app_core::BackendEvent::ConnectionClosed { .. }
                        | videorc_app_core::BackendEvent::ClientLagged { .. }
                        | videorc_app_core::BackendEvent::EventsLagged(_)
                );
                if refresh
                    && entity.update(cx, |this, cx| {
                        #[cfg(debug_assertions)]
                        if this.smoke_cloud_seed.is_some() {
                            return;
                        }
                        this.cloud_epoch += 1;
                        this.cloud = Default::default();
                        this.cloud_signed_in = None;
                        if this.active && this.cloud_shown {
                            this.refresh_cloud(cx);
                        }
                        cx.notify();
                    }).is_err()
                {
                    break;
                }
            }
        }).detach();
        let mut data = core.watch();
        let mut snapshots = studio.watch();
        cx.spawn(async move |entity, cx| {
            loop {
                tokio::select! {
                    changed = data.changed() => if changed.is_err() { break; },
                    changed = snapshots.changed() => if changed.is_err() { break; },
                }
                if entity
                    .update(cx, |this, cx| {
                        let data = this.core.data();
                        this.posters.update(cx, |posters, cx| {
                            posters.keep(
                                POSTER_USER,
                                |id| data.sessions.iter().any(|row| row.id == id),
                                cx,
                            )
                        });
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        #[cfg(debug_assertions)]
        {
            let mut seed_rx = studio.smoke_library_cloud();
            cx.spawn(async move |entity, cx| {
                while seed_rx.changed().await.is_ok() {
                    let seed = seed_rx
                        .borrow_and_update()
                        .as_ref()
                        .and_then(|s| s.cloud.clone());
                    if entity
                        .update(cx, |this, cx| {
                            this.apply_smoke_cloud_seed(seed, cx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        // The account's plan answers noise cleanup's Premium gate; with no
        // account installed (or before it answers) the gate stays locked.
        let accounts = cx
            .try_global::<crate::app::accounts::Shared>()
            .map(|shared| shared.accounts.clone());
        let noise_locked = accounts.as_ref().map_or_else(
            || videorc_app_core::accounts::AccountsState::default().noise_cleanup_locked(),
            |accounts| accounts.now().noise_cleanup_locked(),
        );
        if let Some(accounts) = accounts {
            let mut account = accounts.watch();
            cx.spawn(async move |entity, cx| {
                while account.changed().await.is_ok() {
                    let locked = account.borrow_and_update().noise_cleanup_locked();
                    if entity
                        .update(cx, |this, cx| {
                            if this.noise_locked != locked {
                                this.noise_locked = locked;
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        #[cfg(debug_assertions)]
        let initial_smoke_cloud = studio.smoke_library_cloud_now().and_then(|s| s.cloud);
        #[cfg_attr(not(debug_assertions), allow(unused_mut))]
        let mut screen = Self {
            core,
            files,
            studio,
            runtime,
            ui: LibraryUi::default(),
            player,
            search,
            rename_input,
            rename_dialog: DialogHandle::new(false),
            delete_dialog: DialogHandle::new(false),
            focus: cx.focus_handle(),
            keyboard_focus: false,
            busy: BTreeSet::new(),
            message: None,
            cloud: Default::default(),
            cloud_watch: Default::default(),
            cloud_poll_running: false,
            cloud_shown: false,
            active: false,
            cloud_loading: false,
            cloud_signed_in: None,
            cloud_busy: BTreeSet::new(),
            cloud_epoch: 0,
            cloud_focus: cx.focus_handle(),
            cloud_archive_vertical: false,
            cloud_archive_availability:
                videorc_app_core::library::cloud_archive::ArchiveAvailability::no_room(),
            cloud_archive_jobs: Vec::new(),
            cloud_archive_busy: false,
            cloud_archive_error: None,
            cloud_iso_shows: Vec::new(),
            scroll: ScrollHandle::new(),
            row_heights: Rc::default(),
            listed: Default::default(),
            show_row: None,
            show_tries: 0,
            show_from: None,
            #[cfg(test)]
            test_data: None,
            #[cfg(debug_assertions)]
            smoke_cloud_seed: None,
            #[cfg(debug_assertions)]
            smoke_cloud_downloads: Default::default(),
            posters,
            markers_dialog: DialogHandle::new(false),
            markers: None,
            noise_locked,
            free_space_read: None,
        };
        #[cfg(debug_assertions)]
        if initial_smoke_cloud.is_some() {
            screen.apply_smoke_cloud_seed(initial_smoke_cloud, cx);
        }
        screen
    }
    fn view(&self) -> LibraryView {
        #[cfg(not(test))]
        let data = self.core.data();
        #[cfg(test)]
        let data = self.test_data.clone().unwrap_or_else(|| self.core.data());
        let snapshot = self.studio.snapshot();
        p::library_view(&p::ViewInput {
            data: data.facts(),
            session: &Session(&snapshot),
            clean_cut: &videorc_app_core::buddy::clean_cut_view::Rules,
            ui: &self.ui,
            // Only a chosen folder's: the default folder shows none, as in
            // Electron (no directory handle, no facts).
            free_bytes: snapshot
                .recordings_folder
                .facts
                .and_then(|facts| facts.free_bytes)
                .map(|bytes| i64::try_from(bytes).unwrap_or(i64::MAX)),
            now: chrono::Utc::now(),
            clean_cuts: &data.clean_cuts,
            noise_jobs: &data.noise_jobs,
            noise_premium_locked: self.noise_locked.as_deref(),
        })
    }
    /// Has the next frames scroll to `row`, in place of any row asked for before.
    fn show(&mut self, row: Option<String>) {
        self.show_row = row;
        self.show_tries = 0;
        self.show_from = None;
    }
    pub fn focus_session(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.show(id.map(str::to_string));
        if let Some(id) = id {
            self.cloud_shown = false;
            self.core.cloud_view_shown(false);
            self.ui.focus_session(id);
            self.search
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        // Focused for the keys, without a ring: Electron's rows show it only
        // once a key moves focus (`focus-visible`).
        self.keyboard_focus = false;
        self.focus.focus(window, cx);
        cx.notify();
    }
    fn task<T: Send + 'static>(
        &self,
        future: impl Future<Output = Result<T, String>> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let task = self.runtime.spawn(future);
        cx.spawn(async move |entity, cx| {
            let result = task
                .await
                .unwrap_or_else(|_| Err("Couldn't finish that action. Try again.".into()));
            let _ = entity.update(cx, |this, cx| {
                done(this, result, cx);
                cx.notify();
            });
        })
        .detach();
    }
    fn pick(&mut self, id: &str, modifier: v::PickModifier, cx: &mut Context<Self>) {
        // Picking takes over from a "show this recording" still waiting for
        // its row to be listed.
        self.show(None);
        let view = self.view();
        let ordered = view.rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        let selectable = view
            .rows
            .iter()
            .filter(|r| r.selectable)
            .map(|r| r.id.clone())
            .collect();
        self.ui.selection = v::pick_row(&self.ui.selection, id, modifier, &ordered, &selectable);
        self.ui.active = Some(id.into());
        cx.notify();
    }
    fn allowed(&self, id: &str, action: MenuId) -> bool {
        !self.busy.contains(id)
            && self
                .view()
                .rows
                .iter()
                .find(|row| row.id == id)
                .is_some_and(|row| {
                    !row.menu_disabled
                        && row
                            .menu
                            .iter()
                            .any(|item| item.id == action && !item.disabled)
                })
    }
    fn load(&mut self, all: bool, cx: &mut Context<Self>) {
        if self.ui.loading_all || self.core.data().loading_more || !self.core.data().online {
            return;
        }
        self.ui.loading_all = all;
        let core = self.core.clone();
        self.task(
            async move {
                loop {
                    let before = core.data().next_cursor;
                    if before.is_none() {
                        break;
                    }
                    core.load_more()
                        .await
                        .map_err(|_| "Couldn't load more recordings.".to_string())?;
                    if !all || core.data().next_cursor == before {
                        break;
                    }
                }
                Ok(())
            },
            |this, result, _| {
                this.ui.loading_all = false;
                this.message = result.err();
            },
            cx,
        );
    }
}
struct Session<'a>(&'a StudioSnapshot);
impl p::LibrarySession for Session<'_> {
    fn status(&self) -> &RecordingStatus {
        &self.0.session.status
    }
    fn status_pill(&self) -> (&'static str, p::StatusTone) {
        let (label, tone) = transport::session_status(&self.0.session, &self.0.connection);
        (
            label,
            match tone {
                transport::StatusTone::Neutral => p::StatusTone::Neutral,
                transport::StatusTone::Good => p::StatusTone::Good,
                transport::StatusTone::Live => p::StatusTone::Live,
                transport::StatusTone::Warn => p::StatusTone::Warn,
                transport::StatusTone::Error => p::StatusTone::Error,
            },
        )
    }
}

#[cfg(test)]
mod tests;
