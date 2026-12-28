//! Destinations ⌘6 (plan 260 Phase 3, Sweep A): Setup trail (destinations,
//! stream details, chat commands, output quality, Videorc Cloud, Watchdog,
//! After the stream, ready), Upcoming, and Discord. Words from
//! `livestream::copy` and section modules.

mod category;
mod chat_commands;
mod cloud;
mod details;
mod details_each;
mod discord;
mod key_save;
mod oauth_extras;
mod quality;
mod ready;
mod schedule;
mod stream_report;
mod thumbnail;
mod upcoming;
mod upcoming_dialogs;
mod watchdog;
mod x_details;
mod x_live;
mod youtube_consent;
pub(crate) use youtube_consent::{ConsentHandlers, consent_dialog};

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use crate::screens::dialogs::after_open_change;
use gpui::{
    App, ClickEvent, Context, Entity, FocusHandle, ScrollHandle, SharedString, Window, canvas, div,
    point, prelude::*, px, relative,
};
use serde_json::json;
use videorc_app_core::livestream::DetailsState;
use videorc_app_core::livestream::cloud_view::{self, SectionView as CloudSectionView};
use videorc_app_core::livestream::copy as page_copy;
use videorc_app_core::livestream::discord::{DiscordMemory, discord_view};
use videorc_app_core::livestream::ready::ReadyView;
use videorc_app_core::livestream::setup::{
    self as setup, DestinationView, PageMemory, SetupInput, SetupView, Tone,
};
use videorc_app_core::livestream::targets::TargetPatch;
use videorc_app_core::studio::chat_commands_store::ChatCommandsStore;
use videorc_app_core::studio::scheduled::ScheduledState;
use videorc_app_core::studio::stream_report_store::StreamReportStore;
use videorc_app_core::studio::watchdog_settings::WatchdogSettingsStore;
use videorc_app_core::{BackendClient, StopOrigin, Studio};
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::DialogHandle;
use videorc_kit::icon::{IconName, icon};
use videorc_kit::input::{Input, InputState};
use videorc_kit::label::static_text_with_id;
use videorc_kit::list_row::{GroupedList, ListRow};
use videorc_kit::page_tabs::PageTabs;
use videorc_kit::panel_section::PanelSection;
use videorc_kit::segmented_control::{Segment, SegmentedControl};
use videorc_kit::switch::Switch;
use videorc_kit::theme::{self, FONT, TypeScale, hsla};
use videorc_kit::tokens::{size, text};

pub type AppStudio = Studio<BackendClient>;

/// A door to another page: Ready to go live's FFmpeg · Missing row goes to
/// Health (`openWorkspaceTab('diagnostics')`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenPage(pub videorc_app_core::nav::PageId);

impl gpui::EventEmitter<OpenPage> for DestinationsPanel {}

/// `LIVESTREAM_SETUP_GRID`'s one breakpoint: two columns from 940 px of page.
const SETUP_SPLIT_MIN: f32 = 940.;
/// The shell's sidebar (`app/shell.rs`, L7's `w-52`): a page is the window
/// less it.
const SIDEBAR_WIDTH: f32 = 208.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DestinationsTab {
    Setup,
    Upcoming,
    Discord,
}

impl DestinationsTab {
    fn index(self) -> usize {
        match self {
            Self::Setup => 0,
            Self::Upcoming => 1,
            Self::Discord => 2,
        }
    }

    fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Upcoming,
            2 => Self::Discord,
            _ => Self::Setup,
        }
    }
}

fn badge_variant(tone: Tone) -> BadgeVariant {
    match tone {
        Tone::Success => BadgeVariant::Success,
        Tone::Warning => BadgeVariant::Warning,
        Tone::Destructive => BadgeVariant::Destructive,
        Tone::Live => BadgeVariant::Live,
        Tone::Outline => BadgeVariant::Outline,
    }
}

pub struct DestinationsPanel {
    /// The page shows ([`Self::set_active`]). Hidden, it doesn't rebuild on
    /// every Studio and telemetry change (~12 a second at idle).
    active: bool,
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    /// The backend that is ready now: Choose thumbnail… issues the picked
    /// file's capability on its admin credential.
    backend: tokio::sync::watch::Receiver<videorc_app_core::BackendState>,
    user_data_dir: PathBuf,
    tab: DestinationsTab,
    memory: PageMemory,
    setup: SetupView,
    cloud: Option<CloudSectionView>,
    details: DetailsState,
    details_inputs: Option<details::DetailsInputs>,
    /// Stream details rows the streamer opened (P738), by platform.
    details_open: std::collections::BTreeSet<String>,
    /// Each destination's own title and description boxes (P740).
    override_inputs: std::collections::BTreeMap<String, details_each::OverrideInputs>,
    details_dirty: bool,
    /// The title was edited or Save pressed: only then is an empty title an
    /// error (`titleChecked`, Electron V-3).
    title_checked: bool,
    chat_commands: ChatCommandsStore,
    command_editor: Option<chat_commands::CommandEditor>,
    watchdog: WatchdogSettingsStore,
    stream_report: StreamReportStore,
    ready: ReadyView,
    scheduled: ScheduledState,
    discord_memory: DiscordMemory,
    discord_paste: Option<Entity<InputState>>,
    discord_remove_confirm: DialogHandle,
    discord_link_edit: Option<discord::DiscordLinkEdit>,
    discord_link_error: Option<(String, String)>,
    /// Per-destination draft for the stream key field while expanded.
    manual_key_drafts: std::collections::BTreeMap<String, Entity<InputState>>,
    manual_url_drafts: std::collections::BTreeMap<String, Entity<InputState>>,
    /// What each card's URL and key boxes last showed (placeholders and the
    /// URL box's mask), so they're only set again when the saved key changes.
    manual_looks: std::collections::BTreeMap<String, (String, bool, String)>,
    /// The destination whose saved key (or full URL) Clear asks to remove.
    clear_key_target: Option<String>,
    clear_key_confirm: DialogHandle,
    /// A Save that needs the streamer's OK first (`pendingKeySave`): it
    /// replaces a saved key, or the paste looks like another platform's.
    key_save: Option<setup::Question>,
    key_save_confirm: DialogHandle,
    /// Chat commands' Delete asks first (`pendingDelete`, P806): the
    /// command's id and name.
    command_delete: Option<(String, String)>,
    command_delete_confirm: DialogHandle,
    /// The Delete runs (`deletePending`): "Deleting…", and no way out.
    command_delete_pending: bool,
    /// The backend is connected: offline, Chat commands say Videorc is
    /// reconnecting and nothing in it acts (P797).
    connected: bool,
    /// P1493: keyring LinuxSetupAlert before sign-in (Linux only).
    keyring_issue: Option<videorc_app_core::studio::linux_desktop::LinuxSetupIssue>,
    /// The plan as the caption feed last read it (P684's Livestreaming
    /// lock, the destination cap); `None` until it is read.
    entitlements: Option<videorc_protocol::EntitlementsSnapshot>,
    youtube_consent: DialogHandle,
    youtube_consent_accepted: bool,
    /// Disconnect confirm (P720); platform while the dialog is open.
    disconnect_confirm: DialogHandle,
    disconnect_platform: Option<String>,
    /// Upcoming's Upcoming/Past tabs, each event's Fix time run, and its
    /// three questions (`upcoming_dialogs.rs`).
    upcoming_view: upcoming::UpcomingView,
    repairs: upcoming::Repairs,
    cancel_target: Option<videorc_app_core::livestream::scheduled::Event>,
    cancel_dialog: DialogHandle,
    recovering: Option<upcoming_dialogs::Recovering>,
    recover_dialog: DialogHandle,
    starting: Option<upcoming_dialogs::Starting>,
    start_dialog: DialogHandle,
    /// One of the three questions' answers runs: its button is off at once,
    /// before the request is spawned, so a double-click sends one.
    question_busy: bool,
    /// One category picker per platform (Twitch, Kick).
    category_pickers: std::collections::BTreeMap<String, category::CategoryPicker>,
    thumbnail_field: thumbnail::Field,
    thumbnail_probe: Option<thumbnail::ThumbnailProbe>,
    schedule: Option<schedule::ScheduleEditor>,
    schedule_youtube_focus: FocusHandle,
    schedule_x_focus: FocusHandle,
    /// Live on X while an X broadcast is on air (plan 260 L2).
    x_live_edit: Option<x_live::XLiveEdit>,
    /// Tracks X live category loads so `rebuild` notifies when `platforms_rx`
    /// transitions `Idle -> Loading -> Ready/Failed` without changing `setup`.
    x_live_categories: Vec<videorc_app_core::livestream::x_categories::XLiveCategory>,
    x_live_categories_status: videorc_app_core::livestream::x_categories::XLiveCategoriesStatus,
    /// Setup tab scroll handle and Cloud section focus/reveal state (`cloud-section-focus`, S1.6c C5).
    setup_scroll: ScrollHandle,
    cloud_focus: FocusHandle,
    reveal_cloud: Rc<Cell<bool>>,
    /// What scrolls into view and takes focus on the next paint (P691,
    /// P807): a destination card's id ([`destination_card_id`]) or
    /// [`CHAT_COMMANDS_REVEAL`]. Its probe takes it once.
    reveal: Rc<RefCell<Option<String>>>,
    /// Each destination card's focus, for the reveal (`list-row-button`'s
    /// focus in Electron).
    card_focus: std::collections::BTreeMap<String, FocusHandle>,
    chat_commands_focus: FocusHandle,
    #[cfg(debug_assertions)]
    smoke_upcoming: Option<SmokeUpcomingOverride>,
}

/// Debug-only local override for Destinations -> Upcoming parity proof
/// (`P842`, `P844`, `P846`-`P859`) without calling live YouTube/X APIs or
/// modifying off-limits `scheduled.rs` files.
#[cfg(debug_assertions)]
#[derive(Clone, Default)]
struct SmokeUpcomingOverride {
    state: ScheduledState,
    session_active: bool,
    candidates: std::collections::BTreeMap<String, Vec<upcoming_dialogs::Candidate>>,
    candidates_error: Option<String>,
    start_targets: Option<Vec<serde_json::Value>>,
    actions: Vec<String>,
}

/// Electron's vertical `Field` in an open destination's card (Server URL,
/// Stream key): the label, the control row filling the card (the input
/// grows, a Save button beside it), the description under it. A side-by-side
/// settings row squeezed the input to an empty square.
fn card_field(
    t: &videorc_kit::tokens::Theme,
    id: String,
    label: impl Into<SharedString>,
    description: Option<String>,
    disabled: bool,
    control: impl IntoElement,
) -> impl IntoElement {
    let description_id = format!("{id}/description");
    div()
        .id(SharedString::from(id))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(videorc_kit::label::Label::new(label.into()).disabled(disabled))
        .child(control)
        .when_some(
            description.filter(|d| !d.is_empty()),
            |field, description| field.child(muted_line(t, description_id, description)),
        )
}

/// A card's muted line (Electron's `text-xs text-muted-foreground`), its
/// words a node of their own so a screen reader reads them: a bare string
/// child is drawn but never reaches the accessibility tree.
fn muted_line(
    t: &videorc_kit::tokens::Theme,
    id: String,
    words: impl Into<SharedString>,
) -> gpui::Div {
    div()
        .type_scale(text::META)
        .text_color(hsla(t.muted_foreground))
        .child(static_text_with_id(SharedString::from(id), words.into()))
}

impl DestinationsPanel {
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        backend: tokio::sync::watch::Receiver<videorc_app_core::BackendState>,
        user_data_dir: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        // P684: the plan's entitlements, as the caption feed reads them on
        // every connection (Output's lock reads the same).
        let entitlements = crate::screens::captions::feed::feed(cx)
            .and_then(|feed| feed.read(cx).entitlements().cloned());
        if let Some(feed) = crate::screens::captions::feed::feed(cx) {
            cx.observe(&feed, |panel: &mut Self, feed, cx| {
                let next = feed.read(cx).entitlements().cloned();
                if panel.entitlements != next {
                    panel.entitlements = next;
                    panel.rebuild(cx);
                }
            })
            .detach();
        }
        // Before the first look ([`Studio::watch`] says why).
        let mut studio_rx = studio.watch();
        let mut platforms_rx = studio.platforms();
        let mut telemetry_rx = studio.telemetry();
        let mut go_live_rx = studio.go_live();
        let mut cloud_rx = studio.cloud();
        let mut details_rx = studio.details();
        let mut chat_rx = studio.chat_commands();
        let mut scheduled_rx = studio.scheduled();
        let mut watchdog_rx = studio.watchdog_settings();
        let mut stream_report_rx = studio.stream_report();
        let setup = Self::build_setup(&studio, &PageMemory::default(), entitlements.as_ref());
        cx.spawn(async move |this, cx| {
            loop {
                tokio::select! {
                    changed = studio_rx.changed() => if changed.is_err() { break },
                    changed = platforms_rx.changed() => if changed.is_err() { break },
                    changed = telemetry_rx.changed() => if changed.is_err() { break },
                    changed = go_live_rx.changed() => if changed.is_err() { break },
                    changed = cloud_rx.changed() => if changed.is_err() { break },
                    changed = details_rx.changed() => if changed.is_err() { break },
                    changed = chat_rx.changed() => if changed.is_err() { break },
                    changed = scheduled_rx.changed() => if changed.is_err() { break },
                    changed = watchdog_rx.changed() => if changed.is_err() { break },
                    changed = stream_report_rx.changed() => if changed.is_err() { break },
                }
                // Hidden, the page waits: `set_active` rebuilds it as it shows.
                let _ = this.update(cx, |panel, cx| {
                    if panel.active {
                        panel.rebuild(cx);
                    }
                });
            }
        })
        .detach();
        // Keyring probe + diagnostics.linuxDesktop (P1489 / P1493).
        if cfg!(target_os = "linux") {
            let studio = studio.clone();
            let runtime = runtime.clone();
            cx.spawn(async move |this, cx| {
                let desktop = runtime
                    .spawn({
                        let studio = studio.clone();
                        async move {
                            studio
                                .backend()
                                .request("diagnostics.linuxDesktop", serde_json::Value::Null)
                                .await
                                .ok()
                        }
                    })
                    .await
                    .ok()
                    .flatten();
                let keyring = runtime
                    .spawn_blocking(crate::screens::linux_setup::probe_keyring_status)
                    .await
                    .ok()
                    .flatten();
                let issue = keyring.and_then(|keyring| {
                    crate::screens::linux_setup::keyring_setup_issue(&keyring, desktop.as_ref())
                });
                let _ = this.update(cx, |panel, cx| {
                    if panel.keyring_issue != issue {
                        panel.keyring_issue = issue;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let mut panel = Self {
            active: false,
            studio,
            runtime,
            backend,
            user_data_dir,
            tab: DestinationsTab::Setup,
            memory: PageMemory::default(),
            setup,
            cloud: None,
            details: DetailsState::default(),
            details_inputs: None,
            details_open: std::collections::BTreeSet::new(),
            override_inputs: std::collections::BTreeMap::new(),
            details_dirty: false,
            title_checked: false,
            chat_commands: ChatCommandsStore::default(),
            command_editor: None,
            watchdog: WatchdogSettingsStore::default(),
            stream_report: StreamReportStore::default(),
            ready: ReadyView {
                rows: Vec::new(),
                not_ready: Vec::new(),
                retry: false,
                warning: None,
            },
            scheduled: ScheduledState::default(),
            discord_memory: DiscordMemory::default(),
            discord_paste: None,
            discord_remove_confirm: DialogHandle::new(false),
            discord_link_edit: None,
            discord_link_error: None,
            manual_key_drafts: std::collections::BTreeMap::new(),
            manual_looks: std::collections::BTreeMap::new(),
            clear_key_target: None,
            clear_key_confirm: DialogHandle::new(false),
            key_save: None,
            key_save_confirm: DialogHandle::new(false),
            command_delete: None,
            command_delete_confirm: DialogHandle::new(false),
            command_delete_pending: false,
            connected: false,
            manual_url_drafts: std::collections::BTreeMap::new(),
            keyring_issue: None,
            entitlements,
            youtube_consent: DialogHandle::new(false),
            youtube_consent_accepted: false,
            disconnect_confirm: DialogHandle::new(false),
            disconnect_platform: None,
            category_pickers: std::collections::BTreeMap::new(),
            thumbnail_field: thumbnail::Field::default(),
            thumbnail_probe: None,
            schedule: None,
            schedule_youtube_focus: cx.focus_handle().tab_stop(true),
            schedule_x_focus: cx.focus_handle().tab_stop(true),
            x_live_edit: None,
            x_live_categories: Vec::new(),
            x_live_categories_status:
                videorc_app_core::livestream::x_categories::XLiveCategoriesStatus::Idle,
            upcoming_view: upcoming::UpcomingView::default(),
            repairs: upcoming::Repairs::new(),
            cancel_target: None,
            cancel_dialog: DialogHandle::new(false),
            recovering: None,
            recover_dialog: DialogHandle::new(false),
            starting: None,
            start_dialog: DialogHandle::new(false),
            question_busy: false,
            setup_scroll: ScrollHandle::new(),
            cloud_focus: cx.focus_handle(),
            reveal_cloud: Rc::new(Cell::new(false)),
            reveal: Rc::new(RefCell::new(None)),
            card_focus: std::collections::BTreeMap::new(),
            chat_commands_focus: cx.focus_handle(),
            #[cfg(debug_assertions)]
            smoke_upcoming: None,
        };
        panel.rebuild_from_studio();
        panel
    }

    /// The Shell says whether the page shows. Shown, it reads the Studio
    /// afresh (it skipped every change while hidden).
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        if active {
            // `PageMemory::page_opened` (Electron's cards mounting): the URL
            // boxes start from what is saved, and a saved bad server URL
            // says so at once (D-19). The boxes are made again on the next
            // draw from that.
            let capture = self.studio.snapshot().settings.capture_doc;
            self.memory.page_opened(&capture);
            self.manual_url_drafts.clear();
            self.manual_looks.clear();
            self.rebuild(cx);
        }
    }

    /// Switches to Setup and schedules scrolling/focusing the Videorc Cloud
    /// section into view (`cloud-section-focus`, plan 260 S1.6c C5).
    pub fn reveal_cloud(&mut self, cx: &mut Context<Self>) {
        self.tab = DestinationsTab::Setup;
        self.reveal_cloud.set(true);
        cx.notify();
    }

    fn cloud_reveal_probe(&self) -> impl IntoElement {
        let reveal = self.reveal_cloud.clone();
        let scroll = self.setup_scroll.clone();
        let focus = self.cloud_focus.clone();
        canvas(
            move |bounds, window, cx| {
                if !reveal.get() {
                    return;
                }
                reveal.set(false);
                focus_after_draw(focus.clone(), window, cx);
                let view = scroll.bounds();
                let offset = scroll.offset();
                if let Some(y) = cloud_reveal_offset(
                    (f32::from(view.top()), f32::from(view.bottom())),
                    (f32::from(bounds.top()), f32::from(bounds.bottom())),
                    f32::from(offset.y),
                    f32::from(scroll.max_offset().y),
                ) {
                    scroll.set_offset(point(offset.x, px(y)));
                }
                // This runs mid-draw, where `window.refresh()` is a no-op
                // (it marks the window dirty only when not drawing): ask for
                // one more frame so the new offset is drawn without waiting
                // for input. One frame, never a loop.
                window.request_animation_frame();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The reveal for a destination card or Chat commands (P691, P807),
    /// as `cloud_reveal_probe`: on the paint after it is asked for, the
    /// element scrolls into view (`block: 'nearest'`) and takes focus.
    fn reveal_probe(&self, key: String, focus: FocusHandle) -> impl IntoElement {
        let reveal = self.reveal.clone();
        let scroll = self.setup_scroll.clone();
        canvas(
            move |bounds, window, cx| {
                if !take_reveal(&reveal, &key) {
                    return;
                }
                focus_after_draw(focus.clone(), window, cx);
                let view = scroll.bounds();
                let offset = scroll.offset();
                if let Some(y) = cloud_reveal_offset(
                    (f32::from(view.top()), f32::from(view.bottom())),
                    (f32::from(bounds.top()), f32::from(bounds.bottom())),
                    f32::from(offset.y),
                    f32::from(scroll.max_offset().y),
                ) {
                    scroll.set_offset(point(offset.x, px(y)));
                }
                // This runs mid-draw, where `window.refresh()` is a no-op
                // (it marks the window dirty only when not drawing): ask for
                // one more frame so the new offset is drawn without waiting
                // for input. One frame, never a loop.
                window.request_animation_frame();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The plan Setup gates on: the caption feed's, or a debug build's
    /// parity seed (`livestreamingLocked`).
    fn plan_entitlements(&self) -> Option<videorc_protocol::EntitlementsSnapshot> {
        #[cfg(debug_assertions)]
        if let Some(seeded) = self.studio.details_now().smoke_entitlements {
            return Some(seeded);
        }
        self.entitlements.clone()
    }

    fn build_setup(
        studio: &AppStudio,
        memory: &PageMemory,
        entitlements: Option<&videorc_protocol::EntitlementsSnapshot>,
    ) -> SetupView {
        let snapshot = studio.snapshot();
        let platforms = studio.platforms_now();
        let telemetry = studio.telemetry_now();
        let runtimes = setup::Runtime::read(&telemetry.stream_targets);
        let go_live = studio.go_live_now();
        setup::setup_view(
            &SetupInput {
                capture: &snapshot.settings.capture_doc,
                platforms: &platforms,
                runtimes: &runtimes,
                entitlements,
                session_active: setup::session_locks_setup(&snapshot.session),
                go_live_pending: go_live.open || go_live.pending,
                development: cfg!(debug_assertions),
            },
            memory,
        )
    }

    fn rebuild_from_studio(&mut self) {
        let entitlements = self.plan_entitlements();
        self.setup = Self::build_setup(&self.studio, &self.memory, entitlements.as_ref());
        let platforms = self.studio.platforms_now();
        self.x_live_categories = platforms.x_live_categories;
        self.x_live_categories_status = platforms.x_live_categories_status;
        let cloud = self.studio.cloud_now();
        self.cloud = cloud_view::section_view(
            cloud.status.as_ref(),
            self.studio.snapshot().session.is_session_active(),
            self.studio.cloud_upload_plan().as_ref(),
        );
        self.details = self.studio.details_now();
        self.chat_commands = self.studio.chat_commands_now();
        self.connected = self.studio.is_connected();
        // ⋯ Chat commands… (P807): the section scrolls into view and takes
        // focus once it is on screen.
        if self.chat_commands.reveal_pending {
            *self.reveal.borrow_mut() = Some(CHAT_COMMANDS_REVEAL.to_string());
            self.studio.chat_commands_reveal_handled();
        }
        self.watchdog = self.studio.watchdog_settings_now();
        self.stream_report = self.studio.stream_report_now();
        self.scheduled = self.studio.scheduled_now();
        self.ready = self.build_ready();
        let premium = Self::watchdog_premium(&self.studio);
        self.refresh_watchdog_phone_if_needed(premium);
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let before_setup = self.setup.clone();
        let before_x_categories = self.x_live_categories.clone();
        let before_x_status = self.x_live_categories_status;
        let before_cloud = self.cloud.clone();
        let before_details = self.details.clone();
        let before_chat = self.chat_commands.clone();
        let before_connected = self.connected;
        let before_watchdog = self.watchdog.clone();
        let before_stream_report = self.stream_report.clone();
        let before_scheduled = self.scheduled.clone();
        let before_ready = self.ready.clone();
        self.rebuild_from_studio();
        if self.setup != before_setup
            || self.x_live_categories != before_x_categories
            || self.x_live_categories_status != before_x_status
            || self.cloud != before_cloud
            || self.details != before_details
            || self.chat_commands != before_chat
            || self.connected != before_connected
            || self.watchdog != before_watchdog
            || self.stream_report != before_stream_report
            || self.scheduled != before_scheduled
            || self.ready != before_ready
        {
            cx.notify();
        }
    }

    /// ⌘K's Upcoming events and Discord announcements (P097,
    /// `openLivestreamView`): the page on that tab.
    pub fn open_view(
        &mut self,
        view: crate::screens::command_palette::DestinationsView,
        cx: &mut Context<Self>,
    ) {
        use crate::screens::command_palette::DestinationsView;
        self.set_tab(
            match view {
                DestinationsView::Upcoming => DestinationsTab::Upcoming,
                DestinationsView::Discord => DestinationsTab::Discord,
            },
            cx,
        );
    }

    pub fn open_chat_commands(&mut self, cx: &mut Context<Self>) {
        self.set_tab(DestinationsTab::Setup, cx);
        self.studio.request_chat_commands_reveal();
    }

    fn set_tab(&mut self, tab: DestinationsTab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            #[cfg(debug_assertions)]
            let skip_focus = self.smoke_upcoming.is_some();
            #[cfg(not(debug_assertions))]
            let skip_focus = false;
            if tab == DestinationsTab::Upcoming && !skip_focus {
                let studio = self.studio.clone();
                self.runtime.spawn(async move {
                    studio.scheduled_focus().await;
                });
            }
            cx.notify();
        }
    }

    /// Debug-only parity seed (`destinations-upcoming-parity-seed`) for
    /// Destinations -> Upcoming (`P842`, `P844`, `P846`-`P859`).
    #[cfg(debug_assertions)]
    pub fn smoke_seed_upcoming(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        use serde_json::Value;
        use videorc_app_core::livestream::scheduled::{Capabilities, Event};

        for key in params.keys() {
            if !matches!(
                key.as_str(),
                "clear"
                    | "view"
                    | "loaded"
                    | "refreshing"
                    | "error"
                    | "lastCheckedAt"
                    | "pending"
                    | "events"
                    | "capabilities"
                    | "sessionActive"
                    | "candidates"
                    | "candidatesError"
                    | "startTargets"
                    | "interceptUrls"
            ) {
                return Err(format!(
                    "destinations-upcoming-parity-seed: unknown parameter {key:?}."
                ));
            }
        }

        if params.get("clear") == Some(&Value::Bool(true)) {
            self.smoke_upcoming = None;
            self.repairs.clear();
            self.upcoming_view = upcoming::UpcomingView::Upcoming;
            self.cancel_target = None;
            if self.cancel_dialog.is_open() {
                self.cancel_dialog.close(window, cx);
            }
            self.recovering = None;
            if self.recover_dialog.is_open() {
                self.recover_dialog.close(window, cx);
            }
            self.starting = None;
            if self.start_dialog.is_open() {
                self.start_dialog.close(window, cx);
            }
            self.schedule = None;
            crate::app::menus::smoke_set_intercept_urls(false);
            cx.notify();
            return Ok(json!({ "ok": true, "cleared": true }));
        }

        if let Some(val) = params.get("interceptUrls") {
            let intercept = val
                .as_bool()
                .ok_or("destinations-upcoming-parity-seed: interceptUrls must be a bool.")?;
            crate::app::menus::smoke_set_intercept_urls(intercept);
        }

        if let Some(view) = params.get("view").and_then(Value::as_str) {
            self.upcoming_view = match view {
                "upcoming" => upcoming::UpcomingView::Upcoming,
                "past" => upcoming::UpcomingView::Past,
                other => {
                    return Err(format!(
                        "destinations-upcoming-parity-seed: unknown view {other:?}."
                    ));
                }
            };
        }

        let has_state_keys = params.keys().any(|k| {
            matches!(
                k.as_str(),
                "loaded"
                    | "refreshing"
                    | "error"
                    | "lastCheckedAt"
                    | "pending"
                    | "events"
                    | "capabilities"
                    | "sessionActive"
                    | "candidates"
                    | "candidatesError"
                    | "startTargets"
            )
        });
        if has_state_keys {
            let ov = self.smoke_upcoming.get_or_insert_with(|| {
                let mut state = ScheduledState::default();
                state.loaded = true;
                SmokeUpcomingOverride {
                    state,
                    ..SmokeUpcomingOverride::default()
                }
            });
            if let Some(val) = params.get("loaded") {
                ov.state.loaded = val
                    .as_bool()
                    .ok_or("destinations-upcoming-parity-seed: loaded must be a bool.")?;
            }
            if let Some(val) = params.get("refreshing") {
                ov.state.refreshing = val
                    .as_bool()
                    .ok_or("destinations-upcoming-parity-seed: refreshing must be a bool.")?;
            }
            if let Some(val) = params.get("error") {
                ov.state.error = match val {
                    Value::Null => None,
                    Value::String(s) => Some(s.clone()),
                    _ => {
                        return Err(
                            "destinations-upcoming-parity-seed: error must be string or null."
                                .into(),
                        );
                    }
                };
            }
            if let Some(val) = params.get("lastCheckedAt") {
                ov.state.last_checked_at = match val {
                    Value::Null => None,
                    Value::String(s) => Some(s.clone()),
                    _ => {
                        return Err(
                            "destinations-upcoming-parity-seed: lastCheckedAt must be string or null."
                                .into(),
                        );
                    }
                };
            }
            if let Some(val) = params.get("pending") {
                let arr = val
                    .as_array()
                    .ok_or("destinations-upcoming-parity-seed: pending must be an array.")?;
                ov.state.pending = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect();
            }
            if let Some(val) = params.get("events") {
                ov.state.events =
                    serde_json::from_value::<Vec<Event>>(val.clone()).map_err(|e| {
                        format!("destinations-upcoming-parity-seed: invalid events: {e}")
                    })?;
            }
            if let Some(val) = params.get("capabilities") {
                ov.state.capabilities = match val {
                    Value::Null => None,
                    other => Some(
                        serde_json::from_value::<Capabilities>(other.clone()).map_err(|e| {
                            format!("destinations-upcoming-parity-seed: invalid capabilities: {e}")
                        })?,
                    ),
                };
            }
            if let Some(val) = params.get("sessionActive") {
                ov.session_active = val
                    .as_bool()
                    .ok_or("destinations-upcoming-parity-seed: sessionActive must be a bool.")?;
            }
            if let Some(val) = params.get("candidates") {
                let map = val
                    .as_object()
                    .ok_or("destinations-upcoming-parity-seed: candidates must be an object.")?;
                ov.candidates.clear();
                for (event_id, rows) in map {
                    let parsed = rows
                        .as_array()
                        .ok_or(
                            "destinations-upcoming-parity-seed: candidates values must be arrays.",
                        )?
                        .iter()
                        .filter_map(upcoming_dialogs::Candidate::from_json)
                        .collect();
                    ov.candidates.insert(event_id.clone(), parsed);
                }
            }
            if let Some(val) = params.get("candidatesError") {
                ov.candidates_error = match val {
                    Value::Null => None,
                    Value::String(s) => Some(s.clone()),
                    _ => {
                        return Err(
                            "destinations-upcoming-parity-seed: candidatesError must be string or null."
                                .into(),
                        );
                    }
                };
            }
            if let Some(val) = params.get("startTargets") {
                ov.start_targets = match val {
                    Value::Null => None,
                    Value::Array(arr) => Some(arr.clone()),
                    _ => {
                        return Err(
                            "destinations-upcoming-parity-seed: startTargets must be array or null."
                                .into(),
                        );
                    }
                };
            }
        }

        cx.notify();
        let (actions, event_count) = self
            .smoke_upcoming
            .as_ref()
            .map(|ov| (ov.actions.clone(), ov.state.events.len()))
            .unwrap_or_default();
        Ok(json!({
            "ok": true,
            "tab": match self.tab {
                DestinationsTab::Setup => "setup",
                DestinationsTab::Upcoming => "upcoming",
                DestinationsTab::Discord => "discord",
            },
            "view": match self.upcoming_view {
                upcoming::UpcomingView::Upcoming => "upcoming",
                upcoming::UpcomingView::Past => "past",
            },
            "actions": actions,
            "eventCount": event_count,
            "openedUrls": crate::app::menus::smoke_opened_urls(),
            "clipboard": cx.read_from_clipboard().and_then(|c| c.text()),
        }))
    }

    fn toggle_expanded(&mut self, id: String, cx: &mut Context<Self>) {
        let open = !self
            .setup
            .destinations
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.expanded)
            .unwrap_or(false);
        self.memory.expanded.insert(id, open);
        self.rebuild(cx);
    }

    fn set_enabled(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio
                .patch_stream_target(&id, TargetPatch::default().set("enabled", json!(enabled)))
                .await;
        });
        self.rebuild(cx);
    }

    fn dismiss_failure(&mut self, key: String, cx: &mut Context<Self>) {
        self.memory.dismissed_problems = Some(key);
        self.rebuild(cx);
    }

    /// Failure banner "End livestream" (P686): same stop path as Studio.
    fn end_livestream(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.request_stop(StopOrigin::Button).await;
        });
    }

    fn use_instant(&mut self, target_id: String, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio
                .patch_stream_target(
                    &target_id,
                    TargetPatch::default().set("scheduledEventId", json!(null)),
                )
                .await;
        });
        self.rebuild(cx);
    }

    fn set_destination_quality(&self, id: String, preset: String) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio
                .patch_stream_target(&id, TargetPatch::quality(&preset))
                .await;
        });
    }

    fn set_auth_mode(&self, id: String, mode: String) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio
                .patch_stream_target(&id, TargetPatch::default().set("authMode", json!(mode)))
                .await;
        });
    }

    fn set_url_mode(&self, id: String, full_url: bool) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio
                .patch_stream_target(
                    &id,
                    TargetPatch::default().set(
                        "urlMode",
                        json!(if full_url {
                            "full-url"
                        } else {
                            "server-and-key"
                        }),
                    ),
                )
                .await;
        });
    }

    fn save_manual_url(&self, id: String, url: String) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio
                .patch_stream_target(&id, TargetPatch::default().set("serverUrl", json!(url)))
                .await;
        });
    }

    fn save_manual_key(&self, id: String, key: String) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.save_manual_stream_key(&id, &key).await;
        });
    }

    fn restore_manual_key(&self, id: String) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.restore_previous_stream_key(&id).await;
        });
    }

    /// Clear: ask first (Electron's "Remove the … stream key?"), then save an
    /// empty key, which the backend keeps as the previous one.
    fn ask_clear_key(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_key_target = Some(id);
        self.clear_key_confirm.open(window, cx);
        cx.notify();
    }

    fn close_clear_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_key_target = None;
        if self.clear_key_confirm.is_open() {
            self.clear_key_confirm.close(window, cx);
        }
        cx.notify();
    }

    fn confirm_clear_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.clear_key_target.take() {
            self.clear_manual_draft(&id, None, window, cx);
            self.save_manual_key(id, String::new());
        }
        if self.clear_key_confirm.is_open() {
            self.clear_key_confirm.close(window, cx);
        }
        cx.notify();
    }

    fn clear_key_dialog(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(target_id) = &self.clear_key_target else {
            return div().into_any_element();
        };
        if !self.clear_key_confirm.is_open() {
            return div().into_any_element();
        }
        let capture = self.studio.snapshot().settings.capture_doc;
        let list = videorc_app_core::livestream::targets::targets(&capture);
        let Some(words) = setup::question_view(
            &setup::Question::RemoveKey {
                target_id: target_id.clone(),
            },
            &list,
        ) else {
            return div().into_any_element();
        };
        let entity = cx.entity();
        videorc_kit::dialog::Dialog::new("dest-clear-key", &self.clear_key_confirm, words.title)
            .description(words.description)
            .alert()
            .on_open_change({
                let entity = entity.clone();
                move |open, _, window, cx| {
                    if !open {
                        after_open_change(&entity.downgrade(), window, cx, |this, window, cx| {
                            this.close_clear_key(window, cx)
                        });
                    }
                }
            })
            .footer(
                Button::new("dest-clear-key-cancel")
                    .label(page_copy::CANCEL)
                    .variant(ButtonVariant::Outline)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.close_clear_key(window, cx));
                        }
                    }),
            )
            .footer(
                Button::new("dest-clear-key-confirm")
                    .label(words.confirm)
                    .variant(ButtonVariant::Destructive)
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| this.confirm_clear_key(window, cx));
                    }),
            )
            .into_any_element()
    }

    fn ensure_manual_inputs(
        &mut self,
        dest: &DestinationView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(manual) = &dest.manual {
            if !self.manual_url_drafts.contains_key(&dest.id) {
                let value = manual.server_value.clone();
                let input = cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    state.set_value(value, window, cx);
                    state
                });
                self.watch_manual_input(
                    dest.id.clone(),
                    key_save::ManualField::Server,
                    &input,
                    window,
                    cx,
                );
                self.manual_url_drafts.insert(dest.id.clone(), input);
            }
            if !self.manual_key_drafts.contains_key(&dest.id) {
                let value = manual.key_value.clone();
                let input = cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    state.set_value(value, window, cx);
                    state
                });
                self.watch_manual_input(
                    dest.id.clone(),
                    key_save::ManualField::Key,
                    &input,
                    window,
                    cx,
                );
                self.manual_key_drafts.insert(dest.id.clone(), input);
            }
            // Electron: the key box (and a full URL, which holds the key) is a
            // password box, and with a key saved it says "Paste a new key to
            // replace it".
            let look = (
                manual.server_placeholder.clone(),
                manual.full_url,
                manual.key_placeholder.clone(),
            );
            if self.manual_looks.get(&dest.id) != Some(&look) {
                // URL mode switched: the box holds the other mode's text (a
                // typed full URL carries the key, and blurring it in Server
                // URL mode would save it as the server). It starts again from
                // what that mode shows (bug hunt 12-19 #9).
                let mode_switched =
                    url_mode_switched(self.manual_looks.get(&dest.id).map(|l| l.1), look.1);
                if mode_switched {
                    self.memory.url_drafts.remove(&dest.id);
                }
                if let Some(input) = self.manual_url_drafts.get(&dest.id) {
                    let (placeholder, masked) = (look.0.clone(), look.1);
                    let value = manual.server_value.clone();
                    input.update(cx, |state, cx| {
                        state.set_placeholder(placeholder, window, cx);
                        state.set_masked(masked, window, cx);
                        if mode_switched {
                            state.set_value(value, window, cx);
                        }
                    });
                }
                if let Some(input) = self.manual_key_drafts.get(&dest.id) {
                    let placeholder = look.2.clone();
                    input.update(cx, |state, cx| {
                        state.set_placeholder(placeholder, window, cx);
                        state.set_masked(true, window, cx);
                    });
                }
                self.manual_looks.insert(dest.id.clone(), look);
            }
        }
    }

    fn sign_in_pending(
        &self,
        dest_id: &str,
        platform: &str,
        pending: &setup::PendingView,
        t: &videorc_kit::tokens::Theme,
        entity: &Entity<Self>,
    ) -> gpui::AnyElement {
        let platform = platform.to_string();
        let row = div().flex().flex_col().gap(px(6.)).child(
            div()
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(static_text_with_id(
                    format!("dest-sign-in-pending-{dest_id}"),
                    if pending.has_url {
                        page_copy::WAITING_FOR_BROWSER.to_string()
                    } else {
                        pending.other_browser.clone()
                    },
                )),
        );
        let mut actions = div().flex().items_center().gap(px(8.));
        if pending.has_url {
            actions = actions.child(
                Button::new(format!("dest-copy-link-{}", dest_id))
                    .label(pending.copy_label.clone())
                    .variant(ButtonVariant::Outline)
                    .on_click({
                        let entity = entity.clone();
                        let platform = platform.clone();
                        move |_, _, cx| {
                            entity.update(cx, |this, cx| {
                                this.copy_sign_in_link(&platform, cx);
                            });
                        }
                    }),
            );
        }
        actions = actions.child(
            Button::new(format!("dest-cancel-sign-in-{}", dest_id))
                .label(page_copy::CANCEL)
                .variant(ButtonVariant::Ghost)
                .on_click({
                    let entity = entity.clone();
                    move |_, _, cx| {
                        entity.update(cx, |this, cx| {
                            this.cancel_sign_in(&platform, cx);
                        });
                    }
                }),
        );
        row.child(actions).into_any_element()
    }

    fn destination_card(
        &mut self,
        dest: &DestinationView,
        t: &videorc_kit::tokens::Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if dest.expanded {
            self.ensure_manual_inputs(dest, window, cx);
        }
        let focus = self
            .card_focus
            .entry(dest.id.clone())
            .or_insert_with(|| cx.focus_handle())
            .clone();
        let id = dest.id.clone();
        let enabled = dest.enabled;
        let switch_enabled = dest.switch_enabled && !dest.disabled;
        let entity = cx.entity();
        let mut trailing = div().flex().items_center().gap(px(8.));
        if let Some((tone, label)) = &dest.badge {
            trailing = trailing.child(Badge::new(label.clone()).variant(badge_variant(*tone)));
        }
        if dest.falling_behind {
            trailing = trailing
                .child(Badge::new(page_copy::FALLING_BEHIND).variant(BadgeVariant::Warning));
        }
        if let Some(tag) = &dest.quality_tag {
            trailing = trailing.child(Badge::new(tag.clone()).variant(BadgeVariant::Outline));
        }
        // `destination-controls`: the switch and the chevron, 12 px apart.
        let controls = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                Switch::new(format!("dest-enable-{}", dest.id))
                    .accessibility_label(dest.switch_label.clone())
                    .checked(enabled)
                    .disabled(!switch_enabled)
                    .on_change({
                        let entity = entity.clone();
                        let id = id.clone();
                        move |value, _, cx| {
                            entity.update(cx, |this, cx| this.set_enabled(id.clone(), value, cx))
                        }
                    }),
            )
            // `ChevronDownIcon` (14 px), turned over while open.
            .child(icon(
                if dest.expanded {
                    IconName::CaretUp
                } else {
                    IconName::CaretDown
                },
                14.0,
                hsla(t.muted_foreground),
            ));
        trailing = trailing.child(controls);

        let card_id = destination_card_id(&dest.id);
        let mut card = div()
            .id(card_id.clone())
            .relative()
            // The reveal's focus lands here (Electron moves it to the card's
            // row button; the kit row keeps its focus to itself), so the
            // focused node is named by the destination ("Kick destination",
            // never the row's own name, which clicks find by).
            .role(gpui::Role::Group)
            .aria_label(format!("{} destination", dest.label))
            .track_focus(&focus)
            .child(self.reveal_probe(card_id.to_string(), focus))
            .child(
                ListRow::new(format!("dest-{}", dest.id), dest.label.clone())
                    .icon(crate::screens::platform_glyph(&dest.platform))
                    .context(dest.context.clone())
                    .interactive(true)
                    .child(trailing)
                    .on_click({
                        let entity = entity.clone();
                        let id = id.clone();
                        move |_, _, cx| {
                            entity.update(cx, |this, cx| this.toggle_expanded(id.clone(), cx))
                        }
                    }),
            );

        // Electron: `flex flex-col gap-3 px-3 pb-3` under the row.
        let mut detail = div().flex().flex_col().gap(px(12.)).px(px(12.)).pb(px(12.));
        let mut has_detail = false;
        if let Some(message) = &dest.status_message {
            has_detail = true;
            detail = detail.child(muted_line(
                t,
                format!("dest-status-{}", dest.id),
                message.clone(),
            ));
        }
        if let Some(line) = &dest.uplink_line {
            has_detail = true;
            detail = detail.child(
                // Electron: muted words; the warning tone is the row's
                // "Falling behind" badge.
                muted_line(t, format!("dest-uplink-{}", dest.id), line.clone()),
            );
        }
        if !dest.switch_reason.is_empty() && !dest.switch_enabled {
            has_detail = true;
            detail = detail.child(muted_line(
                t,
                format!("dest-switch-reason-{}", dest.id),
                dest.switch_reason.clone(),
            ));
        }
        if dest.expanded {
            has_detail = true;
            if let Some(reason) = &dest.lock_reason {
                detail = detail.child(
                    Alert::new(format!("dest-lock-{}", dest.id))
                        .variant(AlertVariant::Warning)
                        .title(reason.clone()),
                );
            }
            if dest.quality.options.len() > 1 {
                let quality = dest.quality.clone();
                let dest_id = dest.id.clone();
                // Electron's card holds the same `StreamQualityControl` as the
                // page (`inherit`): a vertical field, the control filling the
                // card. A side-by-side row left its label one letter wide.
                let control = quality::quality_control(
                    format!("dest-quality-control-{}", dest.id),
                    &quality,
                    dest.disabled,
                    {
                        let entity = entity.clone();
                        move |value, _, cx| {
                            entity.update(cx, |this, _| {
                                this.set_destination_quality(dest_id.clone(), value.to_string())
                            })
                        }
                    },
                );
                detail = detail.child(
                    div()
                        .id(SharedString::from(format!("dest-quality-{}", dest.id)))
                        .child(quality::quality_field(
                            t,
                            control,
                            quality.description.clone(),
                            dest.disabled,
                        )),
                );
            }
            // Custom RTMP: URL mode under Stream quality, as Electron.
            if let (Some(_), Some(mode)) = (&dest.manual, dest.url_mode) {
                detail = detail.child(card_field(
                    t,
                    format!("dest-url-mode-{}", dest.id),
                    page_copy::URL_MODE,
                    None,
                    dest.disabled,
                    SegmentedControl::new(format!("dest-url-mode-control-{}", dest.id))
                        // Electron fills it (`w-full`, or a vertical Field's `*:w-full`).
                        .full(true)
                        .small(true)
                        .accessibility_label(page_copy::URL_MODE)
                        .disabled(dest.disabled)
                        .value(Some(SharedString::from(if mode == 1 {
                            "full"
                        } else {
                            "server"
                        })))
                        .option(Segment::new("server", page_copy::URL_MODE_SERVER_AND_KEY))
                        .option(Segment::new("full", page_copy::URL_MODE_FULL_URL))
                        .on_change({
                            let entity = entity.clone();
                            let id = id.clone();
                            move |value, _, cx| {
                                entity.update(cx, |this, _| {
                                    this.set_url_mode(id.clone(), value.as_ref() == "full")
                                })
                            }
                        }),
                ));
            }
            if let Some((labels, selected)) = &dest.auth_mode {
                let mut control = SegmentedControl::new(format!("dest-auth-{}", dest.id))
                    // Electron fills it (`w-full`, or a vertical Field's `*:w-full`).
                    .full(true)
                    .small(true)
                    .accessibility_label(page_copy::CONNECT_WITH)
                    .disabled(dest.disabled)
                    .value(
                        labels
                            .get(*selected as usize)
                            .cloned()
                            .map(SharedString::from),
                    )
                    .on_change({
                        let entity = entity.clone();
                        let id = id.clone();
                        move |value, _, cx| {
                            let mode = if value.as_ref().contains("Sign in") {
                                "oauth"
                            } else {
                                "manual-rtmp"
                            };
                            entity.update(cx, |this, _| {
                                this.set_auth_mode(id.clone(), mode.to_string())
                            });
                        }
                    });
                for label in labels {
                    control = control.option(Segment::new(label.clone(), label.clone()));
                }
                detail = detail.child(card_field(
                    t,
                    format!("dest-auth-row-{}", dest.id),
                    page_copy::CONNECT_WITH,
                    None,
                    dest.disabled,
                    control,
                ));
            }
            if let Some(line) = &dest.key_only_line {
                detail = detail.child(muted_line(
                    t,
                    format!("dest-key-only-{}", dest.id),
                    line.clone(),
                ));
            }
            if let Some((guidance, link)) = &dest.guidance {
                // Electron: one muted paragraph, the dashboard a small link
                // with the external mark right after the words.
                let mut paragraph = div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        SharedString::from(format!("dest-guidance-{}", dest.id)),
                        guidance.clone(),
                    ));
                if let Some(link) = link {
                    let url = link.url.clone();
                    paragraph = paragraph.child(
                        Button::new(format!("dest-guide-{}", dest.id))
                            .label(link.label.clone())
                            .variant(ButtonVariant::Link)
                            .size(ButtonSize::Xs)
                            .child(div().pl(px(4.)).child(icon(
                                IconName::ArrowSquareOut,
                                12.,
                                hsla(t.primary),
                            )))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    );
                }
                detail = detail.child(paragraph);
            }
            if let Some(quota) = &dest.quota_paused {
                detail = detail.child(
                    Alert::new(format!("dest-quota-{}", dest.id))
                        .variant(AlertVariant::Warning)
                        .title(quota.clone())
                        .action(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    Button::new(format!("dest-quota-key-{}", dest.id))
                                        .label(page_copy::USE_STREAM_KEY)
                                        .variant(ButtonVariant::Outline)
                                        .disabled(dest.disabled)
                                        .on_click({
                                            let entity = entity.clone();
                                            let id = id.clone();
                                            move |_, _, cx| {
                                                entity.update(cx, |this, _| {
                                                    this.set_auth_mode(
                                                        id.clone(),
                                                        "manual-rtmp".to_string(),
                                                    )
                                                })
                                            }
                                        }),
                                )
                                .child(
                                    Button::new(format!("dest-quota-studio-{}", dest.id))
                                        .label(page_copy::YOUTUBE_STREAM_KEY_LINK_LABEL)
                                        .variant(ButtonVariant::Link)
                                        .size(ButtonSize::Xs)
                                        .child(div().pl(px(4.)).child(icon(
                                            IconName::ArrowSquareOut,
                                            12.,
                                            hsla(t.primary),
                                        )))
                                        .on_click(|_, _, cx| {
                                            crate::app::menus::open_url_or_capture(
                                                page_copy::YOUTUBE_STREAM_KEY_URL,
                                                cx,
                                            )
                                        }),
                                ),
                        ),
                );
            }
            if let Some(oauth) = &dest.oauth {
                match oauth {
                    setup::OAuthView::Account(account) => {
                        let platform = dest.platform.clone();
                        let mut row = div().flex().items_center().gap(px(8.)).child(
                            Badge::new(if account.reconnect {
                                page_copy::NEEDS_RECONNECT
                            } else {
                                page_copy::CONNECTED
                            })
                            .variant(if account.reconnect {
                                BadgeVariant::Warning
                            } else {
                                BadgeVariant::Success
                            }),
                        );
                        row = row.child(div().type_scale(text::META).child(static_text_with_id(
                            SharedString::from(format!("dest-account-{}", dest.id)),
                            account.label.clone(),
                        )));
                        if account.reconnect {
                            let platform = platform.clone();
                            row = row.child(
                                Button::new(format!("dest-reconnect-{}", dest.id))
                                    .label(page_copy::RECONNECT)
                                    .variant(ButtonVariant::Outline)
                                    .disabled(dest.disabled)
                                    .on_click({
                                        let entity = entity.clone();
                                        move |_, window, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.begin_connect(platform.clone(), window, cx);
                                            });
                                        }
                                    }),
                            );
                        }
                        if account.can_disconnect {
                            let platform = platform.clone();
                            row = row.child(
                                Button::new(format!("dest-disconnect-{}", dest.id))
                                    .label(page_copy::DISCONNECT)
                                    .variant(ButtonVariant::Outline)
                                    .disabled(dest.disabled)
                                    .on_click({
                                        let entity = entity.clone();
                                        move |_, window, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.ask_disconnect(platform.clone(), window, cx);
                                            });
                                        }
                                    }),
                            );
                        }
                        detail = detail.child(row);
                        if !account.handle.is_empty() {
                            detail = detail.child(muted_line(
                                t,
                                format!("dest-handle-{}", dest.id),
                                account.handle.clone(),
                            ));
                        }
                        if account.reconnect && !account.validation_message.is_empty() {
                            detail = detail.child(muted_line(
                                t,
                                format!("dest-lost-access-{}", dest.id),
                                page_copy::LOST_ACCESS,
                            ));
                        }
                        if let Some(line) = &account.shared_line {
                            detail = detail.child(
                                div()
                                    .type_scale(text::META)
                                    .text_color(hsla(t.muted_foreground))
                                    .child(static_text_with_id(
                                        format!("dest-shared-line-{}", dest.id),
                                        line.clone(),
                                    )),
                            );
                        }
                        if let Some((message, action)) = &account.permissions {
                            let platform = platform.clone();
                            detail = detail.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    // Electron: `gap-3`, the words wrapping beside a `shrink-0` button.
                                    .gap(px(12.))
                                    .child(
                                        muted_line(
                                            t,
                                            format!("dest-permissions-line-{}", dest.id),
                                            message.clone(),
                                        )
                                        .flex_1()
                                        .min_w(px(0.)),
                                    )
                                    .child(
                                        div().flex_none().child(
                                            Button::new(format!("dest-permissions-{}", dest.id))
                                                .label(action.clone())
                                                .variant(ButtonVariant::Outline)
                                                .disabled(dest.disabled)
                                                .on_click({
                                                    let entity = entity.clone();
                                                    move |_, window, cx| {
                                                        entity.update(cx, |this, cx| {
                                                            this.begin_permission_reconnect(
                                                                platform.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                    }
                                                }),
                                        ),
                                    ),
                            );
                        }
                        if let Some(pending) = &account.pending {
                            detail = detail.child(
                                self.sign_in_pending(&dest.id, &platform, pending, t, &entity),
                            );
                        }
                        if let Some(channel) = &account.channel {
                            detail = detail.child(self.channel_row(
                                &dest.id,
                                channel,
                                dest.disabled,
                                cx,
                            ));
                        }
                        if let Some(x_live) = &account.x_live {
                            detail = detail.child(self.x_live_block(
                                &dest.id,
                                x_live,
                                dest.disabled,
                                t,
                                cx,
                            ));
                        }
                    }
                    setup::OAuthView::SignIn {
                        connect_label,
                        connect_enabled,
                        pending,
                        ..
                    } => {
                        let platform = dest.platform.clone();
                        if let Some(pending) = pending {
                            detail = detail.child(
                                self.sign_in_pending(&dest.id, &platform, pending, t, &entity),
                            );
                        } else {
                            detail = detail.child(
                                Button::new(format!("dest-connect-{}", dest.id))
                                    .label(connect_label.clone())
                                    .variant(ButtonVariant::Outline)
                                    .disabled(!*connect_enabled || dest.disabled)
                                    .on_click({
                                        let entity = entity.clone();
                                        move |_, window, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.begin_connect(platform.clone(), window, cx);
                                            });
                                        }
                                    }),
                            );
                        }
                    }
                }
            }
            if let Some(manual) = &dest.manual {
                if let Some(url_input) = self.manual_url_drafts.get(&dest.id) {
                    detail = detail.child(card_field(
                        t,
                        format!("dest-server-{}", dest.id),
                        manual.server_label.clone(),
                        manual.server_description.clone(),
                        dest.disabled,
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Input::new(format!("dest-server-input-{}", dest.id), url_input)
                                    .accessibility_label(manual.server_label.clone())
                                    .disabled(dest.disabled)
                                    .invalid(manual.server_issue.is_some()),
                            )
                            .when(manual.save_url, |row| {
                                let entity = entity.clone();
                                let id = id.clone();
                                let url_input = url_input.clone();
                                row.child(
                                    Button::new(format!("dest-save-url-{}", dest.id))
                                        .label(page_copy::SAVE_URL)
                                        .variant(ButtonVariant::Outline)
                                        .disabled(dest.disabled)
                                        .on_click(move |_, window, cx| {
                                            let url = url_input.read(cx).value().to_string();
                                            entity.update(cx, |this, cx| {
                                                this.request_key_save(
                                                    id.clone(),
                                                    url,
                                                    true,
                                                    window,
                                                    cx,
                                                )
                                            })
                                        }),
                                )
                            })
                            .when(manual.clear_url, |row| {
                                let entity = entity.clone();
                                let id = id.clone();
                                row.child(
                                    Button::new(format!("dest-clear-url-{}", dest.id))
                                        .label(page_copy::CLEAR)
                                        .variant(ButtonVariant::Outline)
                                        .disabled(dest.disabled)
                                        .on_click(move |_, window, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.ask_clear_key(id.clone(), window, cx)
                                            })
                                        }),
                                )
                            }),
                    ));
                    if let Some(issue) = &manual.server_issue {
                        // `FieldError`: its words are a node of their own, so a
                        // screen reader reads them.
                        detail = detail.child(
                            div()
                                .type_scale(text::META)
                                .text_color(hsla(t.destructive))
                                .child(videorc_kit::label::static_text_with_id(
                                    SharedString::from(format!("dest-server-issue-{}", dest.id)),
                                    issue.clone(),
                                )),
                        );
                    }
                }
                if let Some(key_input) = self.manual_key_drafts.get(&dest.id) {
                    // Full URL mode: the key is inside the URL, so there is
                    // no key field (Electron's `!fullUrl`). Restore stays.
                    detail = detail.when(!manual.full_url, |detail| {
                        detail.child(card_field(
                            t,
                            format!("dest-key-{}", dest.id),
                            page_copy::ROW_STREAM_KEY,
                            manual.key_description.clone(),
                            dest.disabled,
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    Input::new(format!("dest-key-input-{}", dest.id), key_input)
                                        .accessibility_label(manual.key_placeholder.clone())
                                        .disabled(dest.disabled),
                                )
                                .when(manual.save_key, |row| {
                                    let entity = entity.clone();
                                    let id = id.clone();
                                    let key_input = key_input.clone();
                                    row.child(
                                        Button::new(format!("dest-save-key-{}", dest.id))
                                            .label(page_copy::SAVE_KEY)
                                            .variant(ButtonVariant::Outline)
                                            .disabled(dest.disabled)
                                            .on_click(move |_, window, cx| {
                                                let key = key_input.read(cx).value().to_string();
                                                entity.update(cx, |this, cx| {
                                                    this.request_key_save(
                                                        id.clone(),
                                                        key,
                                                        false,
                                                        window,
                                                        cx,
                                                    )
                                                })
                                            }),
                                    )
                                })
                                .when(manual.clear_key, |row| {
                                    let entity = entity.clone();
                                    let id = id.clone();
                                    row.child(
                                        Button::new(format!("dest-clear-key-{}", dest.id))
                                            .label(page_copy::CLEAR)
                                            .variant(ButtonVariant::Outline)
                                            .disabled(dest.disabled)
                                            .on_click(move |_, window, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.ask_clear_key(id.clone(), window, cx)
                                                })
                                            }),
                                    )
                                }),
                        ))
                    });
                    if let Some(restore) = &manual.restore {
                        let entity = entity.clone();
                        let id = id.clone();
                        detail = detail.child(
                            Button::new(format!("dest-restore-key-{}", dest.id))
                                .label(restore.clone())
                                .variant(ButtonVariant::Outline)
                                .disabled(dest.disabled)
                                .on_click(move |_, _, cx| {
                                    entity.update(cx, |this, _| this.restore_manual_key(id.clone()))
                                }),
                        );
                    }
                }
            }
        }
        if has_detail {
            card = card.child(detail);
        }
        card
    }
}

fn destination_failure_alert(
    description: String,
    end_livestream: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    continue_streaming: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Alert {
    Alert::new("dest-failure")
        .variant(AlertVariant::Destructive)
        .title(page_copy::FAILURE_TITLE)
        // A text node, so the lines (which destinations, and why) reach
        // screen readers, not only the title (P685).
        .description(static_text_with_id("dest-failure-lines", description))
        .action(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    Button::new("dest-end-live")
                        .label(page_copy::END_LIVESTREAM)
                        .variant(ButtonVariant::Destructive)
                        .on_click(end_livestream),
                )
                .child(
                    Button::new("dest-continue")
                        .label(page_copy::CONTINUE_STREAMING)
                        .variant(ButtonVariant::Outline)
                        .on_click(continue_streaming),
                ),
        )
}

impl Render for DestinationsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Escape can close the kit handle before Cancel's owner cleanup runs;
        // never drop a dirty or saving editor before its guard/confirm runs.
        if self.schedule.as_ref().is_some_and(|e| {
            !e.dialog.is_open() && !e.discard_dialog.is_open() && !e.dirty && !e.saving
        }) {
            self.schedule = None;
        }
        self.ensure_details_inputs(window, cx);
        self.ensure_command_editor(window, cx);
        self.ensure_discord_paste(window, cx);
        let details = self.details.clone();
        self.sync_details_inputs(&details, window, cx);
        self.sync_x_live_edit(window, cx);

        let t = theme::current(window, cx).theme();
        let entity = cx.entity();
        let tabs = PageTabs::new("destinations-views", page_copy::VIEWS_LABEL)
            .tab(page_copy::VIEW_SETUP)
            .tab(page_copy::VIEW_UPCOMING)
            .tab(page_copy::VIEW_DISCORD)
            .selected(self.tab.index())
            .on_select(move |index, _, cx| {
                entity.update(cx, |this, cx| {
                    this.set_tab(DestinationsTab::from_index(index), cx)
                });
            });

        let body = match self.tab {
            DestinationsTab::Setup => {
                let setup = self.setup.clone();
                let has_notices = self.keyring_issue.is_some()
                    || setup.notices.entitlement.is_some()
                    || setup.notices.session_lock.is_some()
                    || setup.notices.failure.is_some()
                    || !setup.notices.scheduled.is_empty()
                    || setup.cap_notice.is_some();
                let mut notices = div().flex().flex_col().gap(px(8.));
                if let Some(issue) = &self.keyring_issue {
                    notices = notices.child(crate::screens::linux_setup::linux_setup_alert(issue));
                }
                if let Some((reason, action)) = &setup.notices.entitlement {
                    let mut alert = Alert::new("dest-entitlement")
                        .variant(AlertVariant::Locked)
                        .title(reason.clone());
                    if action.as_deref() == Some(page_copy::VIEW_PREMIUM) {
                        alert = alert.action(
                            Button::new("view-premium")
                                .label(page_copy::VIEW_PREMIUM)
                                .variant(ButtonVariant::Outline)
                                .on_click(|_, _, cx| {
                                    crate::app::accounts::open_videorc_page(
                                        "https://videorc.com/account",
                                        cx,
                                    )
                                }),
                        );
                    }
                    notices = notices.child(alert);
                }
                if let Some(lock) = &setup.notices.session_lock {
                    notices = notices.child(
                        Alert::new("dest-session-lock")
                            .variant(AlertVariant::Locked)
                            .title(lock.clone()),
                    );
                }
                if let Some(failure) = &setup.notices.failure {
                    let key = failure.key.clone();
                    let entity = cx.entity();
                    notices = notices.child(destination_failure_alert(
                        failure.lines.join("\n"),
                        {
                            let entity = entity.clone();
                            move |_, _, cx| {
                                entity.update(cx, |this, _| this.end_livestream());
                            }
                        },
                        move |_, _, cx| {
                            entity.update(cx, |this, cx| this.dismiss_failure(key.clone(), cx));
                        },
                    ));
                }
                for (target_id, line) in &setup.notices.scheduled {
                    let id = target_id.clone();
                    let entity = cx.entity();
                    let mut alert = Alert::new(format!("dest-scheduled-{target_id}"))
                        .variant(AlertVariant::Warning)
                        .title(line.clone());
                    if setup.notices.scheduled_enabled {
                        alert = alert.action(
                            Button::new(format!("instant-{target_id}"))
                                .label(page_copy::USE_INSTANT_BROADCAST)
                                .variant(ButtonVariant::Outline)
                                .on_click(move |_, _, cx| {
                                    entity.update(cx, |this, cx| this.use_instant(id.clone(), cx))
                                }),
                        );
                    }
                    notices = notices.child(alert);
                }
                if let Some(cap) = &setup.cap_notice {
                    notices = notices.child(
                        Alert::new("dest-cap")
                            .variant(AlertVariant::Warning)
                            .title(cap.clone()),
                    );
                }

                let destinations: Vec<DestinationView> = setup.destinations.clone();
                let mut list = GroupedList::new();
                for dest in &destinations {
                    list = list.item(self.destination_card(dest, t, window, cx));
                }

                // `LIVESTREAM_SETUP_GRID`: the lead column (notices,
                // destinations, stream details, chat commands) and the trail
                // (`GoLivePanel`: output quality, cloud, watchdog, after the
                // stream, ready), side by side from 940 px of page with a
                // hairline between, stacked under a hairline below that.
                // Sections are flush: each carries its own gutter.
                let mut lead = div().flex().flex_col().min_w(px(0.));
                if has_notices {
                    lead = lead.child(
                        notices
                            .p(px(size::GUTTER))
                            .border_b_1()
                            .border_color(hsla(t.border)),
                    );
                }
                let lead = lead
                    .child(
                        PanelSection::new("destinations-list")
                            .title(page_copy::DESTINATIONS)
                            .description(setup.destinations_description.clone())
                            .child(list),
                    )
                    // `XLiveEditSection` while X is live, above Stream details.
                    .children(self.x_live_section(window, cx))
                    .child(self.details_section(&details, setup.controls_disabled, window, cx))
                    .child(
                        div()
                            .id("destinations-chat-commands-reveal")
                            .relative()
                            // `role="group" aria-label="Chat commands"`.
                            .role(gpui::Role::Group)
                            .aria_label("Chat commands")
                            .track_focus(&self.chat_commands_focus)
                            .child(self.chat_commands_section(
                                &self.chat_commands.clone(),
                                window,
                                cx,
                            ))
                            .child(self.reveal_probe(
                                CHAT_COMMANDS_REVEAL.to_string(),
                                self.chat_commands_focus.clone(),
                            )),
                    );
                let mut trail = div()
                    .flex()
                    .flex_col()
                    .min_w(px(0.))
                    .children(self.compatibility_alert(&self.ready.clone(), window, cx))
                    .child(self.quality_section(window, cx));
                if let Some(cloud) = self.cloud.clone() {
                    trail = trail.child(
                        div()
                            .id("destinations-cloud-reveal")
                            .relative()
                            .track_focus(&self.cloud_focus)
                            .child(self.cloud_section(&cloud, window, cx))
                            .child(self.cloud_reveal_probe()),
                    );
                }
                let premium = Self::watchdog_premium(&self.studio);
                if let Some(watchdog) = Self::watchdog_view(&self.watchdog, premium) {
                    trail = trail.child(self.watchdog_section(&watchdog, window, cx));
                }
                let report = Self::stream_report_view(&self.stream_report);
                let trail = trail
                    .child(self.stream_report_section(&report, window, cx))
                    .child(self.ready_section(&self.ready.clone(), window, cx));
                let page_width = window.viewport_size().width - px(SIDEBAR_WIDTH);
                let content = if page_width >= px(SETUP_SPLIT_MIN) {
                    div()
                        .flex()
                        .w_full()
                        .child(
                            lead.w(relative(0.6))
                                .border_r_1()
                                .border_color(hsla(t.border)),
                        )
                        .child(trail.w(relative(0.4)))
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .child(lead)
                        .child(trail.border_t_1().border_color(hsla(t.border)))
                        .into_any_element()
                };
                div()
                    .id("destinations-setup-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.setup_scroll)
                    .child(content)
                    .into_any_element()
            }
            // Upcoming and Discord keep the gutter they had (not in this
            // design pass).
            DestinationsTab::Upcoming => {
                #[cfg(debug_assertions)]
                let state = self
                    .smoke_upcoming
                    .as_ref()
                    .map(|ov| ov.state.clone())
                    .unwrap_or_else(|| self.scheduled.clone());
                #[cfg(not(debug_assertions))]
                let state = self.scheduled.clone();
                div()
                    .p(px(size::GUTTER))
                    .child(self.upcoming_body(&state, window, cx))
                    .into_any_element()
            }
            DestinationsTab::Discord => {
                let details = self.studio.details_now();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let view = discord_view(
                    details.discord.as_ref(),
                    details.discord_preview.as_ref(),
                    details.discord_error.as_deref(),
                    &self.discord_memory,
                    now_ms,
                );
                #[cfg(debug_assertions)]
                let session_active = self.studio.snapshot().session.is_session_active()
                    || details
                        .smoke_discord
                        .as_ref()
                        .is_some_and(|s| s.session_active);
                #[cfg(not(debug_assertions))]
                let session_active = self.studio.snapshot().session.is_session_active();
                #[cfg(debug_assertions)]
                let smoke_connecting = details.smoke_discord.as_ref().is_some_and(|s| s.connecting);
                #[cfg(not(debug_assertions))]
                let smoke_connecting = false;
                div()
                    .p(px(size::GUTTER))
                    .child(self.discord_body(&view, session_active, smoke_connecting, window, cx))
                    .into_any_element()
            }
        };

        let command_dialog = self.command_dialog_element(window, cx);
        let youtube_consent = self.youtube_consent_dialog(window, cx);
        let disconnect = self.disconnect_dialog(window, cx);
        let clear_key = self.clear_key_dialog(cx);
        let key_save = self.key_save_dialog(cx);
        let command_delete = self.command_delete_dialog(cx);
        let discord_remove = self.discord_remove_dialog(cx);
        let schedule = self.schedule_dialog(window, cx);
        let schedule_discard = self.schedule_discard_dialog(window, cx);
        let cancel_event = self.cancel_dialog_element(cx);
        let recover_event = self.recover_dialog_element(cx);
        let start_event = self.start_dialog_element(window, cx);

        div()
            .id("destinations-page")
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.))
            .font_family(FONT)
            .bg(hsla(t.glass_solid))
            .text_color(hsla(t.foreground))
            .type_scale(text::META)
            // `PageTabs`: the strip under the toolbar, and only the view
            // under it scrolls.
            .child(tabs.child(body))
            .child(command_dialog)
            .child(youtube_consent)
            .child(disconnect)
            .child(clear_key)
            .child(key_save)
            .child(command_delete)
            .child(discord_remove)
            .child(schedule)
            .child(schedule_discard)
            .child(cancel_event)
            .child(recover_event)
            .child(start_event)
    }
}

/// Computes the vertical scroll offset needed to bring the Cloud section into
/// view (`scrollIntoView({ block: 'nearest' })`), or `None` when already fully
/// visible or when the viewport cannot scroll.
fn cloud_reveal_offset(
    view: (f32, f32),
    bounds: (f32, f32),
    offset_y: f32,
    max_y: f32,
) -> Option<f32> {
    let (view_top, view_bottom) = view;
    let (top, bottom) = bounds;
    let max_scroll = max_y.max(0.0);
    if max_scroll <= 0.0 || view_bottom <= view_top {
        return None;
    }
    if top >= view_top && bottom <= view_bottom {
        return None;
    }
    let delta = if top < view_top {
        view_top - top
    } else {
        view_bottom - bottom
    };
    Some((offset_y + delta).clamp(-max_scroll, 0.0))
}

/// Focuses `focus` once the current draw is done. A reveal asks for it
/// mid-draw, and the control that asked (the Go Live panel's Open) often
/// stops drawing in that same frame: the window's focus-lost fallback
/// (`tab_focus::keep_focus`) then runs at the end of the draw and moves
/// the focus to the window root, over a focus set during it (P691).
fn focus_after_draw(focus: FocusHandle, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}

/// The Chat commands section's reveal key (`CHAT_COMMANDS_SECTION_ID`).
const CHAT_COMMANDS_REVEAL: &str = "chat-commands-section";

/// Takes a pending reveal when it names `key`, so it runs once.
fn take_reveal(pending: &RefCell<Option<String>>, key: &str) -> bool {
    let mut pending = pending.borrow_mut();
    if pending.as_deref() == Some(key) {
        *pending = None;
        true
    } else {
        false
    }
}

/// Per-destination wrapper element ID so sibling expanded detail nodes (such as
/// repeated `Badge::new("Connected")` static text nodes across two expanded
/// OAuth cards) receive distinct GPUI `GlobalElementId` / AccessKit node IDs.
fn destination_card_id(dest_id: &str) -> SharedString {
    SharedString::from(format!("dest-card-{dest_id}"))
}

/// A manual destination's URL mode changed since the box was last shaped
/// (`None`: the box is new, so it already holds the right text).
fn url_mode_switched(previous_full_url: Option<bool>, full_url: bool) -> bool {
    previous_full_url.is_some_and(|was| was != full_url)
}

#[cfg(test)]
mod cloud_focus_tests {
    use super::{CHAT_COMMANDS_REVEAL, cloud_reveal_offset, destination_card_id, take_reveal};
    use std::cell::RefCell;

    /// The Destinations list has no empty state because it is never empty:
    /// it is the built-in cards (`STREAM_TARGET_DEFS`), which have a switch
    /// but no Remove, and the loader rebuilds every card from them, even
    /// over a stored list with none (a new profile, a hand-edited or damaged
    /// config). Only the debug `studio-capture-configure` fixture can hold
    /// an empty list in memory. If this ever fails, the list needs an
    /// `Empty` with an add action, and Stream details a hint that fits.
    #[test]
    fn the_destinations_list_is_never_empty_after_a_load() {
        use videorc_app_core::livestream::targets::targets;
        use videorc_app_core::studio::capture_config::{STREAM_TARGET_DEFS, load_capture_config};
        let now = "2026-12-19T00:00:00.000Z";
        for stored in [
            None,
            Some(serde_json::json!({ "streaming": { "targets": [] } })),
            Some(serde_json::json!({ "streaming": { "enabled": true } })),
            Some(serde_json::json!({ "streaming": null })),
        ] {
            let loaded = load_capture_config(stored.as_ref(), now);
            assert_eq!(
                targets(&loaded).len(),
                STREAM_TARGET_DEFS.len(),
                "{stored:?} loaded without every built-in destination"
            );
        }
    }

    /// P691/P807: a reveal runs once, and only for the element it names.
    #[test]
    fn a_reveal_is_taken_once_by_the_element_it_names() {
        let pending = RefCell::new(Some(destination_card_id("twitch").to_string()));
        assert!(!take_reveal(&pending, CHAT_COMMANDS_REVEAL));
        assert!(!take_reveal(&pending, "dest-card-kick"));
        assert!(take_reveal(&pending, "dest-card-twitch"));
        assert!(!take_reveal(&pending, "dest-card-twitch"));
        let pending = RefCell::new(Some(CHAT_COMMANDS_REVEAL.to_string()));
        assert!(take_reveal(&pending, CHAT_COMMANDS_REVEAL));
        assert_eq!(*pending.borrow(), None);
    }

    #[test]
    fn destination_card_ids_scope_each_card_uniquely() {
        let ids = ["youtube", "twitch", "kick", "x", "youtube-vertical"];
        let card_ids: Vec<_> = ids.iter().map(|id| destination_card_id(id)).collect();
        for (i, a) in card_ids.iter().enumerate() {
            assert_ne!(
                a.as_ref(),
                format!("dest-{}", ids[i]),
                "card wrapper ID must stay distinct from inner ListRow ID"
            );
            for (j, b) in card_ids.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b, "each destination card needs a distinct wrapper ID");
                }
            }
        }
    }

    #[test]
    fn cloud_reveal_offset_scrolls_cloud_section_into_view() {
        // Already visible: no scroll needed.
        assert_eq!(
            cloud_reveal_offset((0.0, 600.0), (120.0, 320.0), 0.0, 500.0),
            None
        );
        // Below viewport: scrolls down just enough to reveal bottom edge.
        assert_eq!(
            cloud_reveal_offset((0.0, 600.0), (500.0, 750.0), 0.0, 500.0),
            Some(-150.0)
        );
        // Above viewport: scrolls up to reveal top edge.
        assert_eq!(
            cloud_reveal_offset((0.0, 600.0), (-120.0, 80.0), -200.0, 500.0),
            Some(-80.0)
        );
        // Clamped to scroll range.
        assert_eq!(
            cloud_reveal_offset((0.0, 600.0), (900.0, 1200.0), 0.0, 400.0),
            Some(-400.0)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn the_url_box_starts_again_only_when_the_url_mode_switches() {
        assert!(
            !url_mode_switched(None, true),
            "a new box already holds its text"
        );
        assert!(!url_mode_switched(Some(false), false));
        assert!(!url_mode_switched(Some(true), true));
        assert!(url_mode_switched(Some(false), true));
        assert!(url_mode_switched(Some(true), false));
    }

    struct FailureBanner;

    impl Render for FailureBanner {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            destination_failure_alert(
                "A destination went off air.".into(),
                |_, _, _| {},
                |_, _, _| {},
            )
        }
    }

    #[gpui::test]
    fn destination_failure_alert_renders_both_actions(cx: &mut TestAppContext) {
        cx.update(videorc_kit::init);
        let (_, window) = cx.add_window_view(|_, _| FailureBanner);
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        let tree = window.update(|window, _| {
            window
                .debug_a11y_tree_json()
                .expect("the banner produced an accessibility tree")
        });
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
        let nodes = tree["nodes"].as_object().unwrap();
        for label in [page_copy::END_LIVESTREAM, page_copy::CONTINUE_STREAMING] {
            assert!(
                nodes.values().any(|node| {
                    node["aria"]["role"] == "Button" && node["aria"]["label"] == label
                }),
                "missing rendered button: {label}"
            );
        }
    }

    /// The page's own After the stream section, signed in.
    struct AfterTheStream(Entity<DestinationsPanel>, StreamReportStore);

    impl Render for AfterTheStream {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let view = DestinationsPanel::stream_report_view(&self.1);
            self.0.update(cx, |panel, cx| {
                panel.stream_report_section(&view, window, cx)
            })
        }
    }

    /// "Save my streams on …" and the text under it name the site the Open
    /// below them opens, also while `videorc.com` can't be reached (W111).
    #[gpui::test]
    fn the_saved_streams_labels_name_the_site_that_opens(cx: &mut TestAppContext) {
        use crate::test_backend::{self, press, reaches, sites_named};
        use videorc_app_core::livestream::stream_report::{OPEN, State};
        use videorc_protocol::web_hosts::WEB_ORIGINS;

        cx.update(videorc_kit::init);
        let runtime = test_backend::runtime();
        let _entered = runtime.enter();
        let (backend, studio) = test_backend::studio_alone();
        let accounts = test_backend::install_accounts(&runtime, &backend, &studio, cx);
        let panel = cx.new(|cx| {
            DestinationsPanel::new(
                studio.clone(),
                runtime.handle().clone(),
                backend.subscribe(),
                std::env::temp_dir().join("videorc-destinations-sites"),
                cx,
            )
        });
        let mut report = StreamReportStore::default();
        let request = report.section.read_started();
        let state = State {
            signed_in: true,
            enabled: Some(true),
            history: Some(true),
            ..State::default()
        };
        report.section.answered(request, state);
        let (_, window) = cx.add_window_view(|_, _| AfterTheStream(panel, report));
        // There and back: the labels follow the site, whichever was first.
        for origin in [WEB_ORIGINS[0], WEB_ORIGINS[1], WEB_ORIGINS[0]] {
            reaches(&accounts, origin);
            let site = origin.strip_prefix("https://www.").unwrap();
            let named = sites_named(window);
            for start in [
                format!("Save my streams on {site}"),
                format!("Keeps each stream's report on {site}/live for 90 days"),
            ] {
                assert!(
                    named.iter().any(|text| text.starts_with(&start)),
                    "no {start:?} in {named:?}"
                );
            }
            assert!(named.iter().all(|text| text.contains(site)), "{named:?}");
            press(window, "button", OPEN);
            assert_eq!(window.opened_url(), Some(format!("{origin}/live")));
        }
    }

    /// The connection lands while the page shows, before its task's first
    /// turn, and nothing changes after that.
    #[gpui::test]
    fn a_connection_made_before_the_page_listened_still_shows(cx: &mut TestAppContext) {
        use crate::test_backend;

        let runtime = test_backend::runtime();
        let _entered = runtime.enter();
        let (backend, studio) = test_backend::studio_alone();
        let panel = cx.new(|cx| {
            let mut panel = DestinationsPanel::new(
                studio.clone(),
                runtime.handle().clone(),
                backend.subscribe(),
                std::env::temp_dir().join("videorc-destinations-listen"),
                cx,
            );
            panel.active = true;
            assert!(!panel.connected);
            test_backend::land(&studio, test_backend::ready());
            panel
        });
        cx.run_until_parked();
        assert!(panel.read_with(cx, |panel, _| panel.connected));
    }
}
