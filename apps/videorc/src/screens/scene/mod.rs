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
//! runtime. The page scrolls as one: the scene list at full width, then the
//! lead column (Layout, Canvas, Hide screen) with the inspector beside it
//! from 940 px of page width (`@min-[940px]/page`), under it below that.

mod banners;
mod camera;
mod canvas;
mod controls;
pub mod dialogs;
pub mod editor;
mod hide_screen;
mod inspector;
mod layout;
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
    div, prelude::*,
};
use videorc_app_core::client::methods::CompositorStatusGet;
use videorc_app_core::editor::inspector::{compositor_camera_frame, wants_camera_frame};
use videorc_app_core::nav::PageId;
use videorc_app_core::settings_page::SettingsTab;
use videorc_app_core::studio::Connection;
use videorc_app_core::studio::screen_views::talk_show_room;
use videorc_app_core::{BackendClient, Studio, StudioSnapshot};
use videorc_kit::input::InputState;
use videorc_kit::page::{ConfigGrid, SCENE_GRID};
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
    /// Where the banner images and the avatar's pictures are (the stage
    /// draws them on the schematic).
    user_data_dir: PathBuf,
    /// The avatar's own idle picture, as Settings last said; None draws the
    /// golem (`buddyStateImageUrl`).
    avatar_picture: Option<PathBuf>,
    /// The page's scroll, so Background settings can bring the camera's
    /// Background into view (P575).
    scroll: ScrollHandle,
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

/// A Wayland session hears no global key (`globalShortcutsUnavailable`).
fn wayland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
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
        user_data_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The canvas follows the preview between docked and its own window.
        cx.observe(&preview, |_, _, cx| cx.notify()).detach();
        let model = SceneModel::of(&studio.watch().borrow(), platform(), wayland());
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
            platform(),
        );
        // The room's phase turns the Background's effects off (P580).
        let cloud = studio.clone();
        cx.spawn(async move |this, cx| {
            let mut states = cloud.cloud();
            while states.changed().await.is_ok() {
                if this.update(cx, |page, cx| page.refresh_editor(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let watch = studio.clone();
        cx.spawn(async move |this, cx| {
            let mut snapshots = watch.watch();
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
            user_data_dir,
            avatar_picture: None,
            scroll: ScrollHandle::new(),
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
        let model = SceneModel::of(snapshot, platform(), wayland());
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
        let editor = EditorModel::of(snapshot, &self.editor_state, room_open, platform());
        // The default selection sticks (`layout-tab.tsx` 530-547); "Overlays
        // on" goes back to Horizontal once the vertical leg is gone.
        self.editor_state.selection = Some(editor.selection.clone());
        if editor.overlays_on.is_none() {
            self.editor_state.overlays_vertical = false;
        }
        if editor != self.editor {
            self.editor = editor;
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
        let list = self.scenes_section(window, cx);
        let layout = self.layout_section(window, cx);
        let canvas = self.canvas_section(window, cx);
        let hide = self.hide_screen_section(window, cx);
        let inspector = self.inspector_column(window, cx);

        // X1: the lead column (Layout, Canvas, Hide screen), and the
        // inspector beside it from 940 px of page (`SCENE_GRID`,
        // `minmax(0,1.3fr) minmax(0,1fr)`, a hairline between), under it
        // below.
        let lead = div()
            .id("scene-lead-column")
            .flex()
            .flex_col()
            .min_w_0()
            .child(layout)
            .child(canvas)
            .child(hide);
        let grid = ConfigGrid::new("scene-grid")
            .tracks(SCENE_GRID)
            .child(lead)
            .child(div().min_w_0().child(inspector));
        div()
            .id("scene-page")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|page, _: &UndoLayout, _, cx| page.undo_key(cx)))
            .relative()
            .size_full()
            .child(
                ScrollArea::new("scene-scroll")
                    .handle(self.scroll.clone())
                    .child(div().flex().flex_col().w_full().child(list).child(grid)),
            )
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
