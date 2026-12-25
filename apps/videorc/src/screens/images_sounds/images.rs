//! Images ⇧⌘G: Backgrounds, Banners and Takeovers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, DragMoveEvent, Entity, ExternalPaths, FocusHandle, Focusable, ImageSource,
    KeyDownEvent, ObjectFit, PathPromptOptions, Role, SharedString, Task, WeakEntity, Window, div,
    img, prelude::*, px,
};
use gpui_base::input::InputEvent;

use crate::screens::dialogs::submit_on_enter;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::watch;
use videorc_app_core::assets::{
    self, BackgroundAsset, BackgroundAssetKind, BackgroundAssetRegistry, BackgroundFit,
    BackgroundImportTarget, BackgroundStyle, BackgroundStylePatch, BannerImportKind, ImportPhase,
    LiveBackgroundSettingsPatch, background_import_target, create_imported_asset,
    default_background_style, live_background_still_for, remove_slot_needs_confirm, slot_asset,
    slot_name, wants_live_background_status,
};
use videorc_app_core::client::methods::CompositorStatusGet;
use videorc_app_core::nav::PageId;
use videorc_app_core::protocol::{Banner, StreamScreen};
use videorc_app_core::resources::{
    capability::{IssueOptions, ResourceKind},
    issue_capability,
};
use videorc_app_core::scenes::background::{
    MANAGED_BACKGROUND_ROOT, bundled_background_name, encode_uri_component,
};
use videorc_app_core::studio::StudioBackend;
use videorc_app_core::studio::camera_background_view;
use videorc_app_core::studio::scene_editor::{
    BACKGROUND_NOT_APPLIED, BACKGROUND_NOT_APPLIED_CODE, BACKGROUND_TRY_AGAIN, banner_refusal,
};
use videorc_app_core::studio::scene_switch::SwitchRefusal;
use videorc_app_core::user_error::{Failure, UserErrorContext, toast_user_error};
use videorc_app_core::{BackendClient, BackendState, Studio};
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogHandle, DialogSize};
use videorc_kit::dropdown_menu::MenuShortcut;
use videorc_kit::empty::Empty;
use videorc_kit::icon::{IconName, icon};
use videorc_kit::input::{Input, InputState};
use videorc_kit::kebab_menu::{KEBAB_HOST, KebabMenu, KebabMenuItem, KebabReveal};
use videorc_kit::list_row::{GroupedList, GroupedRow, ListRow};
use videorc_kit::media_card::MediaCard;
use videorc_kit::page::Gallery;
use videorc_kit::panel_section::PanelSection;
use videorc_kit::scroll_area::ScrollArea;
use videorc_kit::section_label::SectionLabel;
use videorc_kit::spinner::Spinner;
use videorc_kit::theme::{self, FONT, TypeScale, hsla};
use videorc_kit::tokens::{Theme, radius, size, text};

use super::backgrounds::{
    BackgroundStyleSliders, CameraDoor, LiveStyleSliders, NAME_FEATHER_PX,
    PendingBackgroundReplace, StyleTarget, background_slot_tile, background_style_popover,
    live_background_style_popover, picture_chrome, picture_name_strip,
    remove_background_confirm_copy, replace_background_dialog, replace_with_camera_line,
    strip_control_chip,
};
use super::import_errors::{
    ImportFailure, import_failure_notice, log_handover_failures, no_refusal,
};
use crate::app::shell::Shell;

pub type AppStudio = Studio<BackendClient>;

/// One toast per importer, replaced by its next (`toastUserError`'s ids).
const BANNER_IMPORT_TOAST_ID: &str = "banner-import";
const TAKEOVER_IMPORT_TOAST_ID: &str = "takeover-import";
const BACKGROUND_IMPORT_TOAST_ID: &str = "background-import";

/// Maximum banner name length (`BANNER_NAME_MAX_CHARS` in Electron & backend).
const BANNER_NAME_MAX_CHARS: usize = 40;

/// How often the Images page asks how the live background draws while it
/// shows one: the pace the backend's own `compositor.status` keeps at idle.
const LIVE_STATUS_POLL: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DropEdge {
    Before,
    After,
}

#[derive(Clone)]
struct BannerDrag {
    id: String,
    index: usize,
    name: SharedString,
}

impl Render for BannerDrag {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::resolve(None, window, cx);
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(radius::CHIP))
            .border_1()
            .border_color(hsla(t.glass_float_rim))
            .bg(hsla(t.glass_float))
            .text_color(hsla(t.foreground))
            .type_scale(text::META)
            .child(self.name.clone())
    }
}

struct InlineBannerRename {
    id: String,
    original_name: String,
    input: Entity<InputState>,
    ready: bool,
    canceled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoadState {
    Loading,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenameKind {
    Banner,
    Takeover,
    Background,
}

#[derive(Clone)]
enum PendingDelete {
    Banner {
        id: String,
    },
    Takeover {
        id: String,
        name: String,
    },
    BackgroundSlot {
        slot_id: String,
        name: String,
        applied: bool,
        /// Plan 264 C2: a curated picture: nothing is deleted.
        builtin: bool,
        /// Plan 264 C2: a camera shows this picture; it turns off.
        camera: bool,
    },
    /// Plan 264 C2: Replace image… on a picture a camera shows asks first,
    /// then picks the new image.
    ReplaceCameraPicture {
        slot_id: String,
        name: String,
    },
}

#[derive(Debug, Clone)]
enum BackgroundRetry {
    Slot(Option<String>),
    Live(Option<String>),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackgroundImportAnswer {
    id: String,
    asset_file_name: String,
    thumbnail_file_name: Option<String>,
}

pub struct ImagesPanel {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    backend: watch::Receiver<BackendState>,
    user_data_dir: PathBuf,
    connected: bool,
    session_active: bool,
    banners: Vec<Banner>,
    banners_state: LoadState,
    takeovers: Vec<StreamScreen>,
    takeovers_state: LoadState,
    banner_import: ImportPhase,
    banner_kind: BannerImportKind,
    takeover_importing: bool,
    background_importing: bool,
    background_pending: Option<String>,
    background_active: Option<Value>,
    background_refusal: Option<SwitchRefusal>,
    background_retry: Option<BackgroundRetry>,
    pub(super) registry: BackgroundAssetRegistry,
    /// Plan 264 C1: the selected camera as Images' camera door sees it,
    /// kept so a camera or Background change repaints the tiles.
    pub(super) camera_door: CameraDoor,
    load_epoch: u64,
    rename: DialogHandle,
    rename_kind: RenameKind,
    rename_id: Option<String>,
    rename_input: Option<Entity<InputState>>,
    inline_banner_rename: Option<InlineBannerRename>,
    banner_focus: HashMap<String, FocusHandle>,
    banner_drag: Option<(usize, usize)>,
    delete: DialogHandle,
    pending_delete: Option<PendingDelete>,
    deleting_banner: bool,
    pub(super) replace_dialog: DialogHandle,
    pub(super) pending_replace: Option<PendingBackgroundReplace>,
    pub(super) style_sliders: Option<BackgroundStyleSliders>,
    /// Each live background's Visibility and Dim sliders (P1286).
    pub(super) live_style: HashMap<&'static str, LiveStyleSliders>,
    /// The live background whose Adjust style is open: its tile keeps the
    /// control shown, as Electron's `data-popup-open` does.
    live_style_open: Option<&'static str>,
    /// The compositor's word on the live background it draws (`liveBackgroundStatus`).
    live_status: Option<videorc_app_core::protocol::LiveBackgroundStatus>,
    /// Asks the compositor for `live_status` while the page shows
    /// (`set_active` starts and drops it).
    live_status_poll: Option<Task<()>>,
    shell: Option<WeakEntity<Shell>>,
    #[cfg(debug_assertions)]
    smoke_scene_banners_seed: Option<videorc_app_core::studio::SmokeSceneBannersParitySeed>,
    #[cfg(debug_assertions)]
    smoke_open_replace_pending: bool,
}

impl ImagesPanel {
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        backend: watch::Receiver<BackendState>,
        user_data_dir: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::cameras::on_background_limits(cx, |panel, cx| panel.rebuild(cx));
        // Before the first look below: a receiver made in its task counts
        // what changed until that task's first turn as seen, and with nothing
        // after it the page would keep showing what was.
        let mut studio_rx = studio.watch();
        cx.spawn(async move |this, cx| {
            loop {
                if studio_rx.changed().await.is_err() {
                    break;
                }
                let _ = this.update(cx, |panel, cx| panel.rebuild(cx));
            }
        })
        .detach();
        #[cfg(debug_assertions)]
        {
            let smoke_studio = studio.clone();
            cx.spawn(async move |this, cx| {
                let mut seeds = smoke_studio.smoke_scene_banners_parity();
                while seeds.changed().await.is_ok() {
                    let seed = seeds.borrow_and_update().clone();
                    if this
                        .update(cx, |panel, cx| {
                            panel.apply_smoke_scene_banners_seed(seed, cx);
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
        let initial_smoke_seed = studio.smoke_scene_banners_parity_now();
        let mut panel = Self {
            studio,
            runtime,
            backend,
            user_data_dir,
            connected: false,
            session_active: false,
            banners: Vec::new(),
            banners_state: LoadState::Loading,
            takeovers: Vec::new(),
            takeovers_state: LoadState::Loading,
            banner_import: ImportPhase::Idle,
            banner_kind: BannerImportKind::Image,
            takeover_importing: false,
            background_importing: false,
            background_pending: None,
            camera_door: CameraDoor::default(),
            background_active: None,
            background_refusal: None,
            background_retry: None,
            registry: BackgroundAssetRegistry::default(),
            load_epoch: 0,
            rename: DialogHandle::new(false),
            rename_kind: RenameKind::Banner,
            rename_id: None,
            rename_input: None,
            inline_banner_rename: None,
            banner_focus: HashMap::new(),
            banner_drag: None,
            delete: DialogHandle::new(false),
            pending_delete: None,
            deleting_banner: false,
            replace_dialog: DialogHandle::new(false),
            pending_replace: None,
            style_sliders: None,
            live_style: HashMap::new(),
            live_style_open: None,
            live_status: None,
            live_status_poll: None,
            shell: None,
            #[cfg(debug_assertions)]
            smoke_scene_banners_seed: initial_smoke_seed.clone(),
            #[cfg(debug_assertions)]
            smoke_open_replace_pending: initial_smoke_seed
                .as_ref()
                .and_then(|s| s.open_replace_background)
                == Some(true),
        };
        panel.rebuild(cx);
        panel.refresh(cx);
        panel
    }

    #[cfg(debug_assertions)]
    fn apply_smoke_scene_banners_seed(
        &mut self,
        seed: Option<videorc_app_core::studio::SmokeSceneBannersParitySeed>,
        cx: &mut Context<Self>,
    ) {
        let open_replace = seed.as_ref().and_then(|s| s.open_replace_background) == Some(true);
        self.smoke_scene_banners_seed = seed;
        self.smoke_open_replace_pending = open_replace;
        if !open_replace
            && self
                .pending_replace
                .as_ref()
                .is_some_and(|p| p.asset.id == "smoke-bg-new")
        {
            self.pending_replace = None;
        }
        cx.notify();
    }

    fn rename_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(input) = &self.rename_input {
            return input.clone();
        }
        // Enter is the dialog's Confirm, answered around the field
        // (`submit_on_enter`): a `PressEnter` here ran after the Dialog had
        // closed, and on an empty name closed it where Save keeps it open.
        let input = cx.new(|cx| InputState::new(window, cx));
        self.rename_input = Some(input.clone());
        input
    }

    pub fn bind_shell(&mut self, shell: WeakEntity<Shell>) {
        self.shell = Some(shell);
    }

    /// The page opens or closes. Opening reads the banners and takeovers
    /// again (another page may have changed them) and starts asking how the
    /// live background draws; closing stops asking and forgets the answer.
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if active {
            self.refresh(cx);
            self.start_live_status_poll(cx);
        } else {
            // Dropping the task stops the questions.
            self.live_status_poll = None;
            if self.live_status.take().is_some() {
                cx.notify();
            }
        }
    }

    /// Whether the page asks the compositor how it draws the live background
    /// now: the backend is there and the scene's background is a live one.
    fn live_status_wanted(&self) -> bool {
        self.studio.is_connected() && wants_live_background_status(self.background_active.as_ref())
    }

    /// How the compositor draws the live background on the scene (a still
    /// frame and why), for that background's Adjust style. The app's socket
    /// doesn't hear `compositor.status` (main.rs `backend_events` leaves it
    /// out: one every 2 s, ~2.3 KB each, to every page), so while the
    /// page shows it asks every [`LIVE_STATUS_POLL`], and only with a live
    /// background on the scene (`live_status_wanted`). Redraws only when the
    /// answer changes; it is forgotten while not asked for.
    fn start_live_status_poll(&mut self, cx: &mut Context<Self>) {
        if self.live_status_poll.is_some() {
            return;
        }
        let client = self.studio.backend().clone();
        let runtime = self.runtime.clone();
        self.live_status_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(wanted) = this.update(cx, |panel, cx| {
                    let wanted = panel.live_status_wanted();
                    if !wanted && panel.live_status.take().is_some() {
                        cx.notify();
                    }
                    wanted
                }) else {
                    break;
                };
                if wanted {
                    let call = client.clone();
                    let live = match runtime
                        .spawn(async move { call.call::<CompositorStatusGet>(&()).await })
                        .await
                    {
                        Ok(Ok(status)) => status.live_background,
                        _ => None,
                    };
                    let alive = this.update(cx, |panel, cx| {
                        // The scene or the backend may have changed meanwhile.
                        let live = live.filter(|_| panel.live_status_wanted());
                        if panel.live_status != live {
                            panel.live_status = live;
                            cx.notify();
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                }
                cx.background_executor().timer(LIVE_STATUS_POLL).await;
            }
        }));
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let connected = self.studio.is_connected();
        let snapshot = self.studio.snapshot();
        // Electron's `isSessionActive`: a Clips-only ring is never a session.
        let session_active =
            snapshot.session.phase.is_active() && !snapshot.session.status.replay_only;
        let background_changed = self.background_active != snapshot.scenes.working_background;
        let registry_changed = self.registry != snapshot.background_registry;
        self.background_active = snapshot.scenes.working_background;
        self.registry = snapshot.background_registry;
        let was = self.connected;
        if self.connected != connected || self.session_active != session_active {
            self.connected = connected;
            self.session_active = session_active;
            if connected && !was {
                self.refresh(cx);
            }
            if !connected {
                self.banners_state = LoadState::Loading;
                self.takeovers_state = LoadState::Loading;
            }
            cx.notify();
        }
        let camera_door = self.read_camera_door();
        let camera_changed = self.camera_door != camera_door;
        self.camera_door = camera_door;
        // Scene commits and registry updates must repaint tiles even while idle.
        if background_changed || registry_changed || camera_changed {
            cx.notify();
        }
        // The compositor's word belongs to the live background and the
        // backend it came from: a scene that moved off it, or a backend that
        // went away, forgets it at once rather than at the next poll.
        if !self.live_status_wanted() && self.live_status.take().is_some() {
            cx.notify();
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.connected {
            return;
        }
        self.load_epoch = self.load_epoch.wrapping_add(1);
        let epoch = self.load_epoch;
        if self.banners_state != LoadState::Ready {
            self.banners_state = LoadState::Loading;
        }
        if self.takeovers_state != LoadState::Ready {
            self.takeovers_state = LoadState::Loading;
        }
        cx.notify();

        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let banners = runtime
                .spawn({
                    let studio = studio.clone();
                    async move {
                        match studio.banners().await {
                            Ok(value) => parse_banners(value),
                            Err(_) => None,
                        }
                    }
                })
                .await
                .ok()
                .flatten();
            let takeovers = runtime
                .spawn({
                    let studio = studio.clone();
                    async move { studio.backend().screens_list().await.ok() }
                })
                .await
                .ok()
                .flatten();
            let _ = this.update(cx, |panel, cx| {
                if panel.load_epoch != epoch {
                    return;
                }
                match banners {
                    Some(list) => {
                        panel.banners = list;
                        panel.banners_state = LoadState::Ready;
                    }
                    None => panel.banners_state = LoadState::Failed,
                }
                match takeovers {
                    Some(list) => {
                        panel.takeovers = list;
                        panel.takeovers_state = LoadState::Ready;
                    }
                    None => panel.takeovers_state = LoadState::Failed,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn banner_request(&self, method: &'static str, params: Value, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let _ = runtime
                .spawn(async move {
                    let _ = studio.backend().scene_request(method, params).await;
                })
                .await;
            let _ = this.update(cx, |panel, cx| panel.refresh(cx));
        })
        .detach();
    }

    fn screens_request(&self, method: &'static str, params: Value, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let _ = runtime
                .spawn(async move {
                    let _ = studio.backend().sources_request(method, params).await;
                })
                .await;
            let _ = this.update(cx, |panel, cx| panel.refresh(cx));
        })
        .detach();
    }

    fn toggle_banner(&mut self, id: String, shown: bool, cx: &mut Context<Self>) {
        if shown {
            self.banner_request("banners.hide", json!({ "id": id }), cx);
        } else {
            self.banner_request("banners.show", json!({ "id": id }), cx);
        }
    }

    fn banner_focus_handle(&mut self, id: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.banner_focus
            .entry(id.to_string())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    fn move_banner_to(&mut self, id: String, to: usize, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.banners.iter().map(|b| b.id.clone()).collect();
        let Some(next_ids) = reorder_banner_ids(&ids, &id, to) else {
            return;
        };
        if let Some(from) = self.banners.iter().position(|b| b.id == id) {
            let clamped = to.min(self.banners.len().saturating_sub(1));
            let moved = self.banners.remove(from);
            self.banners.insert(clamped, moved);
            cx.notify();
        }
        self.banner_request("banners.reorder", json!({ "ids": next_ids }), cx);
    }

    fn move_banner(&mut self, id: String, earlier: bool, cx: &mut Context<Self>) {
        let Some(from) = self.banners.iter().position(|entry| entry.id == id) else {
            return;
        };
        let to = if earlier {
            from.saturating_sub(1)
        } else {
            (from + 1).min(self.banners.len().saturating_sub(1))
        };
        self.move_banner_to(id, to, cx);
    }

    fn move_takeover(&mut self, id: String, earlier: bool, cx: &mut Context<Self>) {
        let mut ids: Vec<String> = self.takeovers.iter().map(|s| s.id.clone()).collect();
        let Some(from) = ids.iter().position(|entry| entry == &id) else {
            return;
        };
        let to = if earlier {
            from.saturating_sub(1)
        } else {
            (from + 1).min(ids.len().saturating_sub(1))
        };
        if from == to {
            return;
        }
        ids.swap(from, to);
        self.screens_request("screens.reorder", json!({ "screenIds": ids }), cx);
    }

    /// Inline banner rename (`banners-section.tsx:381-405`, P613): Enter or
    /// blur commits (trimmed, 1..=40 chars, unchanged ignored); Escape cancels.
    fn start_inline_banner_rename(
        &mut self,
        banner: &Banner,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let banner_id = banner.id.clone();
        let original_name = banner.name.clone();
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |state, cx| {
            state.set_value(original_name.clone(), window, cx);
        });
        cx.subscribe_in(
            &input,
            window,
            move |panel, input_entity, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let current = input_entity.read(cx).value().to_string();
                    if current.chars().count() > BANNER_NAME_MAX_CHARS {
                        let clamped: String = current.chars().take(BANNER_NAME_MAX_CHARS).collect();
                        input_entity.update(cx, |state, cx| {
                            state.set_value(clamped, window, cx);
                        });
                    }
                }
                InputEvent::PressEnter { .. } => {
                    panel.commit_inline_banner_rename(true, window, cx);
                }
                InputEvent::Blur => {
                    let should_commit = panel
                        .inline_banner_rename
                        .as_ref()
                        .is_some_and(|r| r.id == banner_id && r.ready && !r.canceled);
                    if should_commit {
                        panel.commit_inline_banner_rename(false, window, cx);
                    }
                }
                _ => {}
            },
        )
        .detach();
        self.banner_drag = None;
        self.inline_banner_rename = Some(InlineBannerRename {
            id: banner.id.clone(),
            original_name,
            input: input.clone(),
            ready: false,
            canceled: false,
        });
        let entity = cx.entity().downgrade();
        let focus_id = banner.id.clone();
        window.defer(cx, move |window, cx| {
            let _ = entity.update(cx, |panel, cx| {
                if let Some(inline) = panel.inline_banner_rename.as_mut()
                    && inline.id == focus_id
                {
                    inline.ready = true;
                    inline.input.read(cx).focus_handle(cx).focus(window, cx);
                }
            });
        });
        cx.notify();
    }

    fn commit_inline_banner_rename(
        &mut self,
        restore_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(inline) = self.inline_banner_rename.take() else {
            return;
        };
        if inline.canceled {
            if restore_focus {
                self.banner_focus_handle(&inline.id, cx).focus(window, cx);
            }
            cx.notify();
            return;
        }
        let draft = inline.input.read(cx).value().to_string();
        if let Some(next) = normalize_banner_rename(&draft, &inline.original_name) {
            if let Some(banner) = self.banners.iter_mut().find(|b| b.id == inline.id) {
                banner.name = next.clone();
            }
            self.banner_request(
                "banners.update",
                json!({ "id": inline.id, "name": next }),
                cx,
            );
        }
        if restore_focus {
            self.banner_focus_handle(&inline.id, cx).focus(window, cx);
        }
        cx.notify();
    }

    fn cancel_inline_banner_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(inline) = self.inline_banner_rename.as_mut() {
            inline.canceled = true;
        }
        if let Some(inline) = self.inline_banner_rename.take() {
            self.banner_focus_handle(&inline.id, cx).focus(window, cx);
            cx.notify();
        }
    }

    fn open_rename_takeover(
        &mut self,
        screen: &StreamScreen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rename_kind = RenameKind::Takeover;
        self.rename_id = Some(screen.id.clone());
        let input = self.rename_input(window, cx);
        input.update(cx, |input, cx| {
            input.set_value(screen.name.clone(), window, cx);
        });
        self.rename.open(window, cx);
    }

    pub(super) fn open_rename_background(
        &mut self,
        asset_id: String,
        current_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rename_kind = RenameKind::Background;
        self.rename_id = Some(asset_id);
        let input = self.rename_input(window, cx);
        input.update(cx, |input, cx| {
            input.set_value(current_name, window, cx);
        });
        self.rename.open(window, cx);
    }

    fn save_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.rename_id.clone() else {
            return;
        };
        let Some(input) = self.rename_input.clone() else {
            return;
        };
        let name = input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let kind = self.rename_kind;
        self.rename.close(window, cx);
        self.rename_id = None;
        match kind {
            RenameKind::Banner => {
                self.banner_request("banners.update", json!({ "id": id, "name": name }), cx);
            }
            RenameKind::Takeover => {
                self.screens_request(
                    "screens.rename",
                    json!({ "screenId": id, "name": name }),
                    cx,
                );
            }
            RenameKind::Background => {
                let studio = self.studio.clone();
                let runtime = self.runtime.clone();
                cx.spawn(async move |_, _| {
                    let _ = runtime
                        .spawn(async move {
                            let _ = studio.rename_background_asset(&id, &name).await;
                        })
                        .await;
                })
                .detach();
            }
        }
    }

    fn ask_delete_banner(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_delete = Some(PendingDelete::Banner { id });
        self.delete.open(window, cx);
    }

    fn ask_delete_takeover(
        &mut self,
        id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_delete = Some(PendingDelete::Takeover { id, name });
        self.delete.open(window, cx);
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.deleting_banner {
            return;
        }
        let Some(pending) = self.pending_delete.clone() else {
            return;
        };
        match pending {
            PendingDelete::Banner { id } => {
                self.deleting_banner = true;
                cx.notify();
                let studio = self.studio.clone();
                let runtime = self.runtime.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let _ = runtime
                        .spawn(async move {
                            let _ = studio
                                .backend()
                                .scene_request("banners.delete", json!({ "id": id }))
                                .await;
                        })
                        .await;
                    let _ = this.update_in(cx, |panel, window, cx| {
                        panel.deleting_banner = false;
                        panel.pending_delete = None;
                        panel.delete.close(window, cx);
                        panel.refresh(cx);
                    });
                })
                .detach();
            }
            PendingDelete::Takeover { id, .. } => {
                self.pending_delete = None;
                self.delete.close(window, cx);
                self.screens_request("screens.delete", json!({ "screenId": id }), cx);
            }
            PendingDelete::BackgroundSlot { slot_id, .. } => {
                self.pending_delete = None;
                self.delete.close(window, cx);
                self.remove_background_slot(slot_id, cx);
            }
            PendingDelete::ReplaceCameraPicture { slot_id, .. } => {
                self.pending_delete = None;
                self.delete.close(window, cx);
                self.import_background(Some(slot_id), window, cx);
            }
        }
    }

    fn open_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shell) = self.shell.clone() {
            let _ = shell.update(cx, |shell, cx| {
                shell.open_page(PageId::Sources, window, cx);
            });
        }
    }

    fn place_on_scene(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shell) = self.shell.clone() {
            let _ = shell.update(cx, |shell, cx| {
                shell.open_page(PageId::Layouts, window, cx);
            });
        }
    }

    fn import_banner(&mut self, kind: BannerImportKind, cx: &mut Context<Self>) {
        if self.banner_import != ImportPhase::Idle
            || assets::banner_kind_import_blocked_reason(
                kind,
                false,
                ImportPhase::Idle,
                self.banners.len(),
            )
            .is_some()
        {
            return;
        }
        self.banner_kind = kind;
        self.banner_import = ImportPhase::Choosing;
        cx.notify();
        let html = kind == BannerImportKind::Html;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            // Folder HTML overlays need `input-directory` (not in app-core yet);
            // a single .html file still imports.
            directories: false,
            multiple: false,
            prompt: Some(
                if html {
                    assets::IMPORT_HTML
                } else {
                    assets::IMPORT_IMAGE
                }
                .into(),
            ),
        });
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        let backend = self.backend.clone();
        let method = if html {
            "banners.importHtml"
        } else {
            "banners.importImage"
        };
        cx.spawn(async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = path else {
                let _ = this.update(cx, |panel, cx| {
                    panel.banner_import = ImportPhase::Idle;
                    cx.notify();
                });
                return;
            };
            let _ = this.update(cx, |panel, cx| {
                panel.banner_import = ImportPhase::Importing;
                cx.notify();
            });
            let job = runtime.spawn(async move {
                let bootstrap = backend
                    .borrow()
                    .bootstrap()
                    .cloned()
                    .ok_or(ImportFailure::Offline)?;
                let (_, issued) = issue_capability(
                    &bootstrap,
                    &path,
                    ResourceKind::InputFile,
                    IssueOptions::default(),
                )
                .await
                .map_err(ImportFailure::Handover)?;
                studio
                    .backend()
                    .scene_request(method, json!({ "sourceCapability": issued.capability_id }))
                    .await
                    .map_err(ImportFailure::Rpc)?;
                Ok::<(), ImportFailure>(())
            });
            let failures = match job.await {
                Ok(Ok(())) => Vec::new(),
                Ok(Err(failure)) => vec![failure],
                Err(_) => vec![ImportFailure::Handover("the import task stopped".into())],
            };
            let _ = this.update(cx, |panel, cx| {
                panel.banner_import = ImportPhase::Idle;
                log_handover_failures(&failures, "banner import");
                // `reportBannerError`: a refusal is a warning with its
                // sentence, anything else the usual failure.
                if let Some(notice) = import_failure_notice(
                    &failures,
                    banner_refusal,
                    UserErrorContext {
                        action: "import",
                        object: "the banner",
                    },
                    BANNER_IMPORT_TOAST_ID,
                ) {
                    panel.studio.post_press_answers(vec![notice]);
                }
                panel.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn import_takeovers(&mut self, cx: &mut Context<Self>) {
        if self.takeover_importing || !self.connected {
            return;
        }
        self.takeover_importing = true;
        cx.notify();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(assets::IMPORT_TAKEOVERS.into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match picked.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => paths,
                _ => {
                    let _ = this.update(cx, |panel, cx| {
                        panel.takeover_importing = false;
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |panel, cx| panel.run_takeover_import(paths, cx));
        })
        .detach();
    }

    /// Files dropped on Takeovers (Electron's `takeoverDropHandlers`): the
    /// same import as "Import images…" once the drop passes Electron's
    /// checks, or its refusal as a toast.
    fn drop_takeovers(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() || self.takeover_importing || !self.connected {
            return;
        }
        if let Some(refusal) = assets::dropped_takeover_refusal(&paths, |path| path.is_file()) {
            let context = UserErrorContext {
                action: "import",
                object: "the images",
            };
            let failure = Failure::Sentence {
                text: refusal,
                warning: true,
            };
            if let Some(notice) = toast_user_error(
                failure,
                context,
                videorc_app_core::assets::copy::TAKEOVER_DROP_REFUSED_ID,
            ) {
                self.studio.post_press_answers(vec![notice]);
            }
            return;
        }
        self.takeover_importing = true;
        cx.notify();
        self.run_takeover_import(paths, cx);
    }

    /// Imports `paths` one by one; `takeover_importing` is already on. A
    /// file that fails doesn't stop the rest (`runTakeoverBatch`); the batch
    /// raises one toast, the first failure's.
    fn run_takeover_import(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        let backend = self.backend.clone();
        let picked = paths.len();
        cx.spawn(async move |this, cx| {
            let job = runtime.spawn(async move {
                let mut failures = Vec::new();
                for path in paths {
                    let one = async {
                        let bootstrap = backend
                            .borrow()
                            .bootstrap()
                            .cloned()
                            .ok_or(ImportFailure::Offline)?;
                        let (_, issued) = issue_capability(
                            &bootstrap,
                            &path,
                            ResourceKind::InputFile,
                            IssueOptions::default(),
                        )
                        .await
                        .map_err(ImportFailure::Handover)?;
                        studio
                            .backend()
                            .sources_request(
                                // Plan 268: a video becomes a video takeover.
                                videorc_app_core::assets::takeover_import_method(&path),
                                json!({ "sourceCapability": issued.capability_id }),
                            )
                            .await
                            .map_err(ImportFailure::Rpc)?;
                        Ok::<(), ImportFailure>(())
                    };
                    if let Err(failure) = one.await {
                        let stop = failure.stops_batch(no_refusal);
                        failures.push(failure);
                        if stop {
                            break;
                        }
                    }
                }
                failures
            });
            let failures = job.await.unwrap_or_else(|_| {
                vec![ImportFailure::Handover("the import task stopped".into())]
            });
            let _ = this.update(cx, |panel, cx| {
                panel.takeover_importing = false;
                log_handover_failures(&failures, "takeover import");
                // Plan 268: a video refusal (too long, too big, a format
                // that can't play) is said as written.
                if let Some(notice) = import_failure_notice(
                    &failures,
                    videorc_app_core::assets::takeover_refusal,
                    UserErrorContext {
                        action: "import",
                        object: videorc_app_core::assets::takeover_import_object(picked),
                    },
                    TAKEOVER_IMPORT_TOAST_ID,
                ) {
                    panel.studio.post_press_answers(vec![notice]);
                }
                panel.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Plan 264 C1: the selected camera, its Background, the room and the
    /// platform, for "Use as camera background" and the "On camera" badge.
    fn read_camera_door(&self) -> CameraDoor {
        let (camera_id, camera_name, backgrounds, devices) = {
            let watch = self.studio.watch();
            let snapshot = watch.borrow();
            (
                snapshot.settings.capture.sources.camera_id.clone(),
                snapshot.settings.capture.camera_name.clone(),
                snapshot.settings.studio.get("cameraBackgrounds").cloned(),
                snapshot.sources.devices.devices.clone(),
            )
        };
        let camera_id = camera_id.filter(|id| !id.is_empty());
        CameraDoor {
            camera_selected: camera_id.is_some(),
            background: camera_background_view::background_for(
                backgrounds.as_ref(),
                camera_id.as_deref(),
                camera_name.as_deref(),
                &devices,
            ),
            effects_lock: camera_background_view::effects_lock(
                videorc_app_core::studio::screen_views::talk_show_room(
                    self.studio.cloud_now().status.as_ref(),
                )
                .open,
                crate::cameras::background_limit(camera_id.as_deref()),
            ),
            platform: crate::app::hotkeys::node_platform(),
            pictures_in_use: camera_background_view::camera_pictures_in_use(backgrounds.as_ref()),
        }
    }

    /// Plan 264 C1: Images' "Use as camera background": the picture goes
    /// behind the person on the selected camera only, as a picture tile in
    /// the camera's Background section does. The scene's background (and so
    /// the screen) is left alone, and the stage is the confirmation (no
    /// toast).
    pub(super) fn use_as_camera_background(&mut self, asset_id: String, cx: &mut Context<Self>) {
        let door = self.read_camera_door();
        if door.reason(&asset_id).is_some() {
            return;
        }
        // Only a picture whose copy is on disk: the backend resolves the
        // camera's picture from that file, never from the thumbnail.
        let on_disk = self.registry.assets.get(&asset_id).is_some_and(|asset| {
            camera_background_view::picture_file(
                asset,
                &videorc_app_core::bundled::current().backgrounds,
                &self.user_data_dir.join("background-assets"),
            )
            .is_some()
        });
        if !on_disk {
            return;
        }
        let next = camera_background_view::background_for_choice(
            &door.background,
            &camera_background_view::ChoiceId::Image(asset_id),
        );
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.apply_camera_background(&next).await;
        });
        cx.notify();
    }

    pub(super) fn apply_background_slot(
        &mut self,
        slot_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.background_pending.is_some() {
            return;
        }
        self.background_pending = Some(slot_id.clone().unwrap_or_else(|| "none".to_string()));
        self.background_refusal = None;
        self.background_retry = Some(BackgroundRetry::Slot(slot_id.clone()));
        cx.notify();
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { studio.apply_background_slot(slot_id.as_deref()).await })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.background_pending = None;
                panel.background_refusal = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(refusal)) => Some(refusal),
                    Err(_) => Some(SwitchRefusal {
                        code: BACKGROUND_NOT_APPLIED_CODE.to_string(),
                        reason: BACKGROUND_TRY_AGAIN.to_string(),
                    }),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_live_background(&mut self, live_id: Option<String>, cx: &mut Context<Self>) {
        if self.background_pending.is_some() {
            return;
        }
        self.background_pending = Some(
            live_id
                .as_ref()
                .map(|id| format!("live-{id}"))
                .unwrap_or_else(|| "none".to_string()),
        );
        self.background_refusal = None;
        self.background_retry = Some(BackgroundRetry::Live(live_id.clone()));
        cx.notify();
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { studio.apply_live_background(live_id.as_deref()).await })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.background_pending = None;
                panel.background_refusal = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(refusal)) => Some(refusal),
                    Err(_) => Some(SwitchRefusal {
                        code: BACKGROUND_NOT_APPLIED_CODE.to_string(),
                        reason: BACKGROUND_TRY_AGAIN.to_string(),
                    }),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn retry_background(&mut self, cx: &mut Context<Self>) {
        match self.background_retry.clone() {
            Some(BackgroundRetry::Slot(slot_id)) => self.apply_background_slot(slot_id, cx),
            Some(BackgroundRetry::Live(live_id)) => self.apply_live_background(live_id, cx),
            None => {}
        }
    }

    pub(super) fn request_remove_background_slot(
        &mut self,
        slot_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scene_asset_id = self
            .background_active
            .as_ref()
            .and_then(|bg| bg.get("assetId"))
            .and_then(Value::as_str);
        // Plan 264 C2: a picture a camera shows always asks, and says so,
        // when this slot is the last to hold it (it leaves the library).
        let camera = camera_background_view::picture_leaving_with_slot(&self.registry, &slot_id)
            .is_some_and(|asset_id| self.camera_door.in_use(asset_id));
        if !camera && !remove_slot_needs_confirm(&self.registry, &slot_id, scene_asset_id) {
            self.remove_background_slot(slot_id, cx);
            return;
        }
        let Some(slot) = self.registry.slot(&slot_id) else {
            return;
        };
        let applied = self.registry.active_slot_id.as_deref() == Some(slot_id.as_str())
            || (slot.asset_id.is_some() && slot.asset_id.as_deref() == scene_asset_id);
        let name = slot_name(slot, &self.registry).to_string();
        let builtin = slot_asset(slot, &self.registry)
            .is_some_and(|asset| asset.kind == BackgroundAssetKind::Builtin);
        self.pending_delete = Some(PendingDelete::BackgroundSlot {
            slot_id,
            name,
            applied,
            builtin,
            camera,
        });
        self.delete.open(window, cx);
    }

    /// A picture tile's Replace image…: straight to the file picker, unless
    /// a camera shows the picture (plan 264 C2), when it asks first, since
    /// that camera's background turns off.
    pub(super) fn request_replace_background_image(
        &mut self,
        slot_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(slot) = self.registry.slot(&slot_id) else {
            return;
        };
        let camera = camera_background_view::picture_leaving_with_slot(&self.registry, &slot_id)
            .is_some_and(|asset_id| self.camera_door.in_use(asset_id));
        if !camera {
            self.import_background(Some(slot_id), window, cx);
            return;
        }
        let name = slot_name(slot, &self.registry).to_string();
        self.pending_delete = Some(PendingDelete::ReplaceCameraPicture { slot_id, name });
        self.delete.open(window, cx);
    }

    fn remove_background_slot(&mut self, slot_id: String, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |_, _| {
            let _ = runtime
                .spawn(async move {
                    let _ = studio.remove_background_slot(&slot_id).await;
                })
                .await;
        })
        .detach();
    }

    pub(super) fn restore_background_slot(&mut self, slot_id: String, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |_, _| {
            let _ = runtime
                .spawn(async move {
                    let _ = studio.restore_background_slot_default(&slot_id).await;
                })
                .await;
        })
        .detach();
    }

    pub(super) fn reset_background_style(&mut self, asset_id: String, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |_, _| {
            let _ = runtime
                .spawn(async move {
                    let _ = studio.reset_background_asset_style(&asset_id).await;
                })
                .await;
        })
        .detach();
    }

    /// `setLiveBackgroundSettings`: stored for the live background, and
    /// applied at once when it is the one on the scene (the Studio does).
    pub(super) fn apply_live_style_patch(
        &mut self,
        live_id: &'static str,
        patch: LiveBackgroundSettingsPatch,
        cx: &mut Context<Self>,
    ) {
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |_, _| {
            let _ = runtime
                .spawn(async move {
                    let _ = studio.set_live_background_settings(live_id, &patch).await;
                })
                .await;
        })
        .detach();
    }

    pub(super) fn apply_style_patch(
        &mut self,
        target: StyleTarget,
        patch: BackgroundStylePatch,
        cx: &mut Context<Self>,
    ) {
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |_, _| {
            let _ = runtime
                .spawn(async move {
                    match target {
                        StyleTarget::Asset(asset_id) => {
                            let _ = studio.set_background_asset_style(&asset_id, &patch).await;
                        }
                        StyleTarget::WorkingScene => {
                            let _ = studio.apply_working_background_style(&patch).await;
                        }
                    }
                })
                .await;
        })
        .detach();
    }

    pub(super) fn choose_replace_slot(&mut self, slot_id: String, cx: &mut Context<Self>) {
        if let Some(pending) = self.pending_replace.as_mut() {
            pending.chosen_slot_id = slot_id;
            cx.notify();
        }
    }

    pub(super) fn cancel_replace_background(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_replace = None;
        self.replace_dialog.close(window, cx);
        cx.notify();
    }

    pub(super) fn confirm_replace_background(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_replace.take() else {
            return;
        };
        self.replace_dialog.close(window, cx);
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |_, _| {
            let _ = runtime
                .spawn(async move {
                    let _ = studio
                        .import_background_into_slot(&pending.chosen_slot_id, pending.asset)
                        .await;
                })
                .await;
        })
        .detach();
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn live_background_tile(
        &self,
        live_id: &'static str,
        name: SharedString,
        picture: Option<ImageSource>,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self
            .background_active
            .as_ref()
            .and_then(|v| v.get("live"))
            .and_then(|live| live.get("id"))
            .and_then(Value::as_str)
            == Some(live_id);
        let pending = self.background_pending.as_deref() == Some(&format!("live-{live_id}"));
        let entity = cx.entity();
        let pictured = picture.is_some();
        // Adjust style in the name strip (P1286), while live or not. A tile
        // that isn't on the scene shows it on hover and focus, and keeps it
        // while its popover is open (`REVEAL_ON_HOVER`). Over the band it
        // sits on the theme's chip, as the picture tiles' actions do; the
        // chip shows and hides with it.
        let style = self.live_style.get(live_id).map(|sliders| {
            let open = self.live_style_open == Some(live_id);
            let focus = window
                .use_keyed_state(
                    SharedString::from(format!("live-bg-style-{live_id}/focus")),
                    cx,
                    |_, cx| cx.focus_handle(),
                )
                .read(cx)
                .clone();
            let hidden = !selected && !open && !focus.contains_focused(window, cx);
            let open_entity = entity.clone();
            let popover = live_background_style_popover(
                SharedString::from(format!("live-bg-style-{live_id}")),
                live_id,
                name.clone(),
                &self.registry.live_settings(live_id),
                live_background_still_for(self.live_status.as_ref(), live_id),
                !self.connected,
                t,
                entity.clone(),
                sliders,
            )
            .on_open_change(move |open, _, cx| {
                open_entity.update(cx, |panel, cx| {
                    if open {
                        panel.live_style_open = Some(live_id);
                    } else if panel.live_style_open == Some(live_id) {
                        panel.live_style_open = None;
                    }
                    cx.notify();
                });
            });
            div()
                .flex_none()
                .rounded(px(radius::CHIP))
                .when(pictured, |host| host.bg(strip_control_chip(t)))
                .track_focus(&focus)
                .when(hidden, |host| {
                    host.opacity(0.0)
                        .group_hover(KEBAB_HOST, |style| style.opacity(1.0))
                })
                .child(popover)
                .into_any_element()
        });
        let card = picture_tile(
            SharedString::from(format!("live-bg-{live_id}")),
            name.clone(),
            true,
            picture,
            style,
            t,
        )
        .selected(selected)
        .disabled(!self.connected || self.background_pending.is_some())
        .accessibility_label(name)
        .when(selected || pending, |tile| {
            tile.child(
                div().absolute().top(px(6.)).left(px(6.)).child(
                    Badge::new(if pending {
                        "Applying…"
                    } else {
                        assets::STATUS_ACTIVE
                    })
                    .variant(if pending {
                        BadgeVariant::Outline
                    } else {
                        BadgeVariant::Default
                    }),
                ),
            )
        })
        .on_click(move |_, _, cx| {
            entity.update(cx, |panel, cx| {
                panel.apply_live_background(
                    if selected {
                        None
                    } else {
                        Some(live_id.to_string())
                    },
                    cx,
                );
            });
        });
        div()
            .group(KEBAB_HOST)
            .relative()
            .w_full()
            .min_w(px(0.))
            .child(card)
            .into_any_element()
    }

    pub(super) fn import_background(
        &mut self,
        explicit_slot_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.background_importing || !self.connected {
            return;
        }
        let target = match explicit_slot_id {
            Some(slot_id) => Some(BackgroundImportTarget::Slot { slot_id }),
            None => background_import_target(&self.registry),
        };
        let Some(target) = target else {
            return;
        };
        self.background_importing = true;
        cx.notify();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(assets::IMPORT_IMAGE.into()),
        });
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        let backend = self.backend.clone();
        cx.spawn_in(window, async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = path else {
                let _ = this.update(cx, |panel, cx| {
                    panel.background_importing = false;
                    cx.notify();
                });
                return;
            };
            let name = background_name_from_path(&path);
            let studio_import = studio.clone();
            let job = runtime.spawn(async move {
                let bootstrap = backend
                    .borrow()
                    .bootstrap()
                    .cloned()
                    .ok_or(ImportFailure::Offline)?;
                let (_, issued) = issue_capability(
                    &bootstrap,
                    &path,
                    ResourceKind::InputFile,
                    IssueOptions::default(),
                )
                .await
                .map_err(ImportFailure::Handover)?;
                let value = studio_import
                    .backend()
                    .sources_request(
                        "backgrounds.import",
                        json!({ "sourceCapability": issued.capability_id }),
                    )
                    .await
                    .map_err(ImportFailure::Rpc)?;
                let imported: BackgroundImportAnswer = serde_json::from_value(value)
                    .map_err(|error| ImportFailure::Handover(format!("answer: {error}")))?;
                let asset_url = format!(
                    "{MANAGED_BACKGROUND_ROOT}{}",
                    encode_uri_component(&imported.asset_file_name)
                );
                let thumb_file = imported
                    .thumbnail_file_name
                    .as_deref()
                    .unwrap_or(&imported.asset_file_name);
                let thumb_url = format!(
                    "{MANAGED_BACKGROUND_ROOT}{}",
                    encode_uri_component(thumb_file)
                );
                let now = chrono::Utc::now().to_rfc3339();
                Ok::<BackgroundAsset, ImportFailure>(create_imported_asset(
                    imported.id,
                    name,
                    asset_url,
                    Some(thumb_url),
                    now,
                ))
            });
            let result = job
                .await
                .unwrap_or_else(|_| Err(ImportFailure::Handover("the import task stopped".into())));
            let _ = this.update_in(cx, |panel, window, cx| {
                panel.background_importing = false;
                // `toastUserError(error, {import, the image}, {id:
                // 'background-import'})`: a failed import says so.
                let asset = match result {
                    Ok(asset) => asset,
                    Err(failure) => {
                        let failures = [failure];
                        log_handover_failures(&failures, "background import");
                        if let Some(notice) = import_failure_notice(
                            &failures,
                            no_refusal,
                            UserErrorContext {
                                action: "import",
                                object: "the image",
                            },
                            BACKGROUND_IMPORT_TOAST_ID,
                        ) {
                            panel.studio.post_press_answers(vec![notice]);
                        }
                        cx.notify();
                        return;
                    }
                };
                match target {
                    BackgroundImportTarget::Replace {
                        preselected_slot_id,
                    } => {
                        panel.pending_replace = Some(PendingBackgroundReplace {
                            asset,
                            chosen_slot_id: preselected_slot_id,
                        });
                        panel.replace_dialog.open(window, cx);
                    }
                    BackgroundImportTarget::Slot { slot_id } => {
                        let studio = panel.studio.clone();
                        let runtime = panel.runtime.clone();
                        cx.spawn(async move |_, _| {
                            let _ = runtime
                                .spawn(async move {
                                    let _ =
                                        studio.import_background_into_slot(&slot_id, asset).await;
                                })
                                .await;
                        })
                        .detach();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn background_name_from_path(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("Background")
        .to_string()
}

fn parse_banners(value: Value) -> Option<Vec<Banner>> {
    if let Ok(list) = serde_json::from_value::<Vec<Banner>>(value.clone()) {
        return Some(list);
    }
    value
        .get("banners")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
}

fn ghost_btn(
    id: impl Into<SharedString>,
    label: &'static str,
    disabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Button {
    Button::new(id.into())
        .label(label)
        .size(ButtonSize::Xs)
        .variant(ButtonVariant::Outline)
        .disabled(disabled)
        .on_click(on_click)
}

/// A Gallery picture tile (`PresetTile`, `LiveBackgroundTile`): a 16:9
/// frame on a hairline (`rounded-row border`, `hover:border-foreground/30`)
/// with the Images page's name strip along the bottom
/// ([`picture_name_strip`], the same band the picture tiles below carry)
/// and, for a live background, its outline Live tag drawn in the band's
/// dark column so it reads over the brightest frame.
fn picture_tile(
    id: SharedString,
    name: SharedString,
    live: bool,
    picture: Option<ImageSource>,
    trailing: Option<AnyElement>,
    t: &Theme,
) -> MediaCard {
    let pictured = picture.is_some();
    MediaCard::new(id)
        .relative()
        .w_full()
        .min_w(px(0.))
        .aspect_ratio(16. / 9.)
        .flex()
        .justify_end()
        .items_end()
        .overflow_hidden()
        .rounded(px(radius::ROW))
        .border_1()
        .border_color(hsla(t.border))
        .bg(hsla(t.muted))
        // The picture fills the frame (`object-cover`) under the strip.
        .children(picture.map(|picture| {
            img(picture)
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Cover)
        }))
        .child(
            picture_name_strip(name, pictured, NAME_FEATHER_PX, t)
                .relative()
                .w_full()
                .min_w(px(0.))
                .gap(px(4.))
                .px(px(8.))
                // The tile's one control goes before the Live tag. Hidden,
                // it is only transparent and keeps its width, so after the
                // tag it pushed the tag in from the band's end. Here the tag
                // sits flush at the strip's 8 px inset, and the control
                // shows to its left without moving it.
                .children(trailing)
                .when(live, |strip| strip.child(live_tag(pictured))),
        )
}

/// A live background's outline Live tag: in the band over a picture it
/// draws in the band's dark column, like the picture tiles' status badges,
/// so it never sits light-on-bright over a frame.
fn live_tag(pictured: bool) -> gpui::Div {
    div().flex_none().child(
        Badge::new(assets::LIVE_BADGE)
            .variant(BadgeVariant::Outline)
            .when(pictured, |badge| badge.appearance(picture_chrome())),
    )
}

fn style_from_scene_background(raw: &Value) -> BackgroundStyle {
    let base = default_background_style();
    let num = |key: &str, fallback: f64| raw.get(key).and_then(Value::as_f64).unwrap_or(fallback);
    let fit = raw
        .get("fit")
        .and_then(Value::as_str)
        .and_then(BackgroundFit::parse)
        .unwrap_or(base.fit);
    BackgroundStyle {
        fit,
        scale: num("scale", base.scale),
        offset_x: num("offsetX", base.offset_x),
        offset_y: num("offsetY", base.offset_y),
        blur_px: num("blurPx", base.blur_px),
        dim_percent: num("dimPercent", base.dim_percent),
        saturation_percent: num("saturationPercent", base.saturation_percent),
        vignette_percent: num("vignettePercent", base.vignette_percent),
        visibility_percent: num("visibilityPercent", base.visibility_percent),
    }
}

impl Render for ImagesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::current(window, cx).theme();
        #[cfg(debug_assertions)]
        let smoke_seed = self.smoke_scene_banners_seed.clone();
        #[cfg(debug_assertions)]
        if self.smoke_open_replace_pending {
            self.smoke_open_replace_pending = false;
            let first_slot = self
                .registry
                .slots
                .first()
                .map(|slot| slot.id.clone())
                .unwrap_or_else(|| "slot-1".into());
            self.pending_replace = Some(PendingBackgroundReplace {
                asset: create_imported_asset(
                    "smoke-bg-new",
                    "Neon Studio",
                    "videorc-asset://backgrounds/smoke-bg-new.png",
                    None,
                    "2026-11-30T00:00:00Z",
                ),
                chosen_slot_id: first_slot,
            });
            self.replace_dialog.open(window, cx);
        }
        #[cfg(debug_assertions)]
        let offline = if smoke_seed.as_ref().and_then(|s| s.offline) == Some(true) {
            true
        } else {
            !self.connected
        };
        #[cfg(not(debug_assertions))]
        let offline = !self.connected;
        let entity = cx.entity();
        let session_lock = self.session_active;

        // Sync the Adjust-style sliders to the active picture slot (or the
        // scene's kept picture background when its slot was removed).
        let active_slot_asset = self
            .registry
            .active_slot_id
            .as_deref()
            .and_then(|id| self.registry.slot(id))
            .and_then(|slot| slot_asset(slot, &self.registry))
            .cloned();
        let scene_is_picture = self
            .background_active
            .as_ref()
            .is_some_and(|bg| !bg.get("live").is_some_and(Value::is_object));
        if let Some(asset) = &active_slot_asset {
            let mut sliders = self
                .style_sliders
                .take()
                .unwrap_or_else(|| BackgroundStyleSliders::new(cx));
            sliders.sync(
                StyleTarget::Asset(asset.id.clone()),
                asset.style_defaults,
                window,
                cx,
            );
            self.style_sliders = Some(sliders);
        } else if scene_is_picture && let Some(background) = self.background_active.clone() {
            let mut sliders = self
                .style_sliders
                .take()
                .unwrap_or_else(|| BackgroundStyleSliders::new(cx));
            sliders.sync(
                StyleTarget::WorkingScene,
                style_from_scene_background(&background),
                window,
                cx,
            );
            self.style_sliders = Some(sliders);
        }

        for &id in assets::live_backgrounds_offered() {
            let settings = self.registry.live_settings(id);
            let mut sliders = self
                .live_style
                .remove(id)
                .unwrap_or_else(|| LiveStyleSliders::new(id, cx));
            sliders.sync(&settings, window, cx);
            self.live_style.insert(id, sliders);
        }

        let mut notices = div().flex().flex_col().gap(px(8.));
        if offline {
            notices = notices.child(
                Alert::new("images-offline")
                    .variant(AlertVariant::Locked)
                    .title(assets::OFFLINE_LOCK),
            );
        } else if session_lock {
            notices = notices.child(
                Alert::new("images-takeover-quiet")
                    .variant(AlertVariant::Quiet)
                    .title(assets::QUIET_ALERT),
            );
        }

        let bg_importing = self.background_importing;
        let bg_import_btn = |id: &'static str| {
            let entity = entity.clone();
            let label = assets::background_import_label(bg_importing);
            Button::new(id)
                .variant(ButtonVariant::Outline)
                .accessibility_label(label)
                .disabled(offline || bg_importing)
                .child(if bg_importing {
                    Spinner::new(SharedString::from(format!("{id}-spinner")))
                        .size(16.)
                        .into_any_element()
                } else {
                    icon(IconName::ImageSquare, 16., hsla(t.foreground)).into_any_element()
                })
                .child(label)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |panel, cx| panel.import_background(None, window, cx));
                })
        };
        // The ten curated slots (`videorc.backgroundAssets`, empty slots
        // included) rendered in `<Gallery rowsOfFive>`.
        let bundled = &videorc_app_core::bundled::current().backgrounds;
        let imported_dir = self.user_data_dir.join("background-assets");
        let camera_door = self.read_camera_door();
        let mut grid = Gallery::new("images-gallery-pictures").rows_of_five(true);
        for slot in &self.registry.slots {
            grid = grid.child(background_slot_tile(
                slot,
                &self.registry,
                bundled,
                &imported_dir,
                offline,
                bg_importing,
                self.background_pending.as_deref(),
                t,
                entity.clone(),
                self.style_sliders.as_ref(),
                &camera_door,
            ));
        }
        let image_tiles = grid.into_any_element();
        // Backgrounds: the Live group, then the Images group, each a label
        // over its gallery (`flex flex-col gap-2`).
        let mut live_grid = Gallery::new("images-gallery-live").rows_of_five(true);
        for id in assets::live_backgrounds_offered() {
            // The thumbnail of the look it is set to
            // (`liveBackgroundThumbnail(id, shown.id)`): the poster's first
            // frame, so a tile shows what a click puts on the scene.
            let look = self.registry.live_settings(id).look;
            live_grid = live_grid.child(
                self.live_background_tile(
                    id,
                    SharedString::from(assets::live_background_name(id)),
                    crate::screens::first_run::pictures::live_look_thumb(id, &look)
                        .map(ImageSource::from),
                    t,
                    window,
                    cx,
                ),
            );
        }
        let mut background_feedback = div().flex().flex_col().gap(px(8.));
        if let Some(refusal) = &self.background_refusal {
            let entity = entity.clone();
            // A layout that needs a source nobody picked: trying again can't
            // help, so the button goes where the streamer picks one.
            let needs_source = match refusal.code.as_str() {
                "layout-screen-not-selected" => Some("Choose a screen"),
                "layout-camera-not-selected" => Some("Open Sources"),
                _ => None,
            };
            let action = match needs_source {
                Some(label) => Button::new("images-background-open-sources")
                    .label(label)
                    .variant(ButtonVariant::Outline)
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |panel, cx| panel.open_sources(window, cx));
                    }),
                None => Button::new("images-background-retry")
                    .label("Retry")
                    .variant(ButtonVariant::Outline)
                    .disabled(offline)
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |panel, cx| panel.retry_background(cx));
                    }),
            };
            background_feedback = background_feedback.child(
                Alert::new("images-background-failed")
                    .variant(AlertVariant::Warning)
                    .title(BACKGROUND_NOT_APPLIED)
                    .description(SharedString::from(refusal.reason.clone()))
                    .action(action),
            );
        }
        if let Some(background) = &self.background_active {
            let asset_id = background["assetId"].as_str().unwrap_or_default();
            let live_label = background.get("live").and_then(|live| {
                let id = live.get("id")?.as_str()?;
                let look = live.get("look").and_then(Value::as_str).unwrap_or_default();
                Some(if look.is_empty() {
                    assets::live_background_name(id).to_string()
                } else {
                    assets::live_background_label(id, look)
                })
            });
            let is_live = live_label.is_some();
            // The live background on the scene, as a catalogue id.
            let live_id = background
                .get("live")
                .and_then(|live| live.get("id"))
                .and_then(Value::as_str)
                .and_then(|id| {
                    assets::live_backgrounds_offered()
                        .iter()
                        .copied()
                        .find(|known| *known == id)
                });
            let name = live_label
                .or_else(|| {
                    self.registry
                        .assets
                        .get(asset_id)
                        .map(|asset| asset.name.clone())
                })
                .or_else(|| bundled_background_name(asset_id).map(str::to_string))
                .unwrap_or_else(|| "A background this scene kept".to_string());
            let mut row = div().flex().items_center().gap(px(8.)).child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_color(hsla(t.muted_foreground))
                    .child(SharedString::from(format!(
                        "{} {name}",
                        assets::IN_THIS_SCENE
                    ))),
            );
            if !is_live && let Some(sliders) = self.style_sliders.as_ref() {
                let (style, target) = match &active_slot_asset {
                    Some(asset) => (asset.style_defaults, StyleTarget::Asset(asset.id.clone())),
                    None => (
                        style_from_scene_background(background),
                        StyleTarget::WorkingScene,
                    ),
                };
                row = row.child(background_style_popover(
                    SharedString::from("images-scene-bg-style"),
                    SharedString::from(name),
                    style,
                    target,
                    offline,
                    t,
                    entity.clone(),
                    sliders,
                ));
            } else if let Some(live_id) = live_id
                && let Some(sliders) = self.live_style.get(live_id)
            {
                // Assets' "In this scene" row uses the live one too (P1286).
                row = row.child(live_background_style_popover(
                    SharedString::from("images-scene-live-style"),
                    live_id,
                    SharedString::from(assets::live_background_name(live_id)),
                    &self.registry.live_settings(live_id),
                    live_background_still_for(self.live_status.as_ref(), live_id),
                    offline,
                    t,
                    entity.clone(),
                    sliders,
                ));
            }
            let clear_entity = entity.clone();
            row = row.child(
                Button::new("images-background-clear")
                    .label(assets::USE_NO_BACKGROUND)
                    .variant(ButtonVariant::Outline)
                    .disabled(offline || self.background_pending.is_some())
                    .on_click(move |_, _, cx| {
                        clear_entity.update(cx, |panel, cx| panel.apply_background_slot(None, cx));
                    }),
            );
            background_feedback = background_feedback.child(row);
        }
        let backgrounds = PanelSection::new("images-backgrounds")
            .icon(icon(IconName::ImageSquare, 16., hsla(t.muted_foreground)))
            .title(assets::BACKGROUNDS)
            .description(assets::BACKGROUNDS_DESCRIPTION)
            .action(bg_import_btn("images-import-bg"))
            .child(background_feedback)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(SectionLabel::new(assets::LIVE_GROUP))
                    .child(live_grid),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(SectionLabel::new(assets::IMAGES_GROUP))
                    .child(image_tiles),
            );

        let banner_count = self.banners.len();
        let banner_phase = self.banner_import;
        // Import image… and Import HTML…, side by side (plan 232): each
        // wears its mark, or a spinner while its import runs.
        let banner_import = |id: &'static str, kind: BannerImportKind| {
            let entity = entity.clone();
            // Import HTML… says why it is off (no page host yet) in its tooltip.
            let reason = assets::banner_kind_import_blocked_reason(
                kind,
                offline,
                banner_phase,
                banner_count,
            );
            let running = self.banner_import != ImportPhase::Idle && self.banner_kind == kind;
            // Electron's CodeIcon leads Import HTML…
            let glyph = if running {
                Some(
                    Spinner::new(SharedString::from(format!("{id}-spinner")))
                        .size(16.)
                        .into_any_element(),
                )
            } else if kind == BannerImportKind::Image {
                Some(icon(IconName::ImageSquare, 16., hsla(t.foreground)).into_any_element())
            } else {
                Some(icon(IconName::Code, 16., hsla(t.foreground)).into_any_element())
            };
            let label = assets::banner_import_label(self.banner_import, kind, self.banner_kind);
            let mut button = Button::new(id)
                .variant(ButtonVariant::Outline)
                .accessibility_label(label)
                .disabled(reason.is_some())
                .children(glyph)
                .child(label);
            if let Some(reason) = reason {
                button = button.tooltip(reason).accessibility_description(reason);
            }
            button.on_click(move |_, _, cx| {
                if reason.is_none() {
                    entity.update(cx, |panel, cx| panel.import_banner(kind, cx));
                }
            })
        };
        // Only the imports this app offers: "Import HTML…" stays hidden
        // until HTML banners draw (`OFFERED_BANNER_IMPORTS`).
        let banner_import_id = |kind: BannerImportKind, empty: bool| match (kind, empty) {
            (BannerImportKind::Image, false) => "banner-import-image",
            (BannerImportKind::Html, false) => "banner-import-html",
            (BannerImportKind::Image, true) => "banner-import-empty",
            (BannerImportKind::Html, true) => "banner-import-html-empty",
        };
        let banner_actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .children(
                assets::OFFERED_BANNER_IMPORTS
                    .iter()
                    .map(|&kind| banner_import(banner_import_id(kind, false), kind)),
            );

        let mut banners_section = PanelSection::new("images-banners")
            .icon(icon(IconName::ImageSquare, 16., hsla(t.muted_foreground)))
            .title(assets::BANNERS)
            .description_text(assets::BANNERS_DESCRIPTION)
            .action(banner_actions);
        #[cfg(debug_assertions)]
        let (banners_for_view, banners_state_for_view): (Vec<Banner>, LoadState) =
            match smoke_seed.as_ref().and_then(|s| s.banners_mode.as_deref()) {
                Some("loading") => (Vec::new(), LoadState::Loading),
                Some("empty") => (Vec::new(), LoadState::Ready),
                _ => (self.banners.clone(), self.banners_state),
            };
        #[cfg(not(debug_assertions))]
        let (banners_for_view, banners_state_for_view): (Vec<Banner>, LoadState) =
            (self.banners.clone(), self.banners_state);
        if offline {
            // Alert already shown above.
        } else if !banners_for_view.is_empty() {
            let shown_count = banners_for_view
                .iter()
                .filter(|banner| banner.shown)
                .count();
            let total_banners = banners_for_view.len();
            let ring = hsla(t.ring);
            let mut list = GroupedList::new();
            for (index, banner) in banners_for_view.iter().enumerate() {
                let id = banner.id.clone();
                let shown = banner.shown;
                let first = index == 0;
                let last = index + 1 == total_banners;
                let show_blocked = !shown && shown_count >= assets::BANNER_MAX_SHOWN;
                let focus = self.banner_focus_handle(&id, cx);
                let inline_input = self
                    .inline_banner_rename
                    .as_ref()
                    .filter(|r| r.id == id)
                    .map(|r| r.input.clone());
                let is_renaming = inline_input.is_some();
                let is_dragging = self.banner_drag.is_some_and(|(from, _)| from == index);
                let drop_edge = self
                    .banner_drag
                    .and_then(|(from, to)| drop_edge_for(from, to, index));

                let content: gpui::AnyElement = if let Some(input_state) = inline_input {
                    let cancel_entity = entity.clone();
                    let mut inline_row = div()
                        .id(SharedString::from(format!("banner-inline-rename-{id}")))
                        .flex()
                        .w_full()
                        .min_h(px(44.))
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                                    if event.keystroke.key == "escape" {
                                        cx.stop_propagation();
                                        cancel_entity.update(cx, |panel, cx| {
                                            panel.cancel_inline_banner_rename(window, cx);
                                        });
                                    }
                                })
                                .child(
                                    Input::new(
                                        SharedString::from(format!("banner-rename-input-{id}")),
                                        &input_state,
                                    )
                                    .accessibility_label(format!("Rename {}", banner.name)),
                                ),
                        );
                    if banner.kind == videorc_app_core::protocol::BannerKind::Html {
                        inline_row = inline_row
                            .child(Badge::new(assets::HTML_BADGE).variant(BadgeVariant::Outline));
                    }
                    if shown {
                        inline_row = inline_row.child(Badge::new(assets::SHOWING));
                    }
                    inline_row.into_any_element()
                } else {
                    // `BannerTile`'s menu: Show or Hide and Place on Scene, then
                    // Rename…, then the order, then Delete….
                    let mut show = KebabMenuItem::new(
                        "show",
                        if shown { assets::HIDE } else { assets::SHOW },
                        {
                            let entity = entity.clone();
                            let id = id.clone();
                            move |_, cx| {
                                entity.update(cx, |panel, cx| {
                                    panel.toggle_banner(id.clone(), shown, cx)
                                })
                            }
                        },
                    )
                    .group("use");
                    if show_blocked {
                        show = show
                            .disabled(true)
                            .disabled_reason(assets::BANNER_SHOWN_LIMIT_REASON);
                    }
                    let place = KebabMenuItem::new("place", assets::PLACE_ON_SCENE, {
                        let entity = entity.clone();
                        move |window, cx| {
                            entity.update(cx, |panel, cx| panel.place_on_scene(window, cx))
                        }
                    })
                    .group("use");
                    let rename = KebabMenuItem::new("rename", assets::RENAME_ELLIPSIS, {
                        let entity = entity.clone();
                        let banner = banner.clone();
                        move |window, cx| {
                            entity.update(cx, |panel, cx| {
                                panel.start_inline_banner_rename(&banner, window, cx)
                            })
                        }
                    })
                    .group("edit");
                    let mut earlier = KebabMenuItem::new("move-earlier", assets::MOVE_EARLIER, {
                        let entity = entity.clone();
                        let id = id.clone();
                        move |_, cx| {
                            entity.update(cx, |panel, cx| panel.move_banner(id.clone(), true, cx))
                        }
                    })
                    .shortcut(MenuShortcut::Keys("alt-left"))
                    .group("order");
                    if first {
                        earlier = earlier
                            .disabled(true)
                            .disabled_reason(assets::BANNER_ALREADY_FIRST);
                    }
                    let mut later = KebabMenuItem::new("move-later", assets::MOVE_LATER, {
                        let entity = entity.clone();
                        let id = id.clone();
                        move |_, cx| {
                            entity.update(cx, |panel, cx| panel.move_banner(id.clone(), false, cx))
                        }
                    })
                    .shortcut(MenuShortcut::Keys("alt-right"))
                    .group("order");
                    if last {
                        later = later
                            .disabled(true)
                            .disabled_reason(assets::BANNER_ALREADY_LAST);
                    }
                    let delete = KebabMenuItem::new("delete", assets::DELETE_ELLIPSIS, {
                        let entity = entity.clone();
                        let id = id.clone();
                        move |window, cx| {
                            entity.update(cx, |panel, cx| {
                                panel.ask_delete_banner(id.clone(), window, cx)
                            })
                        }
                    })
                    .destructive(true)
                    .group("delete");

                    let mut row =
                        ListRow::new(format!("banner-{}", banner.id), banner.name.clone())
                            .grouped()
                            .context(format!("{} × {}", banner.width, banner.height));
                    if banner.kind == videorc_app_core::protocol::BannerKind::Html {
                        row = row
                            .child(Badge::new(assets::HTML_BADGE).variant(BadgeVariant::Outline));
                    }
                    if shown {
                        // `InUseChip label="Showing"`: the default Badge.
                        row = row.child(Badge::new(assets::SHOWING));
                    }
                    row = row.child(
                        KebabMenu::new(
                            SharedString::from(format!("banner-actions-{id}")),
                            vec![show, place, rename, earlier, later, delete],
                        )
                        .label(format!("Actions for {}", banner.name))
                        .disabled(offline)
                        .reveal(KebabReveal::Hover),
                    );
                    row.into_any_element()
                };

                let mut host = div()
                    .id(SharedString::from(format!("banner-host-{id}")))
                    .role(Role::ListItem)
                    .aria_label(banner.name.clone())
                    .relative()
                    .group(KEBAB_HOST)
                    .track_focus(&focus)
                    .tab_index(0)
                    .when(focus.is_focused(window) && !is_renaming, |el| {
                        el.rounded(px(radius::ROW)).border_1().border_color(ring)
                    })
                    .when(is_dragging, |el| el.opacity(0.45))
                    .child(content)
                    .children(drop_edge.map(|edge| {
                        let bar = div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .h(px(2.))
                            .rounded_full()
                            .bg(ring);
                        match edge {
                            DropEdge::Before => bar.top(px(-1.)),
                            DropEdge::After => bar.bottom(px(-1.)),
                        }
                    }));

                if !offline && !is_renaming {
                    let drop_id = id.clone();
                    let moved_id = id.clone();
                    host = host
                        .cursor_grab()
                        .on_drag(
                            BannerDrag {
                                id: id.clone(),
                                index,
                                name: banner.name.clone().into(),
                            },
                            |drag: &BannerDrag, _, _, cx| cx.new(|_| drag.clone()),
                        )
                        .on_drag_move(cx.listener(
                            move |panel, event: &DragMoveEvent<BannerDrag>, _, cx| {
                                if event.bounds.contains(&event.event.position) {
                                    let from = event.drag(cx).index;
                                    if panel.banner_drag != Some((from, index)) {
                                        panel.banner_drag = Some((from, index));
                                        cx.notify();
                                    }
                                }
                            },
                        ))
                        .on_drop(cx.listener(move |panel, drag: &BannerDrag, _, cx| {
                            panel.banner_drag = None;
                            cx.notify();
                            if drag.id != drop_id {
                                panel.move_banner_to(drag.id.clone(), index, cx);
                            }
                        }))
                        .on_key_down(cx.listener(move |panel, event: &KeyDownEvent, _, cx| {
                            if panel.inline_banner_rename.is_some() {
                                return;
                            }
                            let Some(step) = banner_move_step(event) else {
                                return;
                            };
                            let target = index as isize + step;
                            if target < 0 || target as usize >= total_banners {
                                return;
                            }
                            cx.stop_propagation();
                            panel.move_banner_to(moved_id.clone(), target as usize, cx);
                        }));
                }

                list = list.item(host);
            }
            // An HTML banner has no page host in this app yet: say so, never
            // a banner that shows and draws nothing.
            if banners_for_view
                .iter()
                .any(|banner| banner.kind == videorc_app_core::protocol::BannerKind::Html)
            {
                banners_section = banners_section.child(
                    Alert::new("banners-html-later")
                        .variant(AlertVariant::Quiet)
                        .title(assets::HTML_BANNERS_LATER)
                        .description(assets::HTML_BANNERS_LATER_DETAIL),
                );
            }
            banners_section = banners_section.child(list);
        } else {
            match banners_state_for_view {
                LoadState::Loading => {
                    banners_section = banners_section.child(
                        div()
                            .id("images-banners-loading")
                            .role(Role::Status)
                            .aria_label(assets::LOADING_BANNERS)
                            .child(Empty::new().title(assets::LOADING_BANNERS)),
                    );
                }
                LoadState::Failed => {
                    banners_section = banners_section.child(
                        div()
                            .id("images-banners-failed")
                            .role(Role::Status)
                            .aria_label(assets::LOADING_BANNERS)
                            .child(
                                Empty::new().title(assets::LOADING_BANNERS).child(
                                    Button::new("banners-retry")
                                        .label(videorc_app_core::soundboard::RETRY)
                                        .variant(ButtonVariant::Outline)
                                        .on_click({
                                            let entity = entity.clone();
                                            move |_, _, cx| {
                                                entity.update(cx, |panel, cx| panel.refresh(cx))
                                            }
                                        }),
                                ),
                            ),
                    );
                }
                LoadState::Ready => {
                    // The section header's imports.
                    banners_section = banners_section.child(
                        div()
                            .id("images-banners-empty")
                            .role(Role::Group)
                            .aria_label(assets::NO_BANNERS)
                            .child(
                                Empty::new().title(assets::NO_BANNERS).child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_center()
                                        .gap(px(8.))
                                        .children(assets::OFFERED_BANNER_IMPORTS.iter().map(
                                            |&kind| {
                                                banner_import(banner_import_id(kind, true), kind)
                                            },
                                        )),
                                ),
                            ),
                    );
                }
            }
        }

        let mut takeovers_section = PanelSection::new("images-takeovers")
            .icon(icon(IconName::FrameCorners, 16., hsla(t.muted_foreground)))
            .title(assets::TAKEOVERS)
            .description(assets::TAKEOVERS_DESCRIPTION)
            .last(true)
            .action({
                let entity = entity.clone();
                let label = assets::takeover_import_label(false, self.takeover_importing);
                Button::new("takeover-import")
                    .variant(ButtonVariant::Outline)
                    .accessibility_label(label)
                    .child(if self.takeover_importing {
                        Spinner::new("takeover-import-spinner")
                            .size(16.)
                            .into_any_element()
                    } else {
                        icon(IconName::ImageSquare, 16., hsla(t.foreground)).into_any_element()
                    })
                    .child(label)
                    .disabled(offline || self.takeover_importing)
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |panel, cx| panel.import_takeovers(cx));
                    })
            });
        if !self.takeovers.is_empty() {
            let mut list = GroupedList::new();
            for (index, screen) in self.takeovers.iter().enumerate() {
                let id = screen.id.clone();
                let name = screen.name.clone();
                let first = index == 0;
                let last = index + 1 == self.takeovers.len();
                let edit_locked = offline || session_lock;
                // Plan 268: a video wears the play icon, its length and a
                // Loop toggle.
                let video_loop = screen.video.as_ref().map(|video| video.loop_playback);
                let mut row = ListRow::new(format!("takeover-{}", screen.id), screen.name.clone())
                    .context(videorc_app_core::assets::takeover_row_context(screen));
                if video_loop.is_some() {
                    row = row.icon(icon(IconName::Play, 16., hsla(t.muted_foreground)));
                }
                list = list.item(
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .when_some(video_loop, |actions, looping| {
                                let entity = entity.clone();
                                let id = id.clone();
                                actions.child(
                                    Button::new(SharedString::from(format!("takeover-loop-{id}")))
                                        .label(assets::LOOP)
                                        .size(ButtonSize::Xs)
                                        .variant(ButtonVariant::Outline)
                                        .when(looping, |button| button.icon(IconName::Check))
                                        .accessibility_description(if looping {
                                            assets::LOOP_ON
                                        } else {
                                            assets::LOOP_OFF
                                        })
                                        .tooltip(if looping {
                                            assets::LOOP_ON
                                        } else {
                                            assets::LOOP_OFF
                                        })
                                        .disabled(offline)
                                        .on_click(move |_, _, cx| {
                                            entity.update(cx, |panel, cx| {
                                                panel.screens_request(
                                                    "screens.setVideoOptions",
                                                    json!({
                                                        "screenId": id.clone(),
                                                        "loopPlayback": !looping,
                                                    }),
                                                    cx,
                                                )
                                            })
                                        }),
                                )
                            })
                            .child(ghost_btn(
                                format!("takeover-rename-{id}"),
                                assets::RENAME_ELLIPSIS,
                                edit_locked,
                                {
                                    let entity = entity.clone();
                                    let screen = screen.clone();
                                    move |_, window, cx| {
                                        entity.update(cx, |panel, cx| {
                                            panel.open_rename_takeover(&screen, window, cx)
                                        })
                                    }
                                },
                            ))
                            .child(ghost_btn(
                                format!("takeover-earlier-{id}"),
                                assets::MOVE_EARLIER,
                                edit_locked || first,
                                {
                                    let entity = entity.clone();
                                    let id = id.clone();
                                    move |_, _, cx| {
                                        entity.update(cx, |panel, cx| {
                                            panel.move_takeover(id.clone(), true, cx)
                                        })
                                    }
                                },
                            ))
                            .child(ghost_btn(
                                format!("takeover-later-{id}"),
                                assets::MOVE_LATER,
                                edit_locked || last,
                                {
                                    let entity = entity.clone();
                                    let id = id.clone();
                                    move |_, _, cx| {
                                        entity.update(cx, |panel, cx| {
                                            panel.move_takeover(id.clone(), false, cx)
                                        })
                                    }
                                },
                            ))
                            .child(ghost_btn(
                                format!("takeover-delete-{id}"),
                                assets::DELETE_TAKEOVER,
                                edit_locked,
                                {
                                    let entity = entity.clone();
                                    let id = id.clone();
                                    let name = name.clone();
                                    move |_, window, cx| {
                                        entity.update(cx, |panel, cx| {
                                            panel.ask_delete_takeover(
                                                id.clone(),
                                                name.clone(),
                                                window,
                                                cx,
                                            )
                                        })
                                    }
                                },
                            )),
                    ),
                );
            }
            takeovers_section = takeovers_section.child(list);
        } else {
            match self.takeovers_state {
                LoadState::Loading if !offline => {
                    takeovers_section =
                        takeovers_section.child(Empty::new().title(assets::LOADING_TAKEOVERS));
                }
                LoadState::Ready => {
                    takeovers_section = takeovers_section.child(
                        Empty::new()
                            .title(assets::NO_TAKEOVERS)
                            .description(assets::NO_TAKEOVERS_HINT),
                    );
                }
                _ => {}
            }
        }

        // Electron's `useFileDrop`: only drags that carry files light the
        // section up and reach the drop, and only while "Import images…" is on.
        let takeovers_drop = if offline || self.takeover_importing {
            div().child(takeovers_section)
        } else {
            let accent = hsla(t.accent);
            div()
                .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(accent))
                .on_drop(cx.listener(|panel, paths: &ExternalPaths, _, cx| {
                    panel.drop_takeovers(paths.paths().to_vec(), cx)
                }))
                .child(takeovers_section)
        };

        let (rename_title, rename_label, rename_save) = match self.rename_kind {
            RenameKind::Banner => (
                assets::RENAME_ELLIPSIS,
                "Banner name",
                videorc_app_core::soundboard::SAVE,
            ),
            RenameKind::Takeover => (
                assets::TAKEOVER_NAME,
                assets::TAKEOVER_NAME,
                assets::SAVE_TAKEOVER_NAME,
            ),
            RenameKind::Background => (
                assets::RENAME_ELLIPSIS,
                "Background name",
                videorc_app_core::soundboard::SAVE,
            ),
        };
        let rename_input = self.rename_input(window, cx);
        let rename_dialog = Dialog::new("images-rename", &self.rename, rename_title)
            .size(DialogSize::Sm)
            // Typing renames at once (Win11 VM grind B2).
            .initial_focus(rename_input.focus_handle(cx))
            // Enter saves exactly as the button does: an empty name keeps the
            // dialog open (B1).
            .child(submit_on_enter(
                {
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |panel, cx| panel.save_rename(window, cx))
                    }
                },
                Input::new("images-rename-name", &rename_input).accessibility_label(rename_label),
            ))
            .footer(
                Button::new("images-rename-cancel")
                    .label(assets::CANCEL)
                    .variant(ButtonVariant::Ghost)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |panel, cx| panel.rename.close(window, cx))
                        }
                    }),
            )
            .footer(submit_on_enter(
                {
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |panel, cx| panel.save_rename(window, cx))
                    }
                },
                Button::new("images-rename-save")
                    .label(rename_save)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |panel, cx| panel.save_rename(window, cx))
                        }
                    }),
            ));

        let (delete_title, delete_description, delete_confirm_label) = match &self.pending_delete {
            Some(PendingDelete::Banner { .. }) => (
                assets::DELETE_BANNER_TITLE.to_string(),
                None,
                if self.deleting_banner {
                    assets::DELETING
                } else {
                    assets::DELETE_BANNER
                },
            ),
            Some(PendingDelete::Takeover { name, .. }) => (
                format!(
                    "{}{name}{}",
                    assets::DELETE_TAKEOVER_PREFIX,
                    assets::DELETE_TAKEOVER_SUFFIX
                ),
                Some(assets::DELETE_TAKEOVER_DESCRIPTION.to_string()),
                assets::DELETE_TAKEOVER,
            ),
            Some(PendingDelete::BackgroundSlot {
                name,
                applied,
                builtin,
                camera,
                ..
            }) => {
                let (title, desc) = remove_background_confirm_copy(*applied, *builtin, name);
                (
                    title,
                    Some(replace_with_camera_line(desc.to_string(), *camera)),
                    assets::REMOVE_BACKGROUND,
                )
            }
            Some(PendingDelete::ReplaceCameraPicture { name, .. }) => (
                format!(
                    "{}{name}?",
                    camera_background_view::REPLACE_CAMERA_PICTURE_TITLE_PREFIX
                ),
                Some(camera_background_view::CAMERA_PICTURE_TURNS_OFF.to_string()),
                camera_background_view::REPLACE_CAMERA_PICTURE_CONFIRM,
            ),
            None => (
                assets::DELETE_BANNER_TITLE.to_string(),
                None,
                assets::DELETE_BANNER,
            ),
        };
        // A replace destroys nothing: the chrome primary, not Delete's red.
        let delete_confirm_variant = if matches!(
            self.pending_delete,
            Some(PendingDelete::ReplaceCameraPicture { .. })
        ) {
            ButtonVariant::Default
        } else {
            ButtonVariant::Destructive
        };
        let weak_delete_close = entity.downgrade();
        let mut delete_dialog = Dialog::new("images-delete", &self.delete, delete_title)
            .size(DialogSize::Sm)
            .on_open_change(move |open, _, _, cx| {
                if !open {
                    let weak = weak_delete_close.clone();
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |panel, cx| {
                            if !panel.delete.is_open() {
                                panel.pending_delete = None;
                                cx.notify();
                            }
                        });
                    });
                }
            });
        if let Some(description) = delete_description {
            delete_dialog = delete_dialog.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(description),
            );
        }
        delete_dialog = delete_dialog
            .footer(
                Button::new("images-delete-cancel")
                    .label(assets::CANCEL)
                    .variant(ButtonVariant::Ghost)
                    .disabled(self.deleting_banner)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |panel, cx| {
                                panel.pending_delete = None;
                                panel.delete.close(window, cx);
                            })
                        }
                    }),
            )
            .footer(
                Button::new("images-delete-confirm")
                    .label(delete_confirm_label)
                    .variant(delete_confirm_variant)
                    .disabled(self.deleting_banner)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |panel, cx| panel.confirm_delete(window, cx))
                        }
                    }),
            );

        let replace_dialog =
            replace_background_dialog(self, bundled, &imported_dir, t, entity.clone());

        div()
            .id("images-page")
            .on_key_down(cx.listener(|panel, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && panel.inline_banner_rename.is_some() {
                    cx.stop_propagation();
                    panel.cancel_inline_banner_rename(window, cx);
                }
            }))
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.))
            .font_family(FONT)
            .bg(hsla(t.glass_solid))
            .text_color(hsla(t.foreground))
            .type_scale(text::META)
            // The title is the shell's toolbar band (#2206), not the page's.
            .child(
                div().flex_1().min_h(px(0.)).child(
                    ScrollArea::new("images-scroll").child(
                        div()
                            .flex()
                            .flex_col()
                            // `PageHeader`: `px-gutter pt-3 pb-1`, text-xs.
                            .child(
                                div()
                                    .px(px(size::GUTTER))
                                    .pt(px(12.))
                                    .pb(px(4.))
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(hsla(t.muted_foreground))
                                    .child(assets::DESCRIPTION),
                            )
                            .child(div().px(px(size::GUTTER)).child(notices))
                            // The sections are flush: each owns its gutter.
                            .child(backgrounds)
                            .child(banners_section)
                            .child(takeovers_drop),
                    ),
                ),
            )
            .child(rename_dialog)
            .child(delete_dialog)
            .child(replace_dialog)
    }
}

/// Computes the reordered banner id list when moving `id` to target index `to`
/// (matching Electron's `moveTo` splice reorder). Returns `None` if `id` is
/// missing or already at `to`.
fn reorder_banner_ids(ids: &[String], id: &str, to: usize) -> Option<Vec<String>> {
    let from = ids.iter().position(|entry| entry == id)?;
    let target = to.min(ids.len().saturating_sub(1));
    if from == target {
        return None;
    }
    let mut next = ids.to_vec();
    let moved = next.remove(from);
    next.insert(target, moved);
    Some(next)
}

/// Normalizes an inline banner rename draft: trims, clamps to
/// `BANNER_NAME_MAX_CHARS`, and returns `None` when empty or unchanged.
fn normalize_banner_rename(draft: &str, original: &str) -> Option<String> {
    let trimmed: String = draft.trim().chars().take(BANNER_NAME_MAX_CHARS).collect();
    if trimmed.is_empty() || trimmed == original {
        None
    } else {
        Some(trimmed)
    }
}

/// Returns the drop-indicator edge on `index` when dragging from `from` over `to`.
fn drop_edge_for(from: usize, to: usize, index: usize) -> Option<DropEdge> {
    if from == to || index != to {
        return None;
    }
    Some(if from < to {
        DropEdge::After
    } else {
        DropEdge::Before
    })
}

/// `⌥←` / `⌥→` (`Alt+Left` / `Alt+Right`) keyboard reorder step on banner rows.
fn banner_move_step(event: &KeyDownEvent) -> Option<isize> {
    let mods = event.keystroke.modifiers;
    if !mods.alt || mods.control || mods.platform || mods.shift {
        return None;
    }
    match event.keystroke.key.as_str() {
        "left" => Some(-1),
        "right" => Some(1),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The connection lands after the page's first look and before its
    /// task's first turn, and nothing changes after that.
    #[gpui::test]
    fn a_connection_made_before_the_page_listened_still_shows(cx: &mut gpui::TestAppContext) {
        use crate::test_backend;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (backend, studio) = test_backend::studio_alone();
        let panel = cx.new(|cx| {
            let panel = ImagesPanel::new(
                studio.clone(),
                runtime.handle().clone(),
                backend.subscribe(),
                std::env::temp_dir().join("videorc-images-listen"),
                cx,
            );
            assert!(!panel.connected);
            test_backend::land(&studio, test_backend::ready());
            panel
        });
        cx.run_until_parked();
        assert!(panel.read_with(cx, |panel, _| panel.connected));
    }

    #[test]
    fn reorder_banner_ids_moves_forward_and_backward() {
        let ids: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            reorder_banner_ids(&ids, "a", 2),
            Some(vec!["b".into(), "c".into(), "a".into(), "d".into()])
        );
        assert_eq!(
            reorder_banner_ids(&ids, "d", 1),
            Some(vec!["a".into(), "d".into(), "b".into(), "c".into()])
        );
        assert_eq!(reorder_banner_ids(&ids, "b", 1), None);
        assert_eq!(reorder_banner_ids(&ids, "missing", 0), None);
    }

    #[test]
    fn normalize_banner_rename_trims_rejects_empty_unchanged_and_clamps() {
        assert_eq!(normalize_banner_rename("   ", "Banner 1"), None);
        assert_eq!(normalize_banner_rename("  Banner 1  ", "Banner 1"), None);
        assert_eq!(
            normalize_banner_rename("  Lower Third  ", "Banner 1"),
            Some("Lower Third".into())
        );
        let long = "x".repeat(60);
        assert_eq!(
            normalize_banner_rename(&long, "Banner 1"),
            Some("x".repeat(BANNER_NAME_MAX_CHARS))
        );
    }

    #[test]
    fn drop_edge_places_bar_before_or_after_target_row() {
        assert_eq!(drop_edge_for(0, 2, 2), Some(DropEdge::After));
        assert_eq!(drop_edge_for(2, 0, 0), Some(DropEdge::Before));
        assert_eq!(drop_edge_for(1, 1, 1), None);
        assert_eq!(drop_edge_for(0, 2, 1), None);
    }
}
