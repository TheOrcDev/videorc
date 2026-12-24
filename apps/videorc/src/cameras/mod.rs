//! Several cameras (plan 279): one controller for what the backend says about
//! the ready cameras, drawn as the Cameras strip under the Preview
//! ([`strip`]) and as Sources' Ready cameras list ([`ready`]).
//!
//! The words and the rules are the core's (`videorc_app_core::cameras`). With
//! nothing to cut between (one ready camera without a close-up) the strip
//! draws nothing, so a Studio with one camera looks as it always did.

pub mod ready;
pub mod strip;
pub mod sync;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gpui::{App, AppContext, Context, Entity, Global, RenderImage};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc::UnboundedSender;
use videorc_app_core::cameras::sync::{
    CHECK_CHANGED_EVENT, CameraSyncCheckStatus, CameraSyncs, CheckNeeds,
};
use videorc_app_core::cameras::{
    CHANGED_EVENT, CameraCloseUp, CameraEntry, CamerasStatus, CloseUps, ReadyCamerasView,
    StripView, entries, is_newer, ready_ids_after,
};
use videorc_app_core::client::BackendEvent;
use videorc_app_core::desktop::global_shortcuts::{
    CAMERA_CUT_ACTIONS, GlobalShortcutsConfig, SETTINGS_FIELD, global_shortcut_entries,
};
use videorc_app_core::studio::cameras::StudioLayoutsView;
use videorc_app_core::{BackendClient, Studio, StudioSnapshot};
use videorc_protocol::Device;

use crate::screens::chat_media::release_render_image;

type AppStudio = Studio<BackendClient>;

/// The events this control listens to; `main.rs`'s include list takes them.
pub const EVENTS: [&str; 2] = [CHANGED_EVENT, CHECK_CHANGED_EVENT];

/// What the controller hears.
enum News {
    /// The backend's status; none once it is gone.
    Status(Option<CamerasStatus>),
    Devices(Vec<Device>),
    Keys(HashMap<usize, String>),
    CloseUps(CloseUps),
    /// Each camera's saved time and trim.
    Syncs(CameraSyncs),
    /// What the Sync check needs, and how it goes.
    SyncNeeds(CheckNeeds),
    SyncCheck(CameraSyncCheckStatus),
    /// The layouts beside the cameras, for the scene on stream.
    Layouts(StudioLayoutsView),
    /// A camera-cut key, by its place on the strip.
    Cut(usize),
}

/// The keys' presses, from the core's runtime to GPUI's.
static CUTS: std::sync::OnceLock<UnboundedSender<News>> = std::sync::OnceLock::new();

/// A camera-cut key was pressed.
pub fn request_cut(position: usize) {
    if let Some(cuts) = CUTS.get() {
        let _ = cuts.send(News::Cut(position));
    }
}

pub struct CamerasController {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    status: Option<CamerasStatus>,
    devices: Vec<Device>,
    close_ups: CloseUps,
    entries: Vec<CameraEntry>,
    syncs: CameraSyncs,
    sync_needs: CheckNeeds,
    /// The last thing the backend said about a Sync check.
    sync_check: Option<CameraSyncCheckStatus>,
    /// Each camera's newest small picture, and its close-up's, by
    /// [`picture_key`] ([`strip`] asks for them while they are on screen).
    pictures: HashMap<String, Arc<RenderImage>>,
    /// The cut keys, by the camera's place on the strip (from 1).
    keys: HashMap<usize, String>,
    layouts: StudioLayoutsView,
}

impl CamerasController {
    /// Without a status nothing is drawn: a backend that is away, or one that
    /// knows no ready cameras.
    fn hear(&mut self, news: News, cx: &mut Context<Self>) {
        match news {
            News::Status(None) => {
                self.status = None;
                self.sync_check = None;
            }
            News::Status(Some(next)) => {
                if !is_newer(self.status.as_ref(), &next) {
                    return;
                }
                let before = self.status.replace(next.clone());
                let studio = self.studio.clone();
                self.runtime
                    .spawn(async move { studio.cameras_changed(before.as_ref(), &next).await });
            }
            News::Devices(devices) => self.devices = devices,
            News::Keys(keys) => self.keys = keys,
            News::Layouts(layouts) => self.layouts = layouts,
            News::CloseUps(close_ups) => {
                self.close_ups = close_ups;
                self.show(cx);
                return self.frame_pictures(cx);
            }
            News::Syncs(syncs) => self.syncs = syncs,
            News::SyncNeeds(needs) => self.sync_needs = needs,
            News::SyncCheck(status) => self.sync_check = Some(status),
            News::Cut(position) => return self.cut_at(position),
        }
        self.show(cx);
    }

    /// The close-ups' pictures cut again from the whole ones: a new framing
    /// shows at once, also while the camera sends no new picture.
    fn frame_pictures(&mut self, cx: &mut Context<Self>) {
        let close: Vec<_> = self
            .entries
            .iter()
            .filter_map(|camera| {
                let still = self.pictures.get(&camera.id)?;
                let close = camera
                    .close_up
                    .and_then(|close_up| strip::close_picture(still, &close_up));
                Some((picture_key(&camera.id, true), close))
            })
            .collect();
        for (key, picture) in close {
            self.keep_picture(key, picture, cx);
        }
    }

    /// Puts a picture in the place of the one before it, or takes that away.
    fn keep_picture(&mut self, key: String, picture: Option<Arc<RenderImage>>, cx: &mut App) {
        let before = match picture {
            Some(picture) => self.pictures.insert(key, picture),
            None => self.pictures.remove(&key),
        };
        if let Some(before) = before {
            release_render_image(before, cx);
        }
    }

    /// The cameras again, for the surfaces and for what reads them without a
    /// GPUI context.
    fn show(&mut self, cx: &mut Context<Self>) {
        self.entries = self
            .status
            .as_ref()
            .map(|status| entries(status, &self.devices))
            .unwrap_or_default();
        self.close_ups.put_on(&mut self.entries, &self.devices);
        *shared() = Shared {
            cuts: self.palette_cuts(),
            sync_check: sync::palette_check(self),
            background_limits: self
                .entries
                .iter()
                .filter_map(|camera| Some((camera.id.clone(), camera.background_limit?)))
                .collect(),
        };
        cx.notify();
    }

    fn cut_at(&self, position: usize) {
        let strip = self.strip();
        if let Some(camera) = strip.cameras.get(position.wrapping_sub(1)) {
            self.cut(&camera.id, camera.close_up.is_some());
        }
    }

    /// Asks for the cut to a camera, whole or in its close-up; the status that
    /// follows moves the plate. Pressing the one on stream does nothing.
    pub fn cut(&self, id: &str, close_up: bool) {
        let Some(camera) = self.entries.iter().find(|camera| camera.id == id) else {
            return;
        };
        if camera.main && camera.on_stream && camera.in_close_up == close_up {
            return;
        }
        let (studio, camera, all) = (self.studio.clone(), camera.clone(), self.entries.clone());
        self.runtime
            .spawn(async move { studio.press_camera_cut(&camera, close_up, &all).await });
    }

    /// Adds, changes or (`None`) removes a camera's close-up.
    pub fn set_close_up(&self, id: &str, close_up: Option<CameraCloseUp>) {
        let Some(camera) = self.entries.iter().find(|camera| camera.id == id).cloned() else {
            return;
        };
        let studio = self.studio.clone();
        self.runtime
            .spawn(async move { studio.set_close_up(&camera, close_up).await });
    }

    /// Keeps a camera ready or lets it close. Asking again for one that
    /// failed is another try.
    pub fn set_ready(&self, id: &str, ready: bool) {
        let ids = ready_ids_after(&self.entries, id, ready);
        let studio = self.studio.clone();
        self.runtime
            .spawn(async move { studio.choose_ready_cameras(&ids).await });
    }

    /// The scene's own layout (none), or one with two cameras.
    fn choose_layout(&self, two_cameras: Option<String>) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            match two_cameras {
                Some(preset) => studio.show_two_cameras(&preset).await,
                None => studio.leave_two_cameras().await,
            }
        });
    }

    pub fn strip(&self) -> StripView {
        StripView::of(&self.entries)
    }

    fn palette_cuts(&self) -> Vec<PaletteCut> {
        let cameras = self.strip().cameras.into_iter();
        cameras
            .filter(|camera| camera.can_cut)
            .map(|camera| PaletteCut {
                key: self.key(camera.position).map(ToString::to_string),
                close_up: camera.close_up.is_some(),
                id: camera.id,
                name: camera.name,
            })
            .collect()
    }

    pub fn ready(&self) -> ReadyCamerasView {
        ReadyCamerasView::of(&self.entries)
    }

    pub fn key(&self, position: usize) -> Option<&str> {
        self.keys.get(&position).map(String::as_str)
    }
}

/// Where a camera's small picture is kept; its close-up has one of its own.
fn picture_key(id: &str, close_up: bool) -> String {
    if close_up {
        format!("{id} close-up")
    } else {
        id.to_string()
    }
}

/// One camera, or its close-up, ⌘K can cut to now.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteCut {
    pub id: String,
    pub close_up: bool,
    pub name: String,
    pub key: Option<String>,
}

/// What is read without a GPUI context (⌘K builds its rows so).
#[derive(Default)]
struct Shared {
    cuts: Vec<PaletteCut>,
    /// [`palette_sync_check`].
    sync_check: Option<bool>,
    /// The cameras that can't be given a background effect now, by id, and
    /// how many cameras can have one.
    background_limits: BTreeMap<String, u32>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    cuts: Vec::new(),
    sync_check: None,
    background_limits: BTreeMap::new(),
});

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn palette_cuts() -> Vec<PaletteCut> {
    shared().cuts.clone()
}

/// Whether the Sync check can run now; none with nothing to line up.
pub fn palette_sync_check() -> Option<bool> {
    shared().sync_check
}

/// How many cameras can have a background effect, while this one can't be
/// given one.
pub fn background_limit(camera_id: Option<&str>) -> Option<u32> {
    shared().background_limits.get(camera_id?).copied()
}

/// Runs `changed` when [`background_limit`] may answer something else. The
/// status itself comes about once a second while cameras run.
pub fn on_background_limits<T: 'static>(
    cx: &mut Context<T>,
    mut changed: impl FnMut(&mut T, &mut Context<T>) + 'static,
) {
    let Some(controller) = controller(cx) else {
        return;
    };
    let mut known = shared().background_limits.clone();
    cx.observe(&controller, move |this, _, cx| {
        let now = shared().background_limits.clone();
        if now != known {
            known = now;
            changed(this, cx);
        }
    })
    .detach();
}

struct CamerasGlobal {
    controller: Entity<CamerasController>,
    strip: Entity<strip::Strip>,
    sync: Entity<sync::SyncPanel>,
}

impl Global for CamerasGlobal {}

pub fn install(studio: Arc<AppStudio>, runtime: &tokio::runtime::Handle, cx: &mut App) {
    let controller = cx.new(|_| CamerasController {
        studio: studio.clone(),
        runtime: runtime.clone(),
        status: None,
        devices: Vec::new(),
        close_ups: CloseUps::default(),
        entries: Vec::new(),
        syncs: CameraSyncs::default(),
        sync_needs: CheckNeeds::default(),
        sync_check: None,
        pictures: HashMap::new(),
        keys: HashMap::new(),
        layouts: StudioLayoutsView::default(),
    });
    let strip = cx.new(|cx| strip::Strip::new(controller.clone(), cx));
    let sync = cx.new(|cx| sync::SyncPanel::new(controller.clone(), cx));
    cx.set_global(CamerasGlobal {
        controller: controller.clone(),
        strip,
        sync,
    });

    let (news, mut heard) = tokio::sync::mpsc::unbounded_channel();
    let _ = CUTS.set(news.clone());
    runtime.spawn(follow_backend(studio.clone(), news.clone()));
    runtime.spawn(follow_studio(studio, news));
    let controller = controller.downgrade();
    cx.spawn(async move |cx| {
        while let Some(news) = heard.recv().await {
            if controller
                .update(cx, |this, cx| this.hear(news, cx))
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

/// The status as it changes, and asked for whenever the backend is new or
/// events were lost.
async fn follow_backend(studio: Arc<AppStudio>, news: UnboundedSender<News>) {
    let mut events = studio.backend().subscribe();
    let mut ask = true;
    loop {
        if std::mem::take(&mut ask) {
            if let Ok(status) = studio.cameras_status().await {
                let _ = news.send(News::Status(Some(status)));
            }
            if let Ok(status) = studio.sync_check().await {
                let _ = news.send(News::SyncCheck(status));
            }
        }
        match events.recv().await {
            Ok(BackendEvent::Untyped { event, payload }) if event == CHANGED_EVENT => {
                if let Ok(status) = serde_json::from_value(payload) {
                    let status = studio.status_with_own_ids(status);
                    let _ = news.send(News::Status(Some(status)));
                }
            }
            Ok(BackendEvent::Untyped { event, payload }) if event == CHECK_CHANGED_EVENT => {
                if let Ok(status) = serde_json::from_value(payload) {
                    let status = studio.check_with_own_ids(status);
                    let _ = news.send(News::SyncCheck(status));
                }
            }
            // The next backend counts its revisions from the start.
            Ok(BackendEvent::ConnectionClosed { .. }) => {
                let _ = news.send(News::Status(None));
            }
            Ok(
                BackendEvent::Ready(_)
                | BackendEvent::EventsLagged(_)
                | BackendEvent::ClientLagged { .. },
            )
            | Err(RecvError::Lagged(_)) => ask = true,
            Ok(_) => {}
            Err(RecvError::Closed) => return,
        }
    }
}

/// The cut keys someone set, by the camera's place.
fn cut_keys(snapshot: &StudioSnapshot) -> HashMap<usize, String> {
    let config: GlobalShortcutsConfig = snapshot
        .settings
        .studio
        .get(SETTINGS_FIELD)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default();
    global_shortcut_entries(&config, None)
        .into_iter()
        .filter_map(|(action, key)| {
            let index = CAMERA_CUT_ACTIONS.iter().position(|cut| *cut == action)?;
            let key = key.filter(|key| !key.trim().is_empty())?;
            Some((index + 1, key))
        })
        .collect()
}

/// What the Studio holds of the cameras, each when it changes.
async fn follow_studio(studio: Arc<AppStudio>, news: UnboundedSender<News>) {
    let mut snapshots = studio.watch();
    let mut cloud = studio.cloud();
    let (mut last_syncs, mut last_needs) = (CameraSyncs::default(), CheckNeeds::default());
    let (mut last_devices, mut last_keys) = (Vec::new(), HashMap::new());
    let mut last_close_ups = CloseUps::default();
    let mut last_layouts = StudioLayoutsView::default();
    loop {
        let (devices, keys, close_ups, syncs) = {
            let snapshot = snapshots.borrow_and_update();
            let cameras: Vec<Device> = snapshot
                .sources
                .devices
                .devices
                .iter()
                .filter(|device| device.kind == videorc_protocol::DeviceKind::Camera)
                .cloned()
                .collect();
            let settings = &snapshot.settings;
            let close_ups = CloseUps::of(&settings.studio, &settings.capture_doc["sources"]);
            let syncs = CameraSyncs::of(&settings.studio);
            (cameras, cut_keys(&snapshot), close_ups, syncs)
        };
        if devices != last_devices {
            last_devices.clone_from(&devices);
            let _ = news.send(News::Devices(devices));
        }
        if keys != last_keys {
            last_keys.clone_from(&keys);
            let _ = news.send(News::Keys(keys));
        }
        if close_ups != last_close_ups {
            last_close_ups.clone_from(&close_ups);
            let _ = news.send(News::CloseUps(close_ups));
        }
        if syncs != last_syncs {
            last_syncs.clone_from(&syncs);
            let _ = news.send(News::Syncs(syncs));
        }
        let layouts = studio.studio_layouts();
        if layouts != last_layouts {
            last_layouts.clone_from(&layouts);
            let _ = news.send(News::Layouts(layouts));
        }
        let needs = studio.sync_check_needs();
        if needs != last_needs {
            last_needs.clone_from(&needs);
            let _ = news.send(News::SyncNeeds(needs));
        }
        // A room opens and closes in the cloud's status.
        let changed = tokio::select! {
            changed = snapshots.changed() => changed,
            changed = cloud.changed() => changed,
        };
        if changed.is_err() {
            return;
        }
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn controller(cx: &App) -> Option<Entity<CamerasController>> {
    cx.try_global::<CamerasGlobal>()
        .map(|global| global.controller.clone())
}

/// The strip under the Preview; none with nothing to cut between.
pub fn studio_strip(cx: &App) -> Option<Entity<strip::Strip>> {
    let global = cx.try_global::<CamerasGlobal>()?;
    global
        .controller
        .read(cx)
        .strip()
        .shown()
        .then(|| global.strip.clone())
}

/// The ready cameras and their names, in the strip's order; empty with fewer
/// than two.
pub fn ready_names(cx: &App) -> Vec<(String, String)> {
    let Some(controller) = controller(cx) else {
        return Vec::new();
    };
    let strip = controller.read(cx).strip();
    if !strip.has_two_cameras() {
        return Vec::new();
    }
    let cameras = strip.cameras.into_iter();
    cameras
        .filter(|camera| camera.close_up.is_none())
        .map(|camera| (camera.id, camera.name))
        .collect()
}

#[cfg(debug_assertions)]
mod seed {
    use super::*;
    use serde::Deserialize;
    use serde_json::{Map, Value};

    /// `cameras-parity-seed`: a status, more connected cameras, pictures by
    /// camera id (files), keys by place, close-ups by camera id and Camera
    /// sync, for pictures of every state.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    #[derive(Default)]
    struct Seed {
        status: CamerasStatus,
        devices: Vec<Device>,
        pictures: HashMap<String, String>,
        keys: HashMap<usize, String>,
        close_ups: std::collections::BTreeMap<String, CameraCloseUp>,
        in_close_up: bool,
        /// Camera sync: the times as they are saved, what the check needs,
        /// how it goes, and the row opened to Fine-tune.
        syncs: Value,
        sync_needs: Option<CheckNeeds>,
        sync_check: Option<CameraSyncCheckStatus>,
        fine_tune: Option<String>,
    }

    /// GPUI draws BGRA.
    fn picture(path: &str) -> Result<Arc<RenderImage>, String> {
        let mut pixels = image::open(path)
            .map_err(|error| format!("{path}: {error}"))?
            .into_rgba8();
        for pixel in pixels.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        Ok(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
    }

    impl CamerasController {
        fn seed(&mut self, seed: Seed, cx: &mut Context<Self>) -> Result<(), String> {
            self.status = Some(seed.status);
            self.devices = seed.devices;
            self.pictures = seed
                .pictures
                .into_iter()
                .map(|(id, path)| Ok((id, picture(&path)?)))
                .collect::<Result<_, String>>()?;
            self.keys = seed.keys;
            self.close_ups = CloseUps {
                saved: seed.close_ups,
                chosen: seed.in_close_up,
                ..self.close_ups.clone()
            };
            self.syncs = CameraSyncs::read(Some(&seed.syncs));
            if let Some(needs) = seed.sync_needs {
                self.sync_needs = needs;
            }
            self.show(cx);
            self.frame_pictures(cx);
            Ok(())
        }
    }

    pub fn smoke_seed(params: &Map<String, Value>, cx: &mut App) -> Result<Value, String> {
        let seed: Seed = serde_json::from_value(Value::Object(params.clone()))
            .map_err(|error| format!("cameras-parity-seed: {error}"))?;
        let controller = controller(cx).ok_or("The cameras are not installed.")?;
        let (check, fine_tune) = (seed.sync_check.clone(), seed.fine_tune.clone());
        controller.update(cx, |this, cx| this.seed(seed, cx))?;
        let sync = cx.global::<CamerasGlobal>().sync.clone();
        sync.update(cx, |sync, cx| sync.seed(check, fine_tune, cx));
        Ok(serde_json::json!({ "ok": true }))
    }
}

#[cfg(debug_assertions)]
pub use seed::smoke_seed;
