//! The living preview (`buddy-pet-preview.tsx`): the avatar as it plays on
//! stream, driven by app-core's `PetPlayer` (the idle tick, the blink, sleep,
//! the click cycle over its reactions, talk). A Still avatar plays its four
//! pictures; an Alive one cuts each frame's cell out of its pack's sheets.
//!
//! It redraws on the player's 160 ms idle tick and when a reaction ends,
//! never every frame, and stops while paused or off screen. GPUI can't
//! transform an element, so the stream's bounce and breath (the motion
//! envelope) aren't drawn here; the frames are.
//!
//! A pack's sheet is one large picture (the shipped one is 3200×5120, 65 MB
//! decoded and as much again in the window's atlas). The preview keeps a copy
//! its own size needs, and lets go of it when it closes or has been off
//! screen for [`HIDDEN_KEEP`] (plan 280).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Context, Image, ImageFormat, ImageSource, KeyDownEvent, ObjectFit, RenderImage, Role,
    SharedString, Subscription, SvgRenderer, Window, div, img, prelude::*, px,
};
use videorc_app_core::buddy::pet_pack::{self, Cell, read_manifest, read_pack_file, still_pack};
use videorc_app_core::buddy::pet_player::{Pack, PetPlayer, REACTION_HOLD_MS, TICK_MS};
use videorc_kit::skeleton::Skeleton;
use videorc_kit::theme::{self, hsla};
use videorc_kit::tokens::radius;
use videorc_protocol::buddy_pet::BuddyMotionSettings;

use super::{files, pictures};
use crate::app::thumbnails::shrunk;
use crate::screens::chat_media::release_render_image;

/// `BUDDY_STILL_PACK_ID`: the pack id the preview takes for Still.
pub const STILL_PACK_ID: &str = "still";
/// Still's four pictures, idle the neutral cell.
const STILL_STATES: [(&str, bool); 4] = [
    ("idle", false),
    ("talk", true),
    ("laugh", true),
    ("think", true),
];
const LOAD_FAILED: &str = "Couldn't load the preview.";
/// How long a hidden preview keeps its sheets, so a quick look at another
/// page doesn't read them again.
pub(super) const HIDDEN_KEEP: Duration = Duration::from_secs(30);
/// Pixels a cell keeps for each point it is drawn at: a 2x display's.
const CELL_DENSITY: f32 = 2.0;
/// A creation's built moves, as `files::creation_file` names them.
const CREATION_MANIFEST: &str = "pack/manifest.json";

/// The packs Videorc ships with the app (`buddy-assets/bundled`): the
/// build's resources, or `VIDEORC_BUDDY_BUNDLED_ROOT` where a package puts
/// them elsewhere.
pub fn bundled_root() -> PathBuf {
    std::env::var_os("VIDEORC_BUDDY_BUNDLED_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| videorc_app_core::bundled::current().buddy.clone())
}

/// One sheet of a pack, decoded once at the size the preview needs; `size`
/// is the file's, which the cells are measured in.
struct Sheet {
    picture: Arc<RenderImage>,
    size: (u32, u32),
}

/// Reads a pack again: off the main thread, any number of times.
type ReadPack = Arc<dyn Fn(&SvgRenderer) -> Option<LoadedPack> + Send + Sync>;

/// What the preview draws each frame from.
enum Art {
    /// Still: one whole picture per frame.
    Still(BTreeMap<String, ImageSource>),
    /// Alive: each frame's cell of a sheet.
    Sheets {
        cells: BTreeMap<String, Cell>,
        sheets: BTreeMap<String, Sheet>,
    },
}

pub struct PetPreview {
    size: f32,
    label: SharedString,
    /// What is shown: `still:<pictures>` or `<persona>/<pack>`.
    key: Option<String>,
    art: Option<Art>,
    player: Option<PetPlayer>,
    motion: BuddyMotionSettings,
    error: Option<String>,
    paused: bool,
    active: bool,
    /// Click cycles reactions (Avatar Try/Test). Community Preview is off.
    interactive: bool,
    /// The tick loop runs (one at a time).
    ticking: bool,
    epoch: Instant,
    /// How the shown pack was read, to read it again after a long absence.
    read_pack: Option<ReadPack>,
    /// The sheets went while the preview was hidden.
    unloaded: bool,
    /// Counts the times it was hidden, so an old timer finds itself stale.
    hidden_times: u64,
    /// Lets go of the sheets when the preview closes.
    released: Option<Subscription>,
}

impl PetPreview {
    pub fn new(size: f32, label: impl Into<SharedString>) -> Self {
        Self {
            size,
            label: label.into(),
            key: None,
            art: None,
            player: None,
            motion: BuddyMotionSettings::default(),
            error: None,
            paused: false,
            active: true,
            interactive: true,
            ticking: false,
            epoch: Instant::now(),
            read_pack: None,
            unloaded: false,
            hidden_times: 0,
            released: None,
        }
    }

    fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64() * 1000.0
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn set_label(&mut self, label: impl Into<SharedString>) {
        self.label = label.into();
    }

    /// What the loaded pack offers, for Test's plan.
    pub fn test_pack(&self) -> Option<videorc_app_core::buddy::test_view::TestPack> {
        let player = self.player.as_ref()?;
        Some(videorc_app_core::buddy::test_view::TestPack {
            neutral: player.neutral().to_string(),
            reactions: player.reactions(),
            gazes: player.gazes(),
        })
    }

    /// The preview follows the Motion section (sleep after, the drawn
    /// frames).
    pub fn set_motion(&mut self, motion: BuddyMotionSettings) {
        if motion != self.motion {
            self.motion = motion;
            if let Some(player) = self.player.as_mut() {
                player.set_motion_settings(motion);
            }
        }
    }

    /// The page is on screen (and the window shows): only then does it tick.
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        let was_active = std::mem::replace(&mut self.active, active);
        if was_active && !active {
            self.unload_later(cx);
        } else if active && std::mem::take(&mut self.unloaded) {
            self.reload(cx);
        }
        self.kick(cx);
    }

    /// Drops the sheets once the preview has been hidden for a while.
    fn unload_later(&mut self, cx: &mut Context<Self>) {
        self.hidden_times += 1;
        let hidden = self.hidden_times;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HIDDEN_KEEP).await;
            let _ = this.update(cx, |preview, cx| {
                if !preview.active
                    && preview.hidden_times == hidden
                    && matches!(preview.art, Some(Art::Sheets { .. }))
                {
                    preview.drop_art(cx);
                    preview.unloaded = true;
                }
            });
        })
        .detach();
    }

    /// Reads the dropped sheets again. The player stays, so a pose Test holds
    /// is still held.
    fn reload(&mut self, cx: &mut Context<Self>) {
        if let (Some(key), Some(read)) = (self.key.clone(), self.read_pack.clone()) {
            self.read(key, read, cx);
        }
    }

    #[cfg(test)]
    pub(super) fn holds_sheets(&self) -> bool {
        matches!(self.art, Some(Art::Sheets { .. }))
    }

    /// Lets go of what is drawn, the window's own copies of the sheets too.
    fn drop_art(&mut self, cx: &mut App) {
        if let Some(Art::Sheets { sheets, .. }) = self.art.take() {
            for sheet in sheets.into_values() {
                release_render_image(sheet.picture, cx);
            }
        }
    }

    pub fn set_paused(&mut self, paused: bool, cx: &mut Context<Self>) {
        self.paused = paused;
        if paused && let Some(player) = self.player.as_mut() {
            player.stop();
        }
        self.kick(cx);
        cx.notify();
    }

    /// Electron `interactive={false}`: no click cycle (Community Preview).
    pub fn set_interactive(&mut self, interactive: bool) {
        self.interactive = interactive;
    }

    /// Still: the four pictures (`stillImages`), each a whole frame. A
    /// missing state falls back to idle, then the default pack's.
    pub fn show_still(
        &mut self,
        key: String,
        pictures: Vec<(String, ImageSource)>,
        cx: &mut Context<Self>,
    ) {
        let key = format!("{STILL_PACK_ID}:{key}");
        if self.key.as_deref() == Some(key.as_str()) {
            return;
        }
        let mut art = BTreeMap::new();
        for (state, picture) in pictures {
            art.insert(state, picture);
        }
        let pack = still_pack(&STILL_STATES);
        self.key = Some(key);
        self.error = None;
        self.read_pack = None;
        self.unloaded = false;
        self.player = None;
        self.start(Art::Still(art), pack, cx);
    }

    /// Alive: the worn pack's manifest and sheets, read off the main thread.
    pub fn show_pack(
        &mut self,
        user_data_dir: &Path,
        persona_id: &str,
        pack_id: &str,
        cx: &mut Context<Self>,
    ) {
        let key = format!("{persona_id}/{pack_id}");
        let write_root = user_data_dir.join(pictures::BUDDY_ASSETS_FOLDER);
        let (persona_id, pack_id) = (persona_id.to_string(), pack_id.to_string());
        let cell = self.cell_pixels();
        self.show(
            key,
            Arc::new(move |svg: &SvgRenderer| {
                load_pack(
                    &write_root,
                    &bundled_root(),
                    &persona_id,
                    &pack_id,
                    cell,
                    svg,
                )
            }),
            cx,
        );
    }

    /// The Alive creator's Check: a creation's built moves
    /// (`creations/<build>/pack/`, Electron's `readBuddyCreationFile`), read
    /// again when `reload_key` (the build's finish time) moves.
    pub fn show_creation(
        &mut self,
        user_data_dir: &Path,
        persona_id: &str,
        build_id: &str,
        reload_key: &str,
        cx: &mut Context<Self>,
    ) {
        let key = format!("creation:{persona_id}/{build_id}/{reload_key}");
        let write_root = user_data_dir.join(pictures::BUDDY_ASSETS_FOLDER);
        let folder = files::creation_file(user_data_dir, persona_id, build_id, CREATION_MANIFEST)
            .and_then(|manifest| manifest.parent().map(Path::to_path_buf));
        let cell = self.cell_pixels();
        self.show(
            key,
            Arc::new(move |svg: &SvgRenderer| {
                load_pack_at(folder.as_deref()?, &write_root, cell, svg)
            }),
            cx,
        );
    }

    /// The pixels one cell is drawn at, at most.
    fn cell_pixels(&self) -> u32 {
        (self.size * CELL_DENSITY).ceil() as u32
    }

    /// Shows the pack `read` answers, unless `key` already shows. Hidden long
    /// enough to have dropped its sheets, it reads them when it shows again.
    fn show(&mut self, key: String, read: ReadPack, cx: &mut Context<Self>) {
        if self.key.as_deref() == Some(key.as_str()) {
            return;
        }
        self.unloaded = false;
        self.load(key, read, cx);
    }

    /// Shows a pack from the start.
    fn load(&mut self, key: String, read: ReadPack, cx: &mut Context<Self>) {
        self.key = Some(key.clone());
        self.read_pack = Some(read.clone());
        self.drop_art(cx);
        self.player = None;
        self.error = None;
        self.read(key, read, cx);
    }

    /// Reads a pack off the main thread and plays it, unless a newer choice
    /// overtakes the read.
    fn read(&mut self, key: String, read: ReadPack, cx: &mut Context<Self>) {
        let svg = cx.svg_renderer();
        let read = cx.background_spawn(async move { read(&svg) });
        cx.spawn(async move |this, cx| {
            let loaded = read.await;
            let _ = this.update(cx, |preview, cx| {
                // A newer choice overtook this read.
                if preview.key.as_deref() != Some(key.as_str()) {
                    return;
                }
                match loaded {
                    Some((cells, sheets, pack)) => {
                        preview.start(Art::Sheets { cells, sheets }, pack, cx)
                    }
                    None => {
                        preview.player = None;
                        preview.error = Some(LOAD_FAILED.into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Nothing to show (no pack worn yet).
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.key = None;
        self.drop_art(cx);
        self.read_pack = None;
        self.unloaded = false;
        self.player = None;
        self.error = None;
        cx.notify();
    }

    fn start(&mut self, art: Art, pack: Pack, cx: &mut Context<Self>) {
        let mut seed = self.epoch.elapsed().as_nanos() as u64 | 1;
        let random = Box::new(move || {
            // xorshift: the blink's jitter, nothing that needs more.
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 10_000) as f64 / 10_000.0
        });
        let now = self.now();
        if self.player.is_none() {
            self.player =
                PetPlayer::new(pack, f64::from(self.size), self.motion, false, now, random);
        }
        if self.player.is_none() {
            self.error = Some(LOAD_FAILED.into());
        }
        self.drop_art(cx);
        self.art = Some(art);
        if self.released.is_none() {
            self.released = Some(cx.on_release(|preview, cx| preview.drop_art(cx)));
        }
        if !self.active {
            // Read while hidden: the clock starts now.
            self.unload_later(cx);
        }
        self.kick(cx);
        cx.notify();
    }

    /// Plays a reaction (Try, Test): false when there is nothing to play it.
    pub fn react(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let now = self.now();
        let Some(player) = self.player.as_mut() else {
            return false;
        };
        let played = if player.has_reaction(id) {
            player.react(id, now, REACTION_HOLD_MS, true)
        } else {
            player.hop(now)
        };
        self.kick(cx);
        cx.notify();
        played
    }

    /// Test's state: hold a pose (None lets go), and talk.
    pub fn set_pose(&mut self, pose: Option<&str>, talking: bool, cx: &mut Context<Self>) {
        let now = self.now();
        if let Some(player) = self.player.as_mut() {
            player.pose(pose, now);
            player.set_talking(talking, now);
        }
        self.kick(cx);
        cx.notify();
    }

    fn click(&mut self, cx: &mut Context<Self>) {
        let now = self.now();
        if let Some(player) = self.player.as_mut()
            && player.click(now).is_some()
        {
            self.kick(cx);
            cx.notify();
        }
    }

    fn recenter(&mut self, cx: &mut Context<Self>) {
        if let Some(player) = self.player.as_mut()
            && player.center()
        {
            cx.notify();
        }
    }

    fn should_tick(&self) -> bool {
        self.active && !self.paused && self.player.is_some()
    }

    /// Starts the tick loop when it should run and isn't: one timer at the
    /// player's idle pace, never a frame loop.
    fn kick(&mut self, cx: &mut Context<Self>) {
        if self.ticking || !self.should_tick() {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(TICK_MS as u64))
                    .await;
                let go_on = this
                    .update(cx, |preview, cx| {
                        if !preview.should_tick() {
                            preview.ticking = false;
                            return false;
                        }
                        let now = preview.now();
                        let talking = preview.player.as_ref().is_some_and(PetPlayer::is_talking);
                        let changed = preview
                            .player
                            .as_mut()
                            .is_some_and(|player| player.tick(now));
                        if changed || talking {
                            if let Some(player) = preview.player.as_mut() {
                                // Talk steps its mouth through `advance`.
                                let _ = player.advance(now);
                            }
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !go_on {
                    break;
                }
            }
        })
        .detach();
    }
}

/// What a pack read gives back across threads: its cells, its sheets and
/// the frames the player plays.
type LoadedPack = (BTreeMap<String, Cell>, BTreeMap<String, Sheet>, Pack);

/// A pack's manifest, cells and sheets, read from disk.
fn load_pack(
    write_root: &Path,
    bundled: &Path,
    persona_id: &str,
    pack_id: &str,
    cell_pixels: u32,
    svg: &SvgRenderer,
) -> Option<LoadedPack> {
    let (folder, root) = pet_pack::pack_folder(write_root, bundled, persona_id, pack_id)?;
    load_pack_at(&folder, &root, cell_pixels, svg)
}

/// The longest side a sheet of `size` keeps so its smallest cell still has
/// `cell_pixels`.
fn sheet_edge(size: (u32, u32), cells: &[Cell], sheet: &str, cell_pixels: u32) -> u32 {
    let longest = size.0.max(size.1);
    let smallest_cell = cells
        .iter()
        .filter(|cell| cell.sheet == sheet)
        .map(|cell| (cell.rect[2] as f64).max(cell.rect[3] as f64))
        .fold(f64::INFINITY, f64::min);
    if !smallest_cell.is_finite() || smallest_cell <= f64::from(cell_pixels) {
        return longest;
    }
    (f64::from(longest) * f64::from(cell_pixels) / smallest_cell).ceil() as u32
}

/// The pack in `folder`, every file inside `root`, its sheets decoded for
/// cells of `cell_pixels`.
fn load_pack_at(
    folder: &Path,
    root: &Path,
    cell_pixels: u32,
    svg: &SvgRenderer,
) -> Option<LoadedPack> {
    let manifest = read_pack_file(folder, root, pet_pack::MANIFEST_FILE)?;
    let preview = read_manifest(&manifest)?;
    let mut sheets = BTreeMap::new();
    for name in &preview.sheets {
        let bytes = read_pack_file(folder, root, name)?;
        let size = pictures::image_size(&bytes)?;
        let format = if name.ends_with(".png") {
            ImageFormat::Png
        } else {
            ImageFormat::Webp
        };
        let full = Image::from_bytes(format, bytes)
            .to_image_data(svg.clone())
            .ok()?;
        let edge = sheet_edge(size, &preview.cells, name, cell_pixels);
        sheets.insert(
            name.clone(),
            Sheet {
                picture: shrunk(full, edge),
                size,
            },
        );
    }
    let cells = preview
        .cells
        .into_iter()
        .map(|cell| (cell.frame.clone(), cell))
        .collect();
    Some((cells, sheets, preview.pack))
}

impl Render for PetPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::resolve(None, window, cx);
        let size = self.size;
        let frame = self
            .player
            .as_ref()
            .map(|player| player.frame().to_string());
        let mut stage = div()
            .id(SharedString::from(format!("avatar-preview-{}", self.label)))
            .relative()
            .size(px(size))
            .flex_none()
            .overflow_hidden()
            .rounded(px(radius::ROW))
            .border_1()
            .border_color(hsla(t.border))
            .bg(hsla(t.inset));
        if self.interactive {
            let ring = videorc_kit::chrome::focus_ring(t);
            stage = stage
                .role(Role::Button)
                .aria_label("Avatar preview")
                .aria_description("Activate to react. Press Escape to re-center.")
                .tab_index(0)
                .focus_visible(move |style| style.shadow(vec![ring]))
                .cursor_pointer()
                .on_click(cx.listener(|preview, _, _, cx| preview.click(cx)))
                .on_key_down(cx.listener(|preview, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        preview.recenter(cx);
                        cx.stop_propagation();
                    }
                }));
        }
        match (&self.art, frame) {
            (Some(Art::Still(pictures)), Some(frame)) => {
                let picture = pictures
                    .get(&frame)
                    .or_else(|| pictures.get("idle"))
                    .cloned();
                if let Some(picture) = picture {
                    stage = stage.child(
                        img(picture)
                            .size_full()
                            .p(px(6.))
                            .object_fit(ObjectFit::Contain),
                    );
                }
            }
            (Some(Art::Sheets { cells, sheets }), Some(frame)) => {
                if let Some(cell) = cells.get(&frame)
                    && let Some(sheet) = sheets.get(&cell.sheet)
                {
                    stage = stage.child(cell_picture(cell, sheet, size));
                }
            }
            _ if self.error.is_none() => {
                stage = stage.child(Skeleton::new("avatar-preview-loading").size_full());
            }
            _ => {}
        }
        stage
    }
}

/// One cell of a sheet, fitted into the stage: the sheet scaled so the
/// cell fills the square, moved so only the cell shows.
fn cell_picture(cell: &Cell, sheet: &Sheet, size: f32) -> impl IntoElement {
    let [x, y, w, h] = cell.rect.map(|value| value as f32);
    let scale = size / w.max(h);
    let (left, top) = ((size - w * scale) / 2.0, (size - h * scale) / 2.0);
    img(sheet.picture.clone())
        .absolute()
        .left(px(left - x * scale))
        .top(px(top - y * scale))
        .w(px(sheet.size.0 as f32 * scale))
        .h(px(sheet.size.1 as f32 * scale))
        .object_fit(ObjectFit::Fill)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use videorc_app_core::smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector};

    #[gpui::test]
    fn only_the_interactive_avatar_preview_has_a_button_and_tab_stop(cx: &mut TestAppContext) {
        cx.update(videorc_kit::init);
        for interactive in [false, true] {
            let (_, window) = cx.add_window_view(|_, _| {
                let mut preview = PetPreview::new(120., "keyboard-test");
                preview.set_interactive(interactive);
                preview
            });
            window.update(|window, _| window.activate_a11y_in_process());
            window.run_until_parked();
            window.update(|window, cx| window.focus_next(cx));
            window.run_until_parked();
            let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
            let tree = parse_gpui_tree(&dump).unwrap();
            let preview = UiSelector::label("Avatar preview").find(&tree);
            if interactive {
                let preview = preview.unwrap();
                assert_eq!(preview.role, "button");
                assert!(preview.focused);
            } else {
                assert!(preview.is_none());
            }
        }
    }

    #[gpui::test]
    fn the_bundled_pack_reads_at_the_size_it_is_drawn(cx: &mut TestAppContext) {
        let svg = cx.update(|cx| cx.svg_renderer());
        let load = |cell| {
            load_pack(
                Path::new("/nonexistent"),
                &bundled_root(),
                "p1",
                "bundled:buddy",
                cell,
                &svg,
            )
            .expect("the shipped pack loads")
        };
        let (cells, sheets, pack) = load(320);
        assert!(!pack.frames.is_empty());
        assert!(cells.contains_key(&pack.neutral));
        for sheet in sheets.values() {
            let kept = sheet.picture.size(0);
            assert_eq!(sheet.size, (3200, 5120), "the cells' own measure");
            assert_eq!((kept.width.0, kept.height.0), (1600, 2560));
        }
        // Test draws at 320 px: its cells need every pixel the file has.
        let (_, sheets, _) = load(640);
        for sheet in sheets.values() {
            assert_eq!(sheet.picture.size(0).width.0, 3200);
        }
    }

    /// Plan 280: a hidden preview lets go of its sheets after a while, not at
    /// once, and reads them again when it shows.
    #[gpui::test]
    async fn a_hidden_preview_drops_its_sheets_and_reads_them_again(cx: &mut TestAppContext) {
        cx.update(videorc_kit::init);
        let (preview, window) = cx.add_window_view(|_, _| PetPreview::new(16., "memory-test"));
        window.update(|_, cx| {
            preview.update(cx, |preview, cx| {
                preview.set_paused(true, cx);
                preview.show_pack(Path::new("/nonexistent"), "p1", "bundled:buddy", cx);
            })
        });
        let held = |window: &mut gpui::VisualTestContext| {
            window.run_until_parked();
            preview.read_with(window, |preview, _| preview.art.is_some())
        };
        assert!(held(window));
        let active = |window: &mut gpui::VisualTestContext, active| {
            window.update(|_, cx| {
                preview.update(cx, |preview, cx| preview.set_active(active, cx));
            })
        };

        // Back within the grace: the same sheets, and the old timer is stale.
        active(window, false);
        window.executor().advance_clock(HIDDEN_KEEP / 2);
        assert!(held(window));
        active(window, true);
        window.executor().advance_clock(HIDDEN_KEEP);
        assert!(held(window));

        // Test holds a pose; it is still held after the sheets come back.
        let frame = |window: &mut gpui::VisualTestContext| {
            preview.read_with(window, |preview, _| {
                preview
                    .player
                    .as_ref()
                    .map(|player| player.frame().to_string())
            })
        };
        let neutral = frame(window);
        let pose = preview.read_with(window, |preview, _| {
            let Some(Art::Sheets { cells, .. }) = &preview.art else {
                panic!("sheets are shown");
            };
            cells
                .keys()
                .find(|id| Some(id.as_str()) != neutral.as_deref())
                .cloned()
                .unwrap()
        });
        window.update(|_, cx| {
            preview.update(cx, |preview, cx| preview.set_pose(Some(&pose), false, cx));
        });
        let posed = frame(window);
        assert_ne!(posed, neutral);

        active(window, false);
        window
            .executor()
            .advance_clock(HIDDEN_KEEP + Duration::from_secs(1));
        assert!(!held(window), "hidden for good: the sheets went");
        active(window, true);
        assert!(held(window), "shown again: read again");
        assert_eq!(frame(window), posed, "in the pose it was left in");
    }

    /// Left before the read finished (a quick look at the page): what arrives
    /// while hidden goes after the same while.
    #[gpui::test]
    async fn sheets_read_while_hidden_go_too(cx: &mut TestAppContext) {
        cx.update(videorc_kit::init);
        let (preview, window) = cx.add_window_view(|_, _| PetPreview::new(16., "memory-test"));
        window.update(|_, cx| {
            preview.update(cx, |preview, cx| {
                preview.set_paused(true, cx);
                preview.show_pack(Path::new("/nonexistent"), "p1", "bundled:buddy", cx);
                preview.set_active(false, cx);
            })
        });
        let held = |window: &mut gpui::VisualTestContext| {
            window.run_until_parked();
            preview.read_with(window, |preview, _| preview.art.is_some())
        };
        assert!(held(window), "the read still lands");
        window
            .executor()
            .advance_clock(HIDDEN_KEEP + Duration::from_secs(1));
        assert!(!held(window));

        // Shown again and left before that read lands, as a fast tour does.
        window.update(|_, cx| {
            preview.update(cx, |preview, cx| {
                preview.set_active(true, cx);
                preview.set_active(false, cx);
            })
        });
        assert!(held(window));
        window
            .executor()
            .advance_clock(HIDDEN_KEEP + Duration::from_secs(1));
        assert!(!held(window));
    }
}
