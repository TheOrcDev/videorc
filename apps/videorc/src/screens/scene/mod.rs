//! The Scene page ⌘3 (plan 260 Phase 3, L1; `layout-tab.tsx`): the Scenes
//! list with its ⋯ menu, Rename and Delete, the picker (Add scene…, Change
//! screen…), Set key…, Guests in the room… and Resolve scene sources; the
//! Layout section, the Canvas section's toolbar and Hide screen; the
//! inspector and the Banners section; the stage (its drawing, gestures and
//! live drafts) over the docked preview, with its footer, Freeform, Edit
//! scene and ⌘Z.
//!
//! Every rule is the core's; [`model::SceneModel`] and
//! [`editor::EditorModel`] map one snapshot (and what the page keeps) to
//! what the page draws, and the clicks call the Studio on the core's
//! runtime. From 940 px of page width (`@min-[940px]/page`), the lead column
//! (Scenes, Layout, Canvas, Hide screen) and the inspector beside it scroll
//! independently so adjusting fine details keeps the canvas in view; below
//! 940 px the sections stack under one page scroll.

mod banners;
mod camera;
mod canvas;
mod controls;
pub mod dialogs;
pub mod editor;
mod hide_screen;
mod inspector;
pub(crate) mod layout;
mod list;
pub mod model;
mod stage;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    Context, Entity, EventEmitter, FocusHandle, KeyBinding, ScrollHandle, Task, Window, actions,
    div, point, prelude::*, px,
};
use videorc_app_core::client::methods::CompositorStatusGet;
use videorc_app_core::editor::inspector::{compositor_camera_frame, wants_camera_frame};
use videorc_app_core::nav::PageId;
use videorc_app_core::settings_page::SettingsTab;
use videorc_app_core::studio::Connection;
use videorc_app_core::studio::screen_views::talk_show_room;
use videorc_app_core::{BackendClient, Studio, StudioSnapshot};
use videorc_kit::input::InputState;
use videorc_kit::page::{
    CONFIG_GRID_TWO_COLUMNS, ConfigColumn, ConfigGrid, SCENE_GRID, page_width,
};
use videorc_kit::scroll_area::ScrollArea;

use crate::preview::Preview;
use crate::screens::avatar::pictures;
use videorc_app_core::stream_manager::buddy::CohostSettingsView;

use controls::Controls;
use dialogs::SceneDialogs;
use editor::{EditorModel, EditorState, parse_banners};
use model::SceneModel;

/// The page's key context: ⌘Z / Ctrl+Z undoes the last layout change
/// (P536). A focused text field's own Undo binding is deeper, so it wins.
const KEY_CONTEXT: &str = "ScenePage";

actions!(scene_page, [UndoLayout]);

/// Binds the page's keys; call once at start. ⇧⌘Z and ⌥⌘Z stay unbound
/// (P537: no redo).
pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([KeyBinding::new(
        secondary!("z"),
        UndoLayout,
        Some(KEY_CONTEXT),
    )]);
}

pub type AppStudio = Studio<BackendClient>;

/// Where the page sends the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneNavigate {
    Page(PageId),
    Settings(SettingsTab),
}

pub struct ScenePage {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    /// The page's focus: ⌘Z lands here (the shell focuses it on entry).
    focus: FocusHandle,
    /// The preview: its docked layer is the canvas's picture (X5).
    preview: Entity<Preview>,
    /// The stage's gesture, drafts and Snap toggle.
    stage: stage::Stage,
    /// The layout undo slot holds an entry (Undo shows, ⌘Z works).
    undo_available: bool,
    /// Where the avatar's pictures are (the stage draws them on the
    /// schematic).
    user_data_dir: PathBuf,
    /// Where the backend keeps the banner images (not the app's data folder
    /// on Linux).
    folders: crate::app::managed_folders::ManagedFolders,
    /// The avatar's own idle picture, as Settings last said; None draws the
    /// golem (`buddyStateImageUrl`).
    avatar_picture: Option<PathBuf>,
    /// The stacked narrow page's scroll, so Background settings can bring
    /// the camera's Background into view (P575).
    scroll: ScrollHandle,
    /// In two-column mode, the lead column's own scroll (Scenes, Layout,
    /// Canvas, Hide screen) so tall lead content stays reachable without
    /// moving the inspector.
    lead_scroll: ScrollHandle,
    /// In two-column mode, the inspector column's own scroll so adjusting
    /// fine camera/source details keeps the live canvas in view, and
    /// Background settings can scroll only the inspector (P575).
    inspector_scroll: ScrollHandle,
    /// The Background tile that takes focus (the chosen one, else the
    /// first), and a reveal waiting for the section's next paint.
    background_focus: FocusHandle,
    background_reveal: Rc<Cell<bool>>,
    background_focus_pending: bool,
    #[cfg(debug_assertions)]
    smoke_scene_banners_seed: Option<videorc_app_core::studio::SmokeSceneBannersParitySeed>,
    #[cfg(debug_assertions)]
    smoke_force_layout_only: bool,
    model: SceneModel,
    /// The scene dialogs, shared with the Studio's Scenes section.
    dialogs: Entity<SceneDialogs>,
    /// The global keys: a key the OS refused shows why on its chip (P461).
    hotkeys: crate::app::hotkeys::Hotkeys,
    /// A row drag: (the dragged row's index, the row under the pointer).
    row_drag: Option<(usize, usize)>,
    /// Focus handles for each scene row so Alt+↑/↓ reorder can land (smoke).
    row_focus: std::collections::HashMap<String, FocusHandle>,
    /// The scene rows' stills, by `picture_key` (P458).
    row_stills: std::collections::HashMap<String, Arc<gpui::Image>>,
    /// Hide screen's Add app… popover, and its search.
    add_app_open: bool,
    add_app_search: Entity<InputState>,
    /// Draws again when the switch status line is due (no timer lives in
    /// the Studio).
    status_timer: Option<Task<()>>,
    /// Part two: what the inspector keeps (the selection, the banners and
    /// the overlay layout it read, the aspect locks), what it draws, and
    /// its sliders and fields.
    editor_state: EditorState,
    editor: EditorModel,
    controls: Controls,
    /// Asks the compositor for its camera frame while the page shows
    /// (`entered` starts it, `left` drops it).
    camera_frame_poll: Option<Task<()>>,
}

/// How often the Scene page asks for the compositor's camera frame while
/// the landscape-camera hint can show.
const CAMERA_FRAME_POLL: Duration = Duration::from_secs(1);

impl EventEmitter<SceneNavigate> for ScenePage {}

/// `process.platform`'s name for this build.
fn platform() -> Option<&'static str> {
    videorc_app_core::studio::scenes::host_platform()
}

/// A Wayland session.
fn wayland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// Hide screen's hint says its key won't work here (`globalShortcutsUnavailable`)
/// only in a Wayland session whose live registration hears no keys: with the
/// GlobalShortcuts portal running, Wayland hears them, as Settings →
/// Shortcuts and Set key… read it. The hint's words are Wayland's, so another
/// platform's refusal never borrows them.
fn hide_key_unavailable(wayland: bool, registration_unavailable: Option<&str>) -> bool {
    wayland && registration_unavailable.is_some()
}

/// [`hide_key_unavailable`] for this session, from the app's shortcuts.
fn hide_key_unavailable_now(hotkeys: &crate::app::hotkeys::Hotkeys) -> bool {
    hide_key_unavailable(wayland(), hotkeys.registration().unavailable.as_deref())
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// `new Date().toISOString()`.
fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl ScenePage {
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        hotkeys: crate::app::hotkeys::Hotkeys,
        preview: Entity<Preview>,
        folders: crate::app::managed_folders::ManagedFolders,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The canvas follows the preview between docked and its own window.
        cx.observe(&preview, |_, _, cx| cx.notify()).detach();
        // Before the first look below: a receiver made in its task counts
        // what changed until that task's first turn as seen, and with nothing
        // after it the page would keep showing what was.
        let mut states = studio.cloud();
        let mut snapshots = studio.watch();
        let model = SceneModel::of(
            &studio.watch().borrow(),
            platform(),
            hide_key_unavailable_now(&hotkeys),
        );
        let dialogs = cx.new(|cx| {
            SceneDialogs::new(studio.clone(), runtime.clone(), hotkeys.clone(), window, cx)
        });
        let controls = Controls::new(window, cx);
        let add_app_search =
            cx.new(|cx| InputState::new(window, cx).placeholder(model::copy::SEARCH_OPEN_APPS));
        cx.observe(&add_app_search, |_, _, cx| cx.notify()).detach();
        #[cfg(debug_assertions)]
        let mut editor_state = EditorState::default();
        #[cfg(not(debug_assertions))]
        let editor_state = EditorState::default();
        let editor = EditorModel::of(
            &studio.watch().borrow(),
            &editor_state,
            talk_show_room(studio.cloud_now().status.as_ref()).open,
            crate::cameras::background_limit,
            platform(),
        );
        // So does a computer that runs no more of them.
        crate::cameras::on_background_limits(cx, |page, cx| page.refresh_editor(cx));
        // The room's phase turns the Background's effects off (P580).
        cx.spawn(async move |this, cx| {
            while states.changed().await.is_ok() {
                if this.update(cx, |page, cx| page.refresh_editor(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while snapshots.changed().await.is_ok() {
                let snapshot = snapshots.borrow_and_update().clone();
                if this
                    .update(cx, |page, cx| page.rebuild(&snapshot, cx))
                    .is_err()
                {
                    break;
                }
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
                        .update(cx, |page, cx| {
                            page.smoke_scene_banners_seed = seed.clone();
                            page.editor_state.smoke_seed = seed;
                            if page.editor_state.smoke_seed.is_none() {
                                page.editor_state.smoke_screen_transform = None;
                            }
                            page.refresh_editor(cx);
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
        #[cfg(debug_assertions)]
        {
            editor_state.smoke_seed = initial_smoke_seed.clone();
        }
        let mut page = Self {
            studio,
            runtime,
            focus: cx.focus_handle(),
            preview,
            stage: stage::Stage::new(),
            undo_available: false,
            user_data_dir: folders.user_data_dir().to_path_buf(),
            folders,
            avatar_picture: None,
            scroll: ScrollHandle::new(),
            lead_scroll: ScrollHandle::new(),
            inspector_scroll: ScrollHandle::new(),
            background_focus: cx.focus_handle().tab_stop(true),
            background_reveal: Rc::new(Cell::new(false)),
            background_focus_pending: false,
            #[cfg(debug_assertions)]
            smoke_scene_banners_seed: initial_smoke_seed,
            #[cfg(debug_assertions)]
            smoke_force_layout_only: false,
            model,
            dialogs,
            hotkeys,
            row_stills: Default::default(),
            row_drag: None,
            row_focus: Default::default(),
            add_app_open: false,
            add_app_search,
            status_timer: None,
            editor_state,
            editor,
            controls,
            camera_frame_poll: None,
        };
        let snapshot = page.studio.watch().borrow().clone();
        page.schedule_status_line(&snapshot, cx);
        page.update_editor(&snapshot, cx);
        page
    }

    fn rebuild(&mut self, snapshot: &StudioSnapshot, cx: &mut Context<Self>) {
        let model = SceneModel::of(
            snapshot,
            platform(),
            hide_key_unavailable_now(&self.hotkeys),
        );
        self.schedule_status_line(snapshot, cx);
        if model != self.model {
            self.model = model;
            cx.notify();
        }
        let undo_available = self.studio.layout_undo_available();
        if undo_available != self.undo_available {
            self.undo_available = undo_available;
            cx.notify();
        }
        self.update_editor(snapshot, cx);
    }

    /// The inspector's model again; the banners and the overlay layout are
    /// read once per connection, after every write, and when the backend
    /// says the banners changed.
    fn update_editor(&mut self, snapshot: &StudioSnapshot, cx: &mut Context<Self>) {
        let connected = matches!(snapshot.connection, Connection::Connected { .. });
        if connected
            && (self.controls.lists_generation != Some(snapshot.connection_generation)
                || self.controls.banners_revision != Some(snapshot.banners_revision))
        {
            self.controls.lists_generation = Some(snapshot.connection_generation);
            self.controls.banners_revision = Some(snapshot.banners_revision);
            self.load_lists(cx);
        }
        // The compositor's camera frame belongs to the connection that sent
        // it: forget it while the backend is away, so the landscape-camera
        // hint never shows a size from a backend that is gone.
        if !connected {
            self.editor_state.camera_frame = None;
        }
        let room_open = talk_show_room(self.studio.cloud_now().status.as_ref()).open;
        let previous_selection = self.editor.selection.clone();
        let editor = EditorModel::of(
            snapshot,
            &self.editor_state,
            room_open,
            crate::cameras::background_limit,
            platform(),
        );
        // The default selection sticks (`layout-tab.tsx` 530-547); "Overlays
        // on" goes back to Horizontal once the vertical leg is gone.
        self.editor_state.selection = Some(editor.selection.clone());
        if editor.overlays_on.is_none() {
            self.editor_state.overlays_vertical = false;
        }
        if editor != self.editor {
            let selection_changed = editor.selection != previous_selection;
            self.editor = editor;
            // Selecting a different source, overlay or banner starts the
            // right-hand inspector at its top (e.g. clicking a banner row at
            // the foot of the column reveals BannerInspector), while editing
            // controls on the same selection keeps its scroll offset.
            if selection_changed && !self.background_reveal.get() {
                self.inspector_scroll.set_offset(point(px(0.), px(0.)));
            }
            cx.notify();
        }
    }

    /// The inspector's model from the latest snapshot (after a page-side
    /// change: a selection, a list read, a precise edit in flight).
    fn refresh_editor(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.studio.snapshot();
        self.update_editor(&snapshot, cx);
    }

    /// `banners.list`, `overlays.layout.get` and
    /// `comments.highlight.size.get`.
    fn load_lists(&mut self, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        let read = self.runtime.spawn(async move {
            let banners = studio.banners().await.ok().and_then(parse_banners);
            let overlay = studio.overlay_layout().await.ok();
            let highlight_size = studio.highlight_size().await.ok();
            // The avatar's idle picture, for its square on the schematic.
            let persona = studio
                .backend()
                .request("cohost.settings.get", serde_json::json!({}))
                .await
                .ok()
                .and_then(|value| CohostSettingsView::from_json(&value))
                .map(|settings| settings.persona);
            (banners, overlay, persona, highlight_size)
        });
        cx.spawn(async move |this, cx| {
            let Ok((banners, overlay, persona, highlight_size)) = read.await else {
                return;
            };
            let _ = this.update(cx, |page, cx| {
                if let Some(persona) = persona {
                    page.avatar_picture = persona
                        .and_then(|persona| persona.images.idle)
                        .and_then(|idle| pictures::managed_path(&page.user_data_dir, &idle));
                }
                if let Some(banners) = banners {
                    page.editor_state.banners = banners;
                    page.editor_state.banners_loaded = true;
                }
                if let Some(layout) = overlay {
                    page.editor_state.overlay_layout = Some(layout);
                }
                if let Some(size) = highlight_size {
                    page.editor_state.highlight_size = Some(size);
                }
                page.refresh_editor(cx);
            });
        })
        .detach();
    }

    /// The switch status line shows 1.5 s after a switch starts (at once
    /// when it replaced another): draw again then.
    fn schedule_status_line(&mut self, snapshot: &StudioSnapshot, cx: &mut Context<Self>) {
        self.status_timer = None;
        let Some(at) = snapshot.scenes.progress_line_at() else {
            return;
        };
        let now = epoch_ms();
        if at <= now {
            return;
        }
        let wait = Duration::from_millis(at - now);
        self.status_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
    }

    /// Runs a Studio call on the core's runtime.
    fn run(&self, job: impl std::future::Future<Output = ()> + Send + 'static) {
        self.runtime.spawn(job);
    }

    fn navigate(&mut self, to: SceneNavigate, cx: &mut Context<Self>) {
        cx.emit(to);
    }

    /// The page's focus, for the shell to focus on entry.
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// The page closes (another page opened): the stage lets go of what it
    /// holds on the live picture.
    pub fn left(&mut self, cx: &mut Context<Self>) {
        // Dropping the task stops the camera frame questions.
        self.camera_frame_poll = None;
        if self.editor_state.camera_frame.take().is_some() {
            self.refresh_editor(cx);
        }
        self.stage_left(cx);
    }

    /// Whether the page asks the compositor for its camera frame now: the
    /// backend is there and the scene is the vertical camera-only one.
    fn camera_frame_wanted(&self) -> bool {
        let snapshot = self.studio.watch();
        let snapshot = snapshot.borrow();
        matches!(snapshot.connection, Connection::Connected { .. })
            && wants_camera_frame(&snapshot.settings.capture_doc["layout"])
    }

    /// The compositor's camera frame size, for the Lens's landscape-camera
    /// hint (portrait camera plan, Slice 3). The app's socket doesn't hear
    /// `compositor.status` (main.rs `backend_events` leaves it out: one every
    /// 2 s, ~2.3 KB each, to every page), so while
    /// the page shows it asks once a second, and only in the vertical
    /// camera-only scene with the backend there (`camera_frame_wanted`).
    /// Redraws only when the size changes; the size is forgotten while not
    /// asked for, and `update_editor` forgets it while the backend is away.
    fn start_camera_frame_poll(&mut self, cx: &mut Context<Self>) {
        if self.camera_frame_poll.is_some() {
            return;
        }
        let client = self.studio.backend().clone();
        let runtime = self.runtime.clone();
        self.camera_frame_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(wanted) = this.update(cx, |page, cx| {
                    let wanted = page.camera_frame_wanted();
                    if !wanted && page.editor_state.camera_frame.take().is_some() {
                        page.refresh_editor(cx);
                    }
                    wanted
                }) else {
                    break;
                };
                if wanted {
                    let call = client.clone();
                    let frame = match runtime
                        .spawn(async move { call.call::<CompositorStatusGet>(&()).await })
                        .await
                    {
                        Ok(Ok(status)) => compositor_camera_frame(&status),
                        _ => None,
                    };
                    let alive = this.update(cx, |page, cx| {
                        // The scene or the backend may have changed meanwhile.
                        let frame = frame.filter(|_| page.camera_frame_wanted());
                        if page.editor_state.camera_frame != frame {
                            page.editor_state.camera_frame = frame;
                            page.refresh_editor(cx);
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                }
                cx.background_executor().timer(CAMERA_FRAME_POLL).await;
            }
        }));
    }

    /// The page opens: the banners, the overlay layout and the avatar's
    /// picture are read again (another page may have changed them).
    pub fn entered(&mut self, cx: &mut Context<Self>) {
        self.start_camera_frame_poll(cx);
        let snapshot = self.studio.snapshot();
        if matches!(snapshot.connection, Connection::Connected { .. }) {
            self.load_lists(cx);
            self.ask_row_stills(cx);
        }
    }
}

impl Render for ScenePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.background_focus_pending {
            self.background_focus_pending = false;
            let focus = self.background_focus.clone();
            window.defer(cx, move |window, cx| {
                window.focus(&focus, cx);
            });
        }
        // The inspector waits while a stage gesture runs.
        let dragging = self.stage.phase() == stage::StagePhase::Dragging;
        if dragging != self.editor_state.stage_dragging {
            self.editor_state.stage_dragging = dragging;
            self.refresh_editor(cx);
        }
        self.sync_controls(window, cx);
        let two_columns = page_width(window) >= CONFIG_GRID_TWO_COLUMNS;
        let inspector_scroll = if two_columns {
            self.inspector_scroll.clone()
        } else {
            self.scroll.clone()
        };
        let list = self.scenes_section(window, cx);
        let layout = self.layout_section(window, cx);
        let canvas = self.canvas_section(window, cx);
        let hide = self.hide_screen_section(two_columns, window, cx);
        let inspector = self.inspector_column(inspector_scroll, window, cx);

        // X1: the lead column (Scenes, Layout, Canvas, Hide screen) and the
        // inspector beside it from 940 px of page (`SCENE_GRID`,
        // `minmax(0,1.3fr) minmax(0,1fr)`, a hairline between), each scrolling
        // independently so fine inspector adjustments keep the live canvas in
        // view while tall lead content (many scenes, portrait canvas, macOS
        // password managers) remains reachable; below 940 px the sections stack
        // under one page scroll.
        let lead = div()
            .id("scene-lead-column")
            .flex()
            .flex_col()
            .min_w_0()
            .child(list)
            .child(layout)
            .child(canvas)
            .child(hide);
        let grid = ConfigGrid::new("scene-grid")
            .tracks(SCENE_GRID)
            .two_columns(two_columns)
            .scroll_column_with_handle(ConfigColumn::Lead, self.lead_scroll.clone())
            .scroll_column_with_handle(ConfigColumn::Trail, self.inspector_scroll.clone())
            .child(lead)
            .child(div().min_w_0().child(inspector));
        let body = if two_columns {
            grid.into_any_element()
        } else {
            div()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .child(
                    ScrollArea::new("scene-scroll")
                        .handle(self.scroll.clone())
                        .child(grid),
                )
                .into_any_element()
        };
        div()
            .id("scene-page")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|page, _: &UndoLayout, _, cx| page.undo_key(cx)))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.))
            .child(body)
            .child(self.camera_reset_dialog(cx))
            .child(self.choose_image_dialog(window, cx))
            .child(self.dialogs.clone())
    }
}

/// The page's doors into the shared dialogs.
impl ScenePage {
    fn open_rename(&mut self, id: &str, _name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.dialogs
            .update(cx, |dialogs, cx| dialogs.open_rename(id, None, window, cx));
    }

    fn open_delete(
        &mut self,
        id: &str,
        _name: &str,
        _next: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialogs
            .update(cx, |dialogs, cx| dialogs.open_delete(id, None, window, cx));
    }

    fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialogs
            .update(cx, |dialogs, cx| dialogs.open_add(None, window, cx));
    }

    fn open_change_screen(
        &mut self,
        id: &str,
        for_layout: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialogs.update(cx, |dialogs, cx| {
            dialogs.open_change_screen(id, for_layout, None, window, cx)
        });
    }

    fn open_set_key(&mut self, id: &str, _name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.dialogs
            .update(cx, |dialogs, cx| dialogs.open_set_key(id, None, window, cx));
    }

    fn open_guests(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.dialogs
            .update(cx, |dialogs, cx| dialogs.open_guests(id, None, window, cx));
    }

    fn open_resolve_for(
        &mut self,
        id: &str,
        apply_failed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialogs.update(cx, |dialogs, cx| {
            dialogs.open_resolve(id, apply_failed, None, window, cx)
        });
    }

    /// Debug-only parity seed (`scene-stage-parity-seed`) for Resolve scene
    /// sources (`P481`-`P485`) and layout-only stage states (`P530`).
    #[cfg(debug_assertions)]
    pub fn smoke_stage_parity_seed(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        use serde_json::Value;

        if let Some(key) = params
            .keys()
            .find(|key| !matches!(key.as_str(), "reset" | "resolve" | "layoutOnly"))
        {
            return Err(format!(
                "scene-stage-parity-seed: unknown parameter {key:?}."
            ));
        }

        if params.get("reset") == Some(&Value::Bool(true)) {
            self.smoke_force_layout_only = false;
            self.preview
                .update(cx, |preview, _| preview.set_docked_shown(true));
            self.dialogs.update(cx, |dialogs, cx| {
                dialogs.smoke_seed_resolve(false, false, false, false, window, cx);
            });
            cx.notify();
            return Ok(serde_json::json!({ "ok": true, "reset": true }));
        }

        if let Some(layout_only) = params.get("layoutOnly") {
            let Some(force) = layout_only.as_bool() else {
                return Err("scene-stage-parity-seed: layoutOnly must be a bool.".into());
            };
            self.smoke_force_layout_only = force;
            self.preview
                .update(cx, |preview, _| preview.set_docked_shown(!force));
        }

        if let Some(resolve_val) = params.get("resolve") {
            match resolve_val {
                Value::Null | Value::Bool(false) => {
                    self.dialogs.update(cx, |dialogs, cx| {
                        dialogs.smoke_seed_resolve(false, false, false, false, window, cx);
                    });
                }
                Value::Object(map) => {
                    let open = map.get("open").and_then(Value::as_bool).unwrap_or(true);
                    let with_background = map
                        .get("withBackground")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let apply_failed = map
                        .get("applyFailed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let without_background = map
                        .get("withoutBackground")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    self.dialogs.update(cx, |dialogs, cx| {
                        dialogs.smoke_seed_resolve(
                            open,
                            with_background,
                            apply_failed,
                            without_background,
                            window,
                            cx,
                        );
                    });
                }
                _ => {
                    return Err(
                        "scene-stage-parity-seed: resolve must be an object, false, or null."
                            .into(),
                    );
                }
            }
        }

        cx.notify();
        Ok(serde_json::json!({ "ok": true }))
    }
}

#[cfg(test)]
mod camera_frame_tests {
    /// The landscape-camera hint asks for `compositor.status` while the Scene
    /// page shows (`start_camera_frame_poll`), and so do Health (its frame
    /// pipeline) and Images (the live background's still line) while they
    /// show. The event stays out of the app's socket on purpose: one every
    /// 2 s, ~2.3 KB each, to every page (2026-12-13, #3070's hint never
    /// showed because the page waited for this event; Health's counters
    /// froze and Images' still line never showed the same way).
    #[test]
    fn compositor_status_stays_out_of_the_app_event_list() {
        assert!(
            !crate::backend_events().contains(&"compositor.status"),
            "compositor.status joined the app's event list: the Scene, Health and Images pages poll it while they show instead"
        );
    }
}

#[cfg(test)]
mod scroll_tests {
    use super::*;
    use crate::test_backend;
    use gpui::{
        Modifiers, PlatformInput, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext,
        TouchPhase, VisualTestContext, size,
    };
    use videorc_app_core::editor::inspector::InspectorSelection;
    use videorc_app_core::smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector};
    use videorc_app_core::{BackendEvent, BackendState, ClientConfig, Logger, StudioConfig};
    use videorc_protocol::{Scene, SceneSource, SceneSourceKind, SceneTransform};

    fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn full_frame() -> SceneTransform {
        SceneTransform {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            crop_left: 0.0,
            crop_top: 0.0,
            crop_right: 0.0,
            crop_bottom: 0.0,
        }
    }

    fn camera_and_screen_scene() -> Scene {
        let frame = full_frame();
        Scene {
            id: "scene-1".into(),
            name: "Camera only".into(),
            sources: vec![
                SceneSource {
                    id: "source:camera".into(),
                    name: "FaceTime HD Camera".into(),
                    kind: SceneSourceKind::Camera,
                    device_id: Some("cam-1".into()),
                    transform: frame.clone(),
                    default_transform: frame.clone(),
                    visible: true,
                    locked: false,
                },
                SceneSource {
                    id: "source:screen".into(),
                    name: "Display 1".into(),
                    kind: SceneSourceKind::Screen,
                    device_id: Some("screen-1".into()),
                    transform: frame.clone(),
                    default_transform: frame,
                    visible: true,
                    locked: false,
                },
            ],
            outputs: Vec::new(),
            background: None,
        }
    }

    fn mount_scene(
        cx: &mut TestAppContext,
        runtime: &tokio::runtime::Runtime,
        width: f32,
        height: f32,
    ) -> (
        tokio::sync::watch::Sender<BackendState>,
        Entity<ScenePage>,
        VisualTestContext,
    ) {
        mount_scene_then(cx, runtime, width, height, |_, _| {})
    }

    /// [`mount_scene`], with `then` run after the page's first look and
    /// before its tasks' first turn.
    fn mount_scene_then(
        cx: &mut TestAppContext,
        runtime: &tokio::runtime::Runtime,
        width: f32,
        height: f32,
        then: impl FnOnce(&AppStudio, &mut ScenePage) + 'static,
    ) -> (
        tokio::sync::watch::Sender<BackendState>,
        Entity<ScenePage>,
        VisualTestContext,
    ) {
        cx.update(videorc_kit::init);
        let (backend_state, backend) = tokio::sync::watch::channel(BackendState::Starting {
            generation: 0,
            attempt: None,
        });
        let (client, _) = BackendClient::start(backend, ClientConfig::default());
        let studio = Arc::new(Studio::new(Arc::new(client), StudioConfig::default()));
        runtime.block_on(studio.handle_event(BackendEvent::SceneChanged(Box::new(
            camera_and_screen_scene(),
        ))));
        let handle = runtime.handle().clone();
        let window_handle = cx.open_window(size(px(width), px(height)), move |window, cx| {
            let preview = Preview::stub_for_test(cx);
            let hotkeys = crate::app::hotkeys::Hotkeys::noop_for_test(Logger::silent());
            let user_data_dir =
                std::env::temp_dir().join(format!("videorc-scene-scroll-{}", std::process::id()));
            let folders = crate::app::managed_folders::ManagedFolders::fixed(user_data_dir);
            let mut page = ScenePage::new(
                studio.clone(),
                handle,
                hotkeys,
                preview,
                folders,
                window,
                cx,
            );
            then(&studio, &mut page);
            page
        });
        let view = window_handle.root(cx).unwrap();
        let mut window = VisualTestContext::from_window(window_handle.into(), cx);
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        (backend_state, view, window)
    }

    fn wheel(window: &mut VisualTestContext, x: f32, y: f32, dy: f32) {
        window.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position: point(px(x), px(y)),
                    delta: ScrollDelta::Pixels(point(px(0.), px(-dy))),
                    modifiers: Modifiers::none(),
                    touch_phase: TouchPhase::Moved,
                    source: ScrollSource::Pointer,
                }),
                cx,
            );
        });
        window.run_until_parked();
    }

    fn canvas_bounds(window: &mut VisualTestContext) -> [f64; 4] {
        let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
        let tree = parse_gpui_tree(&dump).unwrap();
        let node = UiSelector {
            id: Some("scene-canvas-box".into()),
            ..Default::default()
        }
        .find(&tree)
        .expect("scene-canvas-box should be in the accessibility tree");
        let rect = node.bounds.expect("scene-canvas-box should have bounds");
        [rect.x, rect.y, rect.width, rect.height]
    }

    /// The scene changes before the page's task had a turn, and nothing
    /// changes after it.
    #[gpui::test]
    fn a_scene_changed_before_the_page_listened_still_shows(cx: &mut TestAppContext) {
        let runtime = test_runtime();
        let _entered = runtime.enter();
        let source = |id: &str| InspectorSelection::Source(id.into());
        let camera = source("source:camera");
        let (_backend, page, window) =
            mount_scene_then(cx, &runtime, 1280.0, 600.0, move |studio, page| {
                assert_eq!(page.editor.selection, camera);
                let mut scene = camera_and_screen_scene();
                scene.sources.remove(0);
                test_backend::land(studio, BackendEvent::SceneChanged(Box::new(scene)));
            });
        page.read_with(&window, |page, _| {
            assert_eq!(page.editor.selection, source("source:screen"));
        });
    }

    /// A room's status turns the Background's effects off. Off the Mac its
    /// reason sits behind the platform's own, so this looks for the read
    /// itself: the editor drops a word that no read would give it.
    #[gpui::test]
    fn a_cloud_status_sent_before_the_page_listened_is_read(cx: &mut TestAppContext) {
        let runtime = test_runtime();
        let _entered = runtime.enter();
        let (_backend, page, window) =
            mount_scene_then(cx, &runtime, 1280.0, 600.0, |studio, page| {
                page.editor.canvas_description = "Not read again".into();
                let status = BackendEvent::Untyped {
                    event: "cloud.state".into(),
                    payload: serde_json::json!({ "phase": "off", "entitled": true }),
                };
                test_backend::land(studio, status);
                assert!(studio.cloud_now().status.is_some());
            });
        page.read_with(&window, |page, _| {
            assert_ne!(page.editor.canvas_description, "Not read again");
        });
    }

    #[gpui::test]
    fn wide_scene_scrolls_right_inspector_independently_of_left_canvas(cx: &mut TestAppContext) {
        let runtime = test_runtime();
        let _entered = runtime.enter();
        // 1280 px window -> 1072 px page width (>= 940 px two-column breakpoint),
        // 600 px tall so both the lead column and camera inspector overflow.
        let (_backend, page, mut window) = mount_scene(cx, &runtime, 1280.0, 600.0);

        let (lead_max, inspector_max, narrow_max) = page.read_with(&window, |page, _| {
            (
                page.lead_scroll.max_offset().y,
                page.inspector_scroll.max_offset().y,
                page.scroll.max_offset().y,
            )
        });
        assert!(
            inspector_max > px(200.0),
            "camera inspector should overflow vertically in a 600 px window: {inspector_max:?}"
        );
        assert!(
            lead_max > px(50.0),
            "lead column (Scenes, Layout, Canvas, Hide screen) should overflow in a 600 px window: {lead_max:?}"
        );
        assert_eq!(
            narrow_max,
            px(0.0),
            "outer narrow scroll must not be mounted in wide two-column mode"
        );

        let canvas_before = canvas_bounds(&mut window);

        // Scroll on the right-hand inspector (~x = 1000 in 1280 px window).
        wheel(&mut window, 1000.0, 300.0, 260.0);
        let (lead_y, inspector_y) = page.read_with(&window, |page, _| {
            (
                page.lead_scroll.offset().y,
                page.inspector_scroll.offset().y,
            )
        });
        let canvas_after = canvas_bounds(&mut window);

        assert!(
            inspector_y < px(-100.0),
            "scrolling over the right inspector must scroll the inspector down: {inspector_y:?}"
        );
        assert_eq!(
            lead_y,
            px(0.0),
            "scrolling over the right inspector must not scroll the left lead column"
        );
        assert_eq!(
            canvas_after, canvas_before,
            "the canvas on the left must stay stationary while scrolling the right inspector"
        );

        // Scrolling over the left column moves only the left column so Scenes,
        // Canvas, and Hide screen remain reachable without losing inspector scroll.
        wheel(&mut window, 300.0, 300.0, 120.0);
        let (lead_after_left, inspector_after_left) = page.read_with(&window, |page, _| {
            (
                page.lead_scroll.offset().y,
                page.inspector_scroll.offset().y,
            )
        });
        assert!(
            lead_after_left < px(-40.0),
            "left column must still scroll independently when hovered: {lead_after_left:?}"
        );
        assert_eq!(
            inspector_after_left, inspector_y,
            "scrolling the left column must not move the right inspector"
        );
    }

    #[gpui::test]
    fn wide_reveal_background_and_selection_change_target_inspector_scroll(
        cx: &mut TestAppContext,
    ) {
        let runtime = test_runtime();
        let _entered = runtime.enter();
        let (_backend, page, mut window) = mount_scene(cx, &runtime, 1280.0, 600.0);

        // Scroll inspector way down (e.g. down toward Camera look / Banners).
        let max_y = page.read_with(&window, |page, _| page.inspector_scroll.max_offset().y);
        assert!(max_y > px(300.0), "inspector should overflow: {max_y:?}");
        page.read_with(&window, |page, _| {
            page.inspector_scroll.set_offset(point(px(0.), -max_y));
        });
        window.run_until_parked();

        // Triggering Background settings (⌘K) brings Background back into view
        // via inspector_scroll while leaving lead_scroll untouched.
        page.update_in(&mut window, |page, window, cx| {
            page.reveal_background(window, cx);
        });
        window.run_until_parked();
        let (lead_y, inspector_y) = page.read_with(&window, |page, _| {
            (
                page.lead_scroll.offset().y,
                page.inspector_scroll.offset().y,
            )
        });
        assert_eq!(
            lead_y,
            px(0.0),
            "reveal_background in wide mode must not scroll the lead column"
        );
        assert!(
            inspector_y > -max_y + px(50.0),
            "reveal_background must scroll inspector_scroll back up toward Background (was -{max_y:?}, now {inspector_y:?})"
        );

        // Editing controls while keeping the same selection preserves the
        // inspector scroll position.
        page.read_with(&window, |page, _| {
            page.lead_scroll.set_offset(point(px(0.), px(-40.)));
            page.inspector_scroll.set_offset(point(px(0.), px(-200.)));
        });
        page.update_in(&mut window, |page, _, cx| {
            page.editor_state.stage_dragging = !page.editor_state.stage_dragging;
            page.refresh_editor(cx);
        });
        window.run_until_parked();
        let preserved = page.read_with(&window, |page, _| page.inspector_scroll.offset().y);
        assert_eq!(
            preserved,
            px(-200.0),
            "refreshing the same selection must preserve inspector scroll"
        );

        // Switching selection from Camera to Screen resets inspector_scroll
        // to top while lead_scroll stays put.
        page.update_in(&mut window, |page, _, cx| {
            page.editor_state.stage_dragging = false;
            page.editor_state.selection = Some(InspectorSelection::Source("source:screen".into()));
            page.refresh_editor(cx);
        });
        window.run_until_parked();
        let (lead_after, inspector_after) = page.read_with(&window, |page, _| {
            (
                page.lead_scroll.offset().y,
                page.inspector_scroll.offset().y,
            )
        });
        assert_eq!(
            inspector_after,
            px(0.0),
            "changing the selected source must reset inspector scroll to top"
        );
        assert_eq!(
            lead_after,
            px(-40.0),
            "changing the selected source must preserve lead scroll"
        );
    }

    #[gpui::test]
    fn narrow_scene_falls_back_to_single_page_scroll(cx: &mut TestAppContext) {
        let runtime = test_runtime();
        let _entered = runtime.enter();
        // 1000 px window -> 792 px page width (< 940 px breakpoint): single stacked column.
        let (_backend, page, mut window) = mount_scene(cx, &runtime, 1000.0, 600.0);

        let (narrow_max, lead_max, inspector_max) = page.read_with(&window, |page, _| {
            (
                page.scroll.max_offset().y,
                page.lead_scroll.max_offset().y,
                page.inspector_scroll.max_offset().y,
            )
        });
        assert!(
            narrow_max > px(400.0),
            "narrow stacked Scene page should scroll as one: {narrow_max:?}"
        );
        assert_eq!(
            lead_max,
            px(0.0),
            "narrow stacked Scene page must not nest a lead scroll area"
        );
        assert_eq!(
            inspector_max,
            px(0.0),
            "narrow stacked Scene page must not nest an inspector scroll area"
        );

        wheel(&mut window, 500.0, 300.0, 240.0);
        let narrow_y = page.read_with(&window, |page, _| page.scroll.offset().y);
        assert!(
            narrow_y < px(-100.0),
            "wheel scroll in narrow mode must scroll the whole-page ScrollArea: {narrow_y:?}"
        );

        // Background settings (⌘K) in narrow mode scrolls the whole-page scroll
        // handle (where Background is mounted) rather than the unmounted wide
        // inspector handle.
        page.read_with(&window, |page, _| {
            page.scroll.set_offset(point(px(0.), px(0.)));
        });
        window.run_until_parked();
        page.update_in(&mut window, |page, window, cx| {
            page.reveal_background(window, cx);
        });
        window.run_until_parked();
        let (narrow_after_reveal, inspector_after_reveal) = page.read_with(&window, |page, _| {
            (page.scroll.offset().y, page.inspector_scroll.offset().y)
        });
        assert!(
            narrow_after_reveal < px(-100.0),
            "reveal_background in narrow mode must scroll the whole-page scroll down to Background: {narrow_after_reveal:?}"
        );
        assert_eq!(
            inspector_after_reveal,
            px(0.0),
            "narrow mode must not touch the unmounted wide inspector scroll"
        );
    }
}

#[cfg(test)]
mod hide_key_tests {
    use super::hide_key_unavailable;

    /// A Wayland session with the GlobalShortcuts portal running hears the
    /// Hide screen key, so its hint promises it works from any app.
    #[test]
    fn a_working_wayland_portal_does_not_warn() {
        assert!(!hide_key_unavailable(true, None));
    }

    #[test]
    fn a_wayland_session_without_a_portal_warns() {
        assert!(hide_key_unavailable(
            true,
            Some("Global shortcuts can't work in this Wayland session")
        ));
    }

    /// The warning's words are Wayland's: a refusal elsewhere never borrows them.
    #[test]
    fn another_platforms_refusal_never_says_wayland() {
        assert!(!hide_key_unavailable(
            false,
            Some("A key couldn't be registered")
        ));
        assert!(!hide_key_unavailable(false, None));
    }
}
