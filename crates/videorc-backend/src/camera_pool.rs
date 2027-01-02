//! Plan 279: the pool every local camera and the SRT Camera live in.
//!
//! A pool entry is one [`PreviewCameraSlot`]: a camera with its own status,
//! recovery, effect stage, transition gate and frame store.
//!
//! - The **main** entry is the camera the scenes show. Every start, stop and
//!   recovery the app asks for works on it, as when it was the only one.
//! - The entries **beside** it are open and off air: the cameras of the ready
//!   list (`cameras.ready.set`), and one that just left the scene.
//!
//! A start, a stop or a recovery finds its entry once and keeps it to the
//! end, so work that began on one camera can never finish on another. Which
//! entry is the main one changes only under this module's lock, while the
//! caller holds the entry it moves; nothing here waits for an entry while
//! holding it.
//!
//! A camera can have two ids: plugging in its twin lists it under a new one
//! while the old one stays its alternate (plan 279 M1). An entry keeps the id
//! it was opened with, and every question about a camera takes either, so one
//! device is never opened twice.
//!
//! The **keeper** is one task that runs while the ready list is in use. It
//! opens what the list names, reopens what failed (never the camera on air,
//! which capture recovery owns), closes what nobody needs, and publishes
//! `cameras.status.changed`.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, Notify, OwnedMutexGuard, TryLockError};

use crate::camera_topology::UsbBucketKey;
use crate::compositor::CamerasInUse;
use crate::frame_store::PlainPicture;
use crate::live_source_switch::PickedCamera;
#[cfg(any(target_os = "macos", test))]
use crate::preview_camera::pause_ready_camera_usb_full;
use crate::preview_camera::{
    CameraEntryView, PreviewCameraFrameSource, PreviewCameraRuntime, PreviewCameraSlot,
    PreviewCameraStartKey, apply_ready_camera_background, camera_entry_view, camera_slot_is_busy,
    close_ready_camera, frame_source_locked, initial_preview_camera_state, start_ready_camera,
};
use crate::protocol::{
    CameraBackground, CameraBackgroundMode, LayoutSettings, PreviewCameraStartParams,
    PreviewCameraState, SourceSelection, VideoSettings, default_layout_settings,
};
use crate::source_registry::{SourceConsumerReason, SourceKey};
use crate::state::AppState;
use videorc_protocol::cameras::{
    CAMERAS_DUPLICATE_CODE, CAMERAS_TOO_MANY_CODE, CameraCutRefusal, CamerasReadySetParams,
    CamerasStatus, MAX_READY_LOCAL_CAMERAS, PoolCameraMode, PoolCameraReason, PoolCameraState,
    PoolCameraStatus, ReadyCamera, other_camera_source_id,
};

const KEEPER_TICK: Duration = Duration::from_secs(1);
/// A camera that left the scene may still be the one the scene commit in
/// flight shows, so it is closed only after this long off air.
const LEFT_SCENE_GRACE: Duration = Duration::from_secs(1);
/// A camera whose newest frame is older than this has stopped delivering.
const STALLED_AFTER: Duration = Duration::from_secs(2);
/// A camera that never came back by itself is opened again after this long.
const REOPEN_STALLED_AFTER: Duration = Duration::from_secs(10);
const REOPEN_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// A start that ran this long is a good one: the backoff starts over.
const SETTLED_AFTER: Duration = Duration::from_secs(10);
/// Cameras that can have a background effect at a time (plan 279 D4), counted
/// over the open ones, on air or not: each is one more person to cut out of
/// every frame. Only macOS runs effects so far. Elsewhere a camera with one
/// shows its cover, which costs nothing, so there is nothing to limit; what
/// brings effects there sets the limit.
const MAX_BACKGROUND_EFFECTS: usize = if cfg!(target_os = "macos") {
    2
} else {
    usize::MAX
};
/// Rates within this of the last published one are not a change.
const FPS_HYSTERESIS: u32 = 1;
/// Plan 279 M4 (macOS): how long a newly-started shared-USB session may stay
/// live with zero frames before stepping down one rung (never after frame 1).
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
const MACOS_USB_WARMUP_TIMEOUT: Duration = Duration::from_secs(4);

#[path = "camera_clock.rs"]
pub(crate) mod clock;
#[path = "camera_room.rs"]
pub(crate) mod room;

/// When the keeper may open a camera again. It goes with the entry, on air or
/// off.
#[derive(Debug, Default)]
struct Reopen {
    retry_at: Option<Instant>,
    failures: u32,
    /// A task is opening it; the entry itself does not say so yet.
    opening: bool,
    /// Plan 279 M4: a background task is stopping this entry and marking it
    /// `UsbFull`, so a stuck `stopRunning()` never stalls the keeper pass
    /// (G13dw M4b blocker A), or a start of the main camera is ([`room`]).
    pausing: bool,
    /// It gave way for nothing and comes back.
    returns: room::Return,
}

#[derive(Debug)]
struct BesideCamera {
    slot: PreviewCameraSlot,
    left_scene_at: Instant,
    /// A scene showed it at the last look ([`room`]).
    on_air: bool,
    reopen: Reopen,
}

impl BesideCamera {
    fn new(slot: PreviewCameraSlot, reopen: Reopen) -> Self {
        Self {
            slot,
            left_scene_at: Instant::now(),
            on_air: false,
            reopen,
        }
    }
}

/// A camera's own background and mirror, as the app last said them: in the
/// ready list, in a layout it made for this camera, or with a live pick. The
/// setting belongs to the camera, so every start, restart, reconnect, cut and
/// commit reads it here and none of them writes it: their layout may be an
/// older one, or the one of the camera that was there before.
#[derive(Debug, Clone)]
pub(crate) struct CameraLook {
    /// The id the background was given under. An app looks its settings up by
    /// id and leaves the field out both for Off and for an id it does not know,
    /// so "no background" counts only under this id ([`PoolState::background`]).
    named: String,
    pub(crate) background: Option<CameraBackground>,
    pub(crate) mirror: bool,
    /// What the last guard asks for every frame of this camera.
    pub(crate) plain: PlainPicture,
}

#[derive(Debug)]
struct PoolState {
    main: PreviewCameraSlot,
    /// The camera the main entry was last asked to run.
    main_key: Option<SourceKey>,
    main_reopen: Reopen,
    beside: BTreeMap<SourceKey, BesideCamera>,
    ready: Vec<SourceKey>,
    looks: BTreeMap<String, CameraLook>,
    clock: clock::PoolClock,
    /// What cameras are opened for: the last start of the main camera, or the
    /// ready list's own value before there was one.
    canvas: Option<(VideoSettings, String)>,
    /// Asked for once per camera; empty until the device list answered.
    names: BTreeMap<String, String>,
    /// The streamer has the camera off: no ready camera is open.
    camera_off: bool,
    /// iPhones, by the device list's word.
    iphones: BTreeSet<String>,
    keeper_running: bool,
    /// The cameras scenes show beside their main one, each as read when the
    /// newest such scene was put together ([`CameraPool::scene_handle`]).
    scene_handles: Vec<PreviewCameraFrameSource>,
    /// USB ports kept free for a camera going on air ([`room`]).
    held_ports: Vec<UsbBucketKey>,
    /// Cameras that did not start with the ready ones closed either, until no
    /// scene shows them.
    no_room_helped: BTreeSet<String>,
    /// [`MAX_BACKGROUND_EFFECTS`]; a test sets its own.
    max_effects: usize,
    #[cfg(test)]
    aliases: Vec<(String, String)>,
    #[cfg(debug_assertions)]
    forced: BTreeMap<String, (PoolCameraState, Option<PoolCameraReason>)>,
}

impl PoolState {
    /// Whether two ids name one physical camera.
    fn same_camera(&self, one: &str, other: &str) -> bool {
        if one == other {
            return true;
        }
        #[cfg(test)]
        if self
            .aliases
            .iter()
            .any(|(a, b)| (a == one && b == other) || (a == other && b == one))
        {
            return true;
        }
        crate::camera_capture::camera_alternate_id_for(one).as_deref() == Some(other)
    }

    fn is_ready(&self, key: &SourceKey) -> bool {
        self.ready
            .iter()
            .any(|ready| self.same_camera(&ready.id, &key.id))
    }

    fn main_is(&self, key: &SourceKey) -> bool {
        self.main_key
            .as_ref()
            .is_some_and(|main| self.same_camera(&main.id, &key.id))
    }

    /// The key a camera beside the main one is held under, by either id.
    fn beside_key(&self, camera_id: &str) -> Option<&SourceKey> {
        self.beside
            .keys()
            .find(|key| key.id == camera_id)
            .or_else(|| {
                self.beside
                    .keys()
                    .find(|key| self.same_camera(&key.id, camera_id))
            })
    }

    fn beside(&self, camera_id: &str) -> Option<&BesideCamera> {
        self.beside.get(self.beside_key(camera_id)?)
    }

    /// `None` when the pool no longer holds the entry.
    fn reopen_of(&mut self, camera: &PreviewCameraSlot) -> Option<&mut Reopen> {
        if Arc::ptr_eq(&self.main, camera) {
            return Some(&mut self.main_reopen);
        }
        self.beside
            .values_mut()
            .find(|beside| Arc::ptr_eq(&beside.slot, camera))
            .map(|beside| &mut beside.reopen)
    }

    /// The id a camera's look is kept under, by either id: an effect must
    /// never be lost to a new name.
    fn look_id(&self, camera_id: &str) -> String {
        self.looks
            .keys()
            .find(|known| self.same_camera(known, camera_id))
            .cloned()
            .unwrap_or_else(|| camera_id.to_string())
    }

    /// The background `camera_id` gets when a layout or the ready list asks for
    /// `asked`. A camera whose id changed (a twin was plugged in, plan 279 M1)
    /// keeps the effect it had until one is given, or Off is said out loud,
    /// under the new id: the plain picture is never shown because a setting was
    /// not found.
    fn background(
        &self,
        camera_id: &str,
        asked: Option<&CameraBackground>,
    ) -> Option<CameraBackground> {
        if asked.is_some() {
            return asked.cloned();
        }
        let look = self.looks.get(&self.look_id(camera_id))?;
        (look.named != camera_id)
            .then(|| look.background.clone())
            .flatten()
            .filter(|background| background.mode != CameraBackgroundMode::Off)
    }

    /// Where no effect runs the last guard has nothing to check: a saved one,
    /// from a Mac's settings file, is the stage's to answer, as ever.
    fn effects_run_here(&self) -> bool {
        self.max_effects != usize::MAX
    }

    fn note_look(&mut self, camera_id: &str, asked: Option<&CameraBackground>, mirror: bool) {
        let look_id = self.look_id(camera_id);
        let background = self.background(camera_id, asked);
        let kept = asked.is_none() && background.is_some();
        let known = self.looks.get(&look_id);
        let named = match known {
            Some(look) if kept => look.named.clone(),
            _ => camera_id.to_string(),
        };
        // The sessions of this camera watch this very flag.
        let plain = known.map(|look| look.plain.clone()).unwrap_or_default();
        plain.set_hidden(self.effects_run_here() && is_effect(background.as_ref()));
        self.looks.insert(
            look_id,
            CameraLook {
                named,
                background,
                mirror,
                plain,
            },
        );
    }

    /// `camera_id`'s look. `layout`'s only when nothing is known of the camera.
    fn look_or(&mut self, camera_id: &str, layout: &LayoutSettings) -> &CameraLook {
        if !self.looks.contains_key(&self.look_id(camera_id)) {
            self.note_look(
                camera_id,
                layout.camera_background.as_ref(),
                layout.camera_mirror,
            );
        }
        &self.looks[&self.look_id(camera_id)]
    }

    fn layout_for(&self, camera_id: &str) -> LayoutSettings {
        let mut layout = default_layout_settings();
        if let Some(look) = self.looks.get(&self.look_id(camera_id)) {
            layout.camera_background = look.background.clone();
            layout.camera_mirror = look.mirror;
        }
        layout
    }

    /// Whether the camera's own background is an effect.
    fn wants_effect(&self, camera_id: &str) -> bool {
        self.looks
            .get(&self.look_id(camera_id))
            .is_some_and(|look| is_effect(look.background.as_ref()))
    }
}

/// Off is none, and a green or blue screen is keyed by the compositor.
fn is_effect(background: Option<&CameraBackground>) -> bool {
    background.is_some_and(|background| {
        !matches!(
            background.mode,
            CameraBackgroundMode::Off | CameraBackgroundMode::Green | CameraBackgroundMode::Blue
        )
    })
}

#[derive(Debug, Clone)]
pub struct CameraPool {
    state: Arc<StdMutex<PoolState>>,
    changed: Arc<Notify>,
    published: Arc<StdMutex<CamerasStatus>>,
    /// One look at a time, from asking who is on air to publishing it: an
    /// older look never replaces a newer one.
    publishing: Arc<Mutex<()>>,
    /// One keeper pass at a time: `cameras.ready.set` runs one itself.
    pass: Arc<Mutex<()>>,
    #[cfg(test)]
    installs: Arc<TestInstalls>,
}

/// Holds an opened camera just before it becomes the running one.
#[cfg(test)]
#[derive(Debug, Default)]
struct TestInstalls {
    gate: Arc<Mutex<()>>,
    waiting: std::sync::atomic::AtomicUsize,
}

fn new_entry() -> PreviewCameraSlot {
    Arc::new(Mutex::new(initial_preview_camera_state()))
}

impl Default for CameraPool {
    fn default() -> Self {
        Self {
            state: Arc::new(StdMutex::new(PoolState {
                main: new_entry(),
                main_key: None,
                main_reopen: Reopen::default(),
                beside: BTreeMap::new(),
                ready: Vec::new(),
                looks: BTreeMap::new(),
                clock: clock::PoolClock::default(),
                canvas: None,
                names: BTreeMap::new(),
                camera_off: false,
                iphones: BTreeSet::new(),
                keeper_running: false,
                scene_handles: Vec::new(),
                held_ports: Vec::new(),
                no_room_helped: BTreeSet::new(),
                max_effects: MAX_BACKGROUND_EFFECTS,
                #[cfg(test)]
                aliases: Vec::new(),
                #[cfg(debug_assertions)]
                forced: BTreeMap::new(),
            })),
            changed: Arc::new(Notify::new()),
            published: Arc::new(StdMutex::new(CamerasStatus::default())),
            publishing: Arc::new(Mutex::new(())),
            pass: Arc::new(Mutex::new(())),
            #[cfg(test)]
            installs: Arc::default(),
        }
    }
}

impl CameraPool {
    fn lock(&self) -> MutexGuard<'_, PoolState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The entry of the camera the scenes show.
    pub fn main(&self) -> PreviewCameraSlot {
        Arc::clone(&self.lock().main)
    }

    pub fn is_main(&self, camera: &PreviewCameraSlot) -> bool {
        Arc::ptr_eq(&self.lock().main, camera)
    }

    /// Every entry, the main one first.
    pub fn entries(&self) -> Vec<PreviewCameraSlot> {
        let pool = self.lock();
        std::iter::once(&pool.main)
            .chain(pool.beside.values().map(|beside| &beside.slot))
            .map(Arc::clone)
            .collect()
    }

    /// Plan 279 M4: peer camera ids from all pool entries (main, beside, and
    /// ready list), excluding `exclude_slot` (`G2a7l` point #2: includes a
    /// camera that just left a scene and is still open during grace).
    pub(crate) fn bandwidth_peer_ids(&self, exclude_slot: &PreviewCameraSlot) -> Vec<String> {
        let pool = self.lock();
        let mut ids = Vec::new();
        let mut push_unique = |id: &str| {
            if !ids
                .iter()
                .any(|existing: &String| pool.same_camera(existing, id))
            {
                ids.push(id.to_string());
            }
        };
        if !Arc::ptr_eq(&pool.main, exclude_slot)
            && let Some(key) = pool.main_key.as_ref()
        {
            push_unique(&key.id);
        }
        for (key, beside) in &pool.beside {
            if !Arc::ptr_eq(&beside.slot, exclude_slot) {
                push_unique(&key.id);
            }
        }
        for key in &pool.ready {
            let is_excluded_main = pool.main_is(key) && Arc::ptr_eq(&pool.main, exclude_slot);
            let is_excluded_beside = pool
                .beside(&key.id)
                .is_some_and(|beside| Arc::ptr_eq(&beside.slot, exclude_slot));
            if !is_excluded_main && !is_excluded_beside {
                push_unique(&key.id);
            }
        }
        ids
    }

    /// Whether `camera` is still the entry of `key`.
    pub fn holds(&self, key: &SourceKey, camera: &PreviewCameraSlot) -> bool {
        let pool = self.lock();
        match pool.beside(&key.id) {
            Some(beside) => Arc::ptr_eq(&beside.slot, camera),
            None => pool.main_is(key) && Arc::ptr_eq(&pool.main, camera),
        }
    }

    /// The entry of the camera a scene names: the one beside the main camera
    /// when it is open there, else the main one.
    pub fn entry_showing(&self, camera_id: Option<&str>) -> PreviewCameraSlot {
        let pool = self.lock();
        let beside = camera_id
            .filter(|_| !pool.beside.is_empty())
            .and_then(|camera_id| pool.beside(camera_id));
        Arc::clone(beside.map_or(&pool.main, |beside| &beside.slot))
    }

    /// Whether two ids name one physical camera.
    pub fn same_camera(&self, one: &str, other: &str) -> bool {
        one == other || self.lock().same_camera(one, other)
    }

    /// The entry a start of `key` runs on: its own when it is open, the main
    /// one when nothing has to be kept there, or a new one, so a start never
    /// takes the device from a camera in the ready list. A new one is held
    /// beside the main one at once: a second start of the camera, or the ready
    /// list, finds it instead of opening the device again. The main camera
    /// stays the main one until [`Self::make_main`]; an entry whose start came
    /// to nothing is dropped by the keeper.
    fn entry_for_start(&self, key: &SourceKey) -> PreviewCameraSlot {
        let mut pool = self.lock();
        if let Some(beside) = pool.beside(&key.id) {
            return Arc::clone(&beside.slot);
        }
        match pool.main_key.as_ref() {
            Some(main_key) if !pool.main_is(key) && pool.is_ready(main_key) => {
                let entry = new_entry();
                pool.beside.insert(
                    key.clone(),
                    BesideCamera::new(Arc::clone(&entry), Reopen::default()),
                );
                entry
            }
            _ => Arc::clone(&pool.main),
        }
    }

    /// [`Self::entry_for_start`], locked. If the camera's entry changed while
    /// this waited, it waits for the new one instead.
    pub(crate) async fn lock_for_start(
        &self,
        key: &SourceKey,
    ) -> (PreviewCameraSlot, OwnedMutexGuard<PreviewCameraRuntime>) {
        loop {
            let entry = self.entry_for_start(key);
            let guard = Arc::clone(&entry).lock_owned().await;
            if Arc::ptr_eq(&entry, &self.entry_for_start(key)) {
                return (entry, guard);
            }
        }
    }

    /// The admitted start of `key` on `camera`: it is the main camera now. The
    /// one before it keeps running beside it; the keeper closes it if nobody
    /// needs it. The caller holds `camera`.
    pub(crate) fn make_main(
        &self,
        camera: &PreviewCameraSlot,
        key: &PreviewCameraStartKey,
        layout: &LayoutSettings,
    ) {
        let mut pool = self.lock();
        pool.canvas = Some((key.video.clone(), key.ffmpeg_path.clone()));
        pool.look_or(&key.source_key.id, layout);
        move_main(&mut pool, camera, &key.source_key);
        drop(pool);
        self.wake();
    }

    /// Drop the idle entry of a camera nobody needs. A start that holds the
    /// entry, or has begun since the keeper looked, keeps it.
    fn drop_idle(&self, key: &SourceKey, camera: &PreviewCameraSlot) {
        let Ok(slot) = camera.try_lock() else {
            return;
        };
        let mut pool = self.lock();
        let still_held = pool
            .beside
            .get(key)
            .is_some_and(|beside| Arc::ptr_eq(&beside.slot, camera));
        if still_held && !camera_slot_is_busy(&slot) && !pool.is_ready(key) {
            pool.beside.remove(key);
        }
    }

    /// The hot cut: `camera` is the main one from now on (plan 279 M3). The
    /// caller holds it, and the compositor.
    pub(crate) fn cut_main(&self, camera: &PreviewCameraSlot, key: &SourceKey) {
        move_main(&mut self.lock(), camera, key);
    }

    /// The camera a new scene shows beside its main one, for the tick that has
    /// to draw its box first and finds its entry held by a reader: without this
    /// the box stays empty until the entry is free. Only as long as nothing has
    /// happened to that camera since.
    pub(crate) fn scene_handle(&self, camera_id: &str) -> Option<PreviewCameraFrameSource> {
        let pool = self.lock();
        let mut handles = pool.scene_handles.iter();
        handles
            .find(|source| {
                source
                    .source_key()
                    .is_some_and(|key| pool.same_camera(&key.id, camera_id))
                    && source.publication_unchanged()
            })
            .cloned()
    }

    /// Keeps `handles` for [`Self::scene_handle`], and drops those of cameras
    /// something has happened to. The rest stay: the vertical scene is put
    /// together on its own, and must not take the program's away.
    fn hand_over(&self, handles: Vec<PreviewCameraFrameSource>) {
        let mut pool = self.lock();
        let (mut kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut pool.scene_handles)
            .into_iter()
            .partition(|held| {
                held.publication_unchanged()
                    && !handles
                        .iter()
                        .any(|new| new.source_key() == held.source_key())
            });
        kept.extend(handles);
        pool.scene_handles = kept;
        // A closed camera's last pictures are freed after the lock: the render
        // thread takes it too.
        drop(pool);
        drop(gone);
    }

    /// The entry of a camera that is delivering frames and the key it is held
    /// under, or why it can't be cut to. Either of the camera's ids finds it.
    pub(crate) async fn running_entry(
        &self,
        camera_id: &str,
    ) -> Result<(SourceKey, PreviewCameraSlot), CameraCutRefusal> {
        let (key, camera, is_iphone) = {
            let pool = self.lock();
            let (key, camera) = if let Some(key) = pool.beside_key(camera_id) {
                (key.clone(), Arc::clone(&pool.beside[key].slot))
            } else if let Some(key) = pool
                .main_key
                .as_ref()
                .filter(|key| pool.same_camera(&key.id, camera_id))
            {
                (key.clone(), Arc::clone(&pool.main))
            } else {
                return Err(CameraCutRefusal::NotReady);
            };
            let is_iphone = pool.iphones.contains(&key.id);
            (key, camera, is_iphone)
        };
        let (camera_state, _) = camera_state(is_iphone, &camera_entry_view(&camera).await);
        #[cfg(debug_assertions)]
        let camera_state = self
            .lock()
            .forced
            .get(camera_id)
            .map_or(camera_state, |(forced, _)| *forced);
        match camera_state {
            PoolCameraState::Running => Ok((key, camera)),
            PoolCameraState::Starting => Err(CameraCutRefusal::Starting),
            PoolCameraState::Paused => Err(CameraCutRefusal::Paused),
            PoolCameraState::Failed => Err(CameraCutRefusal::Failed),
            PoolCameraState::Closed => Err(CameraCutRefusal::NotReady),
        }
    }

    /// A camera in the ready list left the scene: its entry goes beside a new,
    /// empty main one, which is returned. `None` when the list does not name
    /// it. The caller holds `camera`.
    pub fn set_main_aside_if_ready(&self, camera: &PreviewCameraSlot) -> Option<PreviewCameraSlot> {
        let mut pool = self.lock();
        let key = pool.main_key.clone()?;
        if !pool.is_ready(&key) || !Arc::ptr_eq(&pool.main, camera) {
            return None;
        }
        let empty = new_entry();
        let aside = std::mem::replace(&mut pool.main, Arc::clone(&empty));
        let reopen = std::mem::take(&mut pool.main_reopen);
        pool.beside.insert(key, BesideCamera::new(aside, reopen));
        pool.main_key = None;
        drop(pool);
        self.wake();
        Some(empty)
    }

    /// The app's word about `camera_id`, in a layout it made for that camera.
    /// Only when it arrives: a layout that waited may be older than what the app
    /// has said since.
    pub fn note_background(&self, camera_id: &str, layout: &LayoutSettings) {
        self.lock().note_look(
            camera_id,
            layout.camera_background.as_ref(),
            layout.camera_mirror,
        );
        // An effect that ends makes room for a camera that waits for one.
        self.wake();
    }

    /// A camera picked in Sources during a session, and what the app says it
    /// has. Both apps always say it, also that nothing is saved. Without a word
    /// the camera keeps what is known of it, and one nobody has spoken of comes
    /// up plain, as most people's cameras are: only an effect hides a camera.
    pub(crate) fn note_picked(&self, camera_id: &str, picked: Option<&PickedCamera>) {
        let mut pool = self.lock();
        // One switch mirrors every camera.
        let main = pool.main_key.clone();
        let mirror = main.is_some_and(|main| pool.layout_for(&main.id).camera_mirror);
        if let Some(picked) = picked {
            pool.note_look(camera_id, picked.background.as_ref(), mirror);
        } else if !pool.looks.contains_key(&pool.look_id(camera_id)) {
            tracing::warn!(
                "Camera {camera_id} was picked and nobody has said its background setting: it is shown without one."
            );
            pool.note_look(camera_id, None, mirror);
        }
        drop(pool);
        self.wake();
    }

    pub(crate) fn wants_effect(&self, camera_id: &str) -> bool {
        self.lock().wants_effect(camera_id)
    }

    /// The look every start of `camera_id` takes ([`CameraLook`]).
    pub(crate) fn look_or(&self, camera_id: &str, layout: &LayoutSettings) -> CameraLook {
        self.lock().look_or(camera_id, layout).clone()
    }

    /// Makes `layout`, which showed another camera, one of `camera_id`: its own
    /// background, and with it its green or blue screen and Hide edges, which
    /// the compositor reads from the layout. A key that is the scene's and not
    /// a camera's stays.
    pub(crate) fn dress(&self, camera_id: &str, layout: &mut LayoutSettings) {
        let own = self.lock().layout_for(camera_id).camera_background;
        let own = own.filter(|background| background.mode != CameraBackgroundMode::Off);
        let screen = |background: &Option<CameraBackground>| {
            let mode = background.as_ref().map(|background| background.mode);
            match mode {
                Some(CameraBackgroundMode::Green) => Some("#00FF00"),
                Some(CameraBackgroundMode::Blue) => Some("#0000FF"),
                _ => None,
            }
        };
        let key = own.as_ref().and_then(|background| background.key);
        if let Some(color) = screen(&own) {
            let plain = default_layout_settings();
            layout.camera_chroma_key_enabled = true;
            layout.camera_chroma_key_color = color.to_string();
            layout.camera_chroma_key_similarity_pct = key
                .map_or(plain.camera_chroma_key_similarity_pct, |key| {
                    key.similarity_pct
                });
            layout.camera_chroma_key_smoothness_pct = key
                .map_or(plain.camera_chroma_key_smoothness_pct, |key| {
                    key.smoothness_pct
                });
            layout.camera_chroma_key_spill_pct =
                key.map_or(plain.camera_chroma_key_spill_pct, |key| key.spill_pct);
            layout.camera_chroma_key_edges = key.map(|key| key.hide_edges).unwrap_or_default();
        } else if screen(&layout.camera_background).is_some() || own.is_some() {
            // It was the camera before's, or it would run beside an effect.
            layout.camera_chroma_key_enabled = false;
        }
        layout.camera_background = own;
    }

    /// The background `layout` puts on `camera_id`, with an effect the camera
    /// has under its other id kept ([`PoolState::background`]).
    pub fn background_for(
        &self,
        camera_id: &str,
        layout: &LayoutSettings,
    ) -> Option<CameraBackground> {
        self.lock()
            .background(camera_id, layout.camera_background.as_ref())
    }

    pub(crate) fn ready_ids(&self) -> Vec<String> {
        let pool = self.lock();
        pool.ready.iter().map(|key| key.id.clone()).collect()
    }

    pub(crate) fn name_of(&self, camera_id: &str) -> Option<String> {
        let pool = self.lock();
        let known = |name: &&String| !name.is_empty();
        let own = pool.names.get(camera_id).filter(known);
        // A camera plugged in elsewhere may be listed by its other id.
        let other = || {
            let mut names = pool.names.iter();
            names.find_map(|(id, name)| {
                Some(name).filter(|name| known(name) && pool.same_camera(id, camera_id))
            })
        };
        own.or_else(other).cloned()
    }

    /// The id a camera's frames carry and their size, while it delivers.
    pub(crate) async fn delivering(&self, camera_id: &str) -> Option<(String, (u32, u32))> {
        let (key, camera) = self.running_entry(camera_id).await.ok()?;
        let size = crate::preview_camera::camera_entry_view(&camera)
            .await
            .frame_size?;
        Some((key.id, size))
    }

    pub(crate) fn is_ready(&self, camera_id: &str) -> bool {
        self.lock().is_ready(&SourceKey::camera(camera_id))
    }

    /// Whether the camera's own setting mirrors it, for a picture no layout
    /// describes.
    pub(crate) fn mirror_of(&self, camera_id: &str) -> bool {
        self.lock().layout_for(camera_id).camera_mirror
    }

    #[cfg(test)]
    /// The numbered fixture cameras `numbers` as the ready list, once they all
    /// deliver.
    pub(crate) async fn test_run_fixtures(state: &AppState, numbers: &[usize]) {
        use crate::camera_fixture::numbered_fixture_device_id;
        let cameras = numbers
            .iter()
            .map(|&number| ReadyCamera {
                camera_id: numbered_fixture_device_id(number),
                background: None,
                mirror: false,
                delay_ms: None,
                trim_ms: 0,
            })
            .collect();
        let video = VideoSettings {
            preset: crate::protocol::VideoPreset::Custom,
            width: 320,
            height: 180,
            fps: 30,
            bitrate_kbps: 1000,
        };
        let params = CamerasReadySetParams {
            cameras,
            video,
            ffmpeg_path: Some("ffmpeg".to_string()),
            camera_off: false,
        };
        set_ready_cameras(state, params).await.unwrap();
        for _ in 0..200 {
            let mut waiting = false;
            for &number in numbers {
                let camera_id = numbered_fixture_device_id(number);
                waiting |= state.cameras.delivering(&camera_id).await.is_none();
            }
            if !waiting {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the fixture cameras {numbers:?} did not start");
    }

    /// No keeper pass while the guard is held: a camera that closes stays
    /// closed. Otherwise a ready one is open again within milliseconds.
    #[cfg(test)]
    pub(crate) async fn test_hold_keeper(&self) -> OwnedMutexGuard<()> {
        Arc::clone(&self.pass).lock_owned().await
    }

    /// While the guard is held, a camera that opens stays on its way.
    #[cfg(test)]
    async fn test_hold_installs(&self) -> OwnedMutexGuard<()> {
        Arc::clone(&self.installs.gate).lock_owned().await
    }

    #[cfg(test)]
    pub(crate) async fn test_before_install(&self) {
        let waiting = &self.installs.waiting;
        waiting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        drop(self.installs.gate.lock().await);
        waiting.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn test_is_known(&self, camera_id: &str) -> bool {
        let pool = self.lock();
        pool.looks.contains_key(&pool.look_id(camera_id))
    }

    /// As on a Mac, whatever system the test runs on.
    #[cfg(test)]
    pub(crate) fn test_run_effects_here(&self) {
        self.lock().max_effects = 2;
    }

    #[cfg(test)]
    pub(crate) fn test_alias(&self, one: &str, other: &str) {
        self.lock()
            .aliases
            .push((one.to_string(), other.to_string()));
    }

    /// The main entry, locked. If another entry became the main one while
    /// this waited, it waits for that one instead.
    pub async fn lock_main(&self) -> OwnedMutexGuard<PreviewCameraRuntime> {
        loop {
            let entry = self.main();
            let guard = Arc::clone(&entry).lock_owned().await;
            if self.is_main(&entry) {
                return guard;
            }
        }
    }

    pub fn try_lock_main(&self) -> Result<OwnedMutexGuard<PreviewCameraRuntime>, TryLockError> {
        self.main().try_lock_owned()
    }

    /// Something about a camera changed: the keeper looks now, not at its next
    /// tick.
    pub fn wake(&self) {
        self.changed.notify_one();
    }
}

fn move_main(pool: &mut PoolState, camera: &PreviewCameraSlot, key: &SourceKey) {
    if !Arc::ptr_eq(&pool.main, camera) {
        // By entry, not by key: a start under the camera's other id takes the
        // entry it was held in with it.
        let held = pool
            .beside
            .iter()
            .find(|(_, beside)| Arc::ptr_eq(&beside.slot, camera))
            .map(|(key, _)| key.clone());
        let reopen = held
            .and_then(|key| pool.beside.remove(&key))
            .map(|beside| beside.reopen)
            .unwrap_or_default();
        let previous = std::mem::replace(&mut pool.main, Arc::clone(camera));
        let previous_reopen = std::mem::replace(&mut pool.main_reopen, reopen);
        if let Some(previous_key) = pool.main_key.take() {
            pool.beside
                .insert(previous_key, BesideCamera::new(previous, previous_reopen));
        }
    }
    pool.main_key = Some(key.clone());
}

/// A camera that has or wants a background effect, first served first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EffectClaim {
    /// The camera every scene's main box shows is never refused its effect.
    Main,
    OnAir,
    /// Open, off air: a camera that asks later never takes its effect away.
    Open,
    Waiting,
    /// Not there, or would not open: it leaves its turn to the next one.
    Failing,
}

/// Pure: which claims are met. Equal ones go by their place in the list.
fn effects_that_run(claims: &[Option<EffectClaim>], limit: usize) -> Vec<bool> {
    let mut order: Vec<usize> = (0..claims.len())
        .filter(|&index| claims[index].is_some())
        .collect();
    order.sort_by_key(|&index| claims[index]);
    order.truncate(limit);
    (0..claims.len())
        .map(|index| order.contains(&index))
        .collect()
}

/// Which cameras' background effects run, and which cameras are kept off
/// because theirs can't: with an effect asked for, the plain picture is never
/// the way out (plan 258 D2).
#[derive(Debug, Default)]
struct EffectTurns {
    limit: usize,
    /// Each camera with a claim and whether it is met.
    claims: Vec<(SourceKey, bool)>,
}

impl EffectTurns {
    /// `key` may be the camera's other id: a claim is the camera's.
    fn keep_off(&self, pool: &PoolState, key: &SourceKey) -> bool {
        self.claims
            .iter()
            .any(|(claimed, met)| !met && pool.same_camera(&claimed.id, &key.id))
    }

    /// The limit, when it leaves no room for an effect on this camera.
    fn full_for(&self, pool: &PoolState, key: &SourceKey) -> Option<u32> {
        let met = || self.claims.iter().filter(|(_, met)| *met);
        let has_one = || met().any(|(claimed, _)| pool.same_camera(&claimed.id, &key.id));
        (met().count() >= self.limit && !has_one()).then_some(self.limit as u32)
    }

    /// As things are: `shown` is on air, the pool's main camera is the main
    /// one.
    async fn now(state: &AppState, shown: &[String]) -> Self {
        let main = {
            let entries = state.cameras.lock();
            entries
                .main_key
                .clone()
                .map(|key| (Arc::clone(&entries.main), key))
        };
        let main = match main {
            // One that is neither open nor in a scene is no main camera.
            Some((camera, key))
                if camera_entry_view(&camera).await.busy
                    || shown
                        .iter()
                        .any(|id| state.cameras.same_camera(id, &key.id)) =>
            {
                let wants = state.cameras.lock().wants_effect(&key.id);
                Some((key, wants))
            }
            _ => None,
        };
        Self::with(state, shown, main).await
    }

    /// With `shown` on air and `main` as the main camera, with or without an
    /// effect.
    async fn with(state: &AppState, shown: &[String], main: Option<(SourceKey, bool)>) -> Self {
        let (limit, cameras) = {
            let entries = state.cameras.lock();
            let is_main = |key: &SourceKey| {
                main.as_ref()
                    .is_some_and(|(main, _)| entries.same_camera(&main.id, &key.id))
            };
            let held = |key: &SourceKey| {
                if entries.main_is(key) {
                    return Some((Arc::clone(&entries.main), entries.main_reopen.opening));
                }
                entries
                    .beside(&key.id)
                    .map(|beside| (Arc::clone(&beside.slot), beside.reopen.opening))
            };
            let others = entries
                .main_key
                .iter()
                .chain(entries.beside.keys())
                .filter(|key| !entries.is_ready(key));
            let cameras: Vec<_> = entries
                .ready
                .iter()
                .chain(others)
                .filter(|key| !is_main(key) && entries.wants_effect(&key.id))
                .map(|key| {
                    let on_air = shown.iter().any(|id| entries.same_camera(id, &key.id));
                    (key.clone(), held(key), on_air, entries.is_ready(key))
                })
                .collect();
            (entries.max_effects, cameras)
        };
        let mut claims: Vec<(SourceKey, Option<EffectClaim>)> = main
            .filter(|(_, wants)| *wants)
            .map(|(key, _)| (key, Some(EffectClaim::Main)))
            .into_iter()
            .collect();
        for (key, held, on_air, ready) in cameras {
            let view = match &held {
                Some((camera, _)) => Some(camera_entry_view(camera).await),
                None => None,
            };
            let opening = held.is_some_and(|(_, opening)| opening);
            claims.push((key, effect_claim(view.as_ref(), opening, on_air, ready)));
        }
        let met = effects_that_run(
            &claims.iter().map(|(_, claim)| *claim).collect::<Vec<_>>(),
            limit,
        );
        Self {
            limit,
            claims: claims
                .into_iter()
                .zip(met)
                .filter(|((_, claim), _)| claim.is_some())
                .map(|((key, _), met)| (key, met))
                .collect(),
        }
    }
}

/// Pure: the claim of a camera that wants an effect and is not the main one.
fn effect_claim(
    view: Option<&CameraEntryView>,
    opening: bool,
    on_air: bool,
    ready: bool,
) -> Option<EffectClaim> {
    let open = opening || view.is_some_and(|view| view.busy);
    if open {
        return Some(if on_air {
            EffectClaim::OnAir
        } else {
            EffectClaim::Open
        });
    }
    let failing = view.filter(|view| !is_not_open(view)).is_some_and(|view| {
        view.unplugged
            || matches!(
                view.status.state,
                PreviewCameraState::Failed
                    | PreviewCameraState::DeviceMissing
                    | PreviewCameraState::PermissionNeeded
            )
    });
    ready.then_some(if failing {
        EffectClaim::Failing
    } else {
        EffectClaim::Waiting
    })
}

/// The other cameras a scene shows (plan 279 M5). One from the ready list keeps
/// its box while it does not run (unplugged, opening, failed): the box is black
/// until its picture is there, so nothing under it shows and no other camera
/// grows into its place. One nobody made ready is left out, and so is one
/// whose background effect has to give way to those of this scene's cameras
/// before it: `layout` has the main camera's.
///
/// A camera whose id changed since it was opened (a twin was plugged in, plan
/// 279 M1) stays under the id its frames carry; the caller takes the answer to
/// the layouts and scenes that came with `sources`.
#[must_use = "a renamed camera's box and options go by its new name too"]
pub(crate) async fn keep_running_cameras(
    state: &AppState,
    sources: &mut SourceSelection,
    layout: &LayoutSettings,
) -> RenamedCameras {
    let mut shown: Vec<String> = Vec::new();
    let mut handles = Vec::new();
    let mut renamed = RenamedCameras::default();
    if sources.cameras.is_empty() {
        return renamed;
    }
    let main = sources.camera_id.as_ref().map(|main| {
        let background = state.cameras.background_for(main, layout);
        (
            SourceKey::camera(main.clone()),
            is_effect(background.as_ref()),
        )
    });
    let turns = EffectTurns::with(state, &sources.cameras, main).await;
    for asked in std::mem::take(&mut sources.cameras) {
        let is_main = sources
            .camera_id
            .as_ref()
            .is_some_and(|main| state.cameras.same_camera(main, &asked));
        if is_main {
            continue;
        }
        let entry = state.cameras.running_entry(&asked).await;
        let (key, camera) = {
            let pool = state.cameras.lock();
            match entry {
                Ok((key, camera)) if !turns.keep_off(&pool, &key) => (key, Some(camera)),
                Ok(_) => continue,
                Err(refusal) => {
                    let key = SourceKey::camera(asked.clone());
                    // The effect's place of one that is away or failed is lent
                    // to another camera: that is no reason to take its box away.
                    let is_away =
                        matches!(refusal, CameraCutRefusal::Paused | CameraCutRefusal::Failed);
                    if !pool.is_ready(&key) || (!is_away && turns.keep_off(&pool, &key)) {
                        continue;
                    }
                    (key, None)
                }
            }
        };
        if !shown
            .iter()
            .any(|known| state.cameras.same_camera(known, &key.id))
        {
            if let Some(camera) = camera {
                handles.extend(frame_source_locked(&*camera.lock().await));
            }
            shown.push(key.id.clone());
        }
        if key.id != asked {
            renamed.0.push((asked, key.id));
        }
    }
    sources.cameras = shown;
    state.cameras.hand_over(handles);
    renamed
}

/// Cameras a request names by another id than the one they run under: what it
/// asked for, and what it runs under.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct RenamedCameras(Vec<(String, String)>);

impl RenamedCameras {
    /// The camera's options and its box's place in Freeform.
    pub(crate) fn in_layout(&self, layout: &mut LayoutSettings) {
        for (asked, running) in &self.0 {
            if let Some(options) = layout.camera_options.remove(asked) {
                layout.camera_options.insert(running.clone(), options);
            }
            let boxes = &mut layout.source_transform_overrides;
            if let Some(place) = boxes.remove(&other_camera_source_id(asked)) {
                boxes.insert(other_camera_source_id(running), place);
            }
        }
    }

    pub(crate) fn in_scene(&self, scene: &mut crate::protocol::Scene) {
        for (asked, running) in &self.0 {
            let id = other_camera_source_id(asked);
            for source in scene.sources.iter_mut().filter(|source| source.id == id) {
                source.id = other_camera_source_id(running);
                source.device_id = Some(running.clone());
            }
        }
    }
}

/// `cameras.ready.set`: the whole list. A refusal is an error code and its
/// words, and changes nothing.
pub async fn set_ready_cameras(
    state: &AppState,
    params: CamerasReadySetParams,
) -> Result<CamerasStatus, (&'static str, String)> {
    validate_ready_list(&params.cameras)?;
    let pool = &state.cameras;
    let used = crate::compositor::cameras_in_use(state).await;
    // The layout on air is the one of the camera in its main box, the first.
    let has_the_layout = |entries: &PoolState, key: &SourceKey| {
        let main_box = used.on_air.first();
        main_box.is_some_and(|id| entries.same_camera(id, &key.id))
    };
    {
        let mut entries = pool.lock();
        entries.ready = params
            .cameras
            .iter()
            .map(|camera| SourceKey::camera(camera.camera_id.clone()))
            .collect();
        entries.camera_off = params.camera_off;
        for camera in &params.cameras {
            // An effect that ends on the main box's camera ends with its layout, as
            // below. A restart before that still has it.
            let key = SourceKey::camera(camera.camera_id.clone());
            let ends_with_its_layout = entries.main_is(&key)
                && has_the_layout(&entries, &key)
                && entries.wants_effect(&key.id)
                && !is_effect(camera.background.as_ref());
            if !ends_with_its_layout {
                entries.note_look(&camera.camera_id, camera.background.as_ref(), camera.mirror);
            }
        }
        entries.note_timings(&params.cameras);
        if entries.canvas.is_none() || entries.main_key.is_none() {
            entries.canvas = Some((
                params.video.clone(),
                crate::ffmpeg::resolve_ffmpeg_path(params.ffmpeg_path.clone()),
            ));
        }
    }
    state.camera_reservations.note_topology_or_ready_change();
    // The cameras off air have no layout to carry their look. The main one has
    // its layout's, which the app commits beside this; but an effect the list
    // turns on never waits for that commit, which a scene without the camera
    // does not even send.
    let looks: Vec<_> = {
        let entries = pool.lock();
        let main = entries.main_key.iter().filter_map(|key| {
            let layout = entries.layout_for(&key.id);
            let has_the_layout = has_the_layout(&entries, key);
            let effect = layout
                .camera_background
                .as_ref()
                .is_some_and(|background| background.mode != CameraBackgroundMode::Off);
            (entries.is_ready(key) && (effect || !has_the_layout))
                .then(|| (Arc::clone(&entries.main), layout))
        });
        entries
            .beside
            .iter()
            .map(|(key, beside)| (Arc::clone(&beside.slot), entries.layout_for(&key.id)))
            .chain(main)
            .collect()
    };
    for (camera, layout) in looks {
        apply_ready_camera_background(state, &camera, &layout).await;
    }
    start_keeper(state);
    keep_once(state).await;
    Ok(cameras_status(state).await)
}

fn validate_ready_list(cameras: &[ReadyCamera]) -> Result<(), (&'static str, String)> {
    for (index, camera) in cameras.iter().enumerate() {
        if cameras[..index].iter().any(|earlier| {
            earlier.camera_id == camera.camera_id
                || crate::camera_capture::camera_alternate_id_for(&earlier.camera_id).as_ref()
                    == Some(&camera.camera_id)
        }) {
            return Err((
                CAMERAS_DUPLICATE_CODE,
                format!("The ready list names {} twice.", camera.camera_id),
            ));
        }
    }
    let local = cameras
        .iter()
        .filter(|camera| !crate::srt_camera::is_srt_camera_id(&camera.camera_id))
        .count();
    if local > MAX_READY_LOCAL_CAMERAS {
        return Err((
            CAMERAS_TOO_MANY_CODE,
            format!("Videorc keeps up to {MAX_READY_LOCAL_CAMERAS} cameras ready."),
        ));
    }
    Ok(())
}

fn start_keeper(state: &AppState) {
    {
        let mut pool = state.cameras.lock();
        if pool.keeper_running {
            return;
        }
        pool.keeper_running = true;
    }
    let state = state.clone();
    let runtime = state.clone();
    runtime.spawn_process_task(async move {
        loop {
            let _ = tokio::time::timeout(KEEPER_TICK, state.cameras.changed.notified()).await;
            if state.process_shutdown_requested() {
                break;
            }
            keep_once(&state).await;
            let mut pool = state.cameras.lock();
            if pool.ready.is_empty() && pool.beside.is_empty() {
                // Back to one camera: nothing left to keep.
                pool.keeper_running = false;
                break;
            }
        }
    });
}

/// One pass: open, reopen and close what the ready list and the scenes ask
/// for, then publish what changed.
async fn keep_once(state: &AppState) {
    let _pass = state.cameras.pass.lock().await;
    if state.process_shutdown_requested() {
        return;
    }
    let used = crate::compositor::cameras_in_use(state).await;
    state.cameras.note_on_air(&used.on_air);
    state.cameras.forget_no_room_helped(&used.on_air);
    follow_scene_camera(state, &used.all).await;
    open_and_close(state, &used).await;
    // Of a camera that has closed nothing is kept.
    state.cameras.hand_over(Vec::new());
    state.cameras.hold_cameras(state).await;
    settle_consumers(state).await;
    publish_if_changed(state).await;
}

/// A switch to another camera that came to nothing leaves the scene on a
/// camera beside an empty main entry. The camera on air is the main one.
async fn follow_scene_camera(state: &AppState, shown: &[String]) {
    let pool = &state.cameras;
    let Some((key, camera, main)) = ({
        let entries = pool.lock();
        shown.iter().find_map(|camera_id| {
            let key = entries.beside_key(camera_id)?.clone();
            let beside = entries.beside.get(&key)?;
            Some((key, Arc::clone(&beside.slot), Arc::clone(&entries.main)))
        })
    }) else {
        return;
    };
    let main_view = camera_entry_view(&main).await;
    if main_view.busy || main_view.lent_to_talk_show || !camera_entry_view(&camera).await.active {
        return;
    }
    let status = {
        let slot = camera.lock().await;
        let mut entries = pool.lock();
        if !Arc::ptr_eq(&entries.main, &main) {
            return;
        }
        move_main(&mut entries, &camera, &key);
        slot.status.clone()
    };
    state.emit_event("preview.camera.status", status);
}

async fn open_and_close(state: &AppState, used: &crate::compositor::CamerasInUse) {
    let pool = &state.cameras;
    let shown = used.all.as_slice();
    // A camera in the list with no entry yet gets one.
    let entries: Vec<(SourceKey, PreviewCameraSlot, bool)> = {
        let mut entries = pool.lock();
        let missing: Vec<SourceKey> = entries
            .ready
            .iter()
            .filter(|key| {
                !entries.camera_off && !entries.main_is(key) && entries.beside(&key.id).is_none()
            })
            .cloned()
            .collect();
        for key in missing {
            entries
                .beside
                .insert(key, BesideCamera::new(new_entry(), Reopen::default()));
        }
        let mut all: Vec<_> = entries
            .beside
            .iter()
            .map(|(key, beside)| (key.clone(), Arc::clone(&beside.slot), false))
            .collect();
        if let Some(main_key) = entries.main_key.clone()
            && entries.is_ready(&main_key)
            && !entries.camera_off
        {
            all.push((main_key, Arc::clone(&entries.main), true));
        }
        all
    };
    let main_is_lent = camera_entry_view(&pool.main()).await.lent_to_talk_show;
    let turns = EffectTurns::now(state, shown).await;
    for (key, camera, is_main) in entries {
        // Before the look at the camera: what it says then is at least as new.
        let (returns, opening) = match pool.lock().reopen_of(&camera) {
            Some(reopen) if reopen.pausing => continue,
            Some(reopen) => (reopen.returns, reopen.opening),
            None => Default::default(),
        };
        let returning = returns != room::Return::None;
        let view = camera_entry_view(&camera).await;
        let has_opened = returns == room::Return::Opens && !opening && !view.busy;
        if returning && (view.active || has_opened) {
            pool.end_return(&camera);
        }
        let on_air = {
            let entries = pool.lock();
            shown.iter().any(|id| entries.same_camera(id, &key.id))
        };
        if view.active
            && view.live_for.is_some_and(|live| live >= SETTLED_AFTER)
            && let Some(reopen) = pool.lock().reopen_of(&camera)
        {
            reopen.failures = 0;
        }
        if !turns.keep_off(&pool.lock(), &key)
            && maybe_step_down_macos_zero_frame(state, &key, &camera, is_main, &view).await
        {
            continue;
        }
        let current_usb_revision = state.camera_reservations.revision();
        // When USB capacity changes (peer closed/lowered/hotplugged), let a
        // `UsbFull`-failed camera retry immediately instead of waiting out the
        // slow backoff.
        if matches!(
            view.bandwidth_reason,
            Some(PoolCameraReason::UsbFull { .. })
        ) && view
            .usb_full_revision
            .is_some_and(|rev| rev != current_usb_revision)
            && let Some(reopen) = pool.lock().reopen_of(&camera)
        {
            reopen.retry_at = None;
        }
        if is_main {
            // The app and capture recovery own the camera on air. One the
            // list keeps while no scene shows it is the keeper's.
            let wanted = !on_air
                && !main_is_lent
                && !turns.keep_off(&pool.lock(), &key)
                && !usb_full_paused(current_usb_revision, &view);
            if wanted && !view.busy && !view.unplugged {
                if !pool.lets_one_return_first(state, &key.id, &camera) {
                    open(state, &key, &camera);
                }
            } else if returning && !view.busy {
                pool.end_return(&camera);
            }
            continue;
        }
        let (ready, left_scene_at, canvas, is_iphone) = {
            let entries = pool.lock();
            let Some(beside) = entries.beside.get(&key) else {
                continue;
            };
            (
                entries.is_ready(&key) && !entries.camera_off,
                beside.left_scene_at,
                entries.canvas.clone(),
                entries.iphones.contains(&key.id),
            )
        };
        if !ready {
            if returning {
                pool.end_return(&camera);
            }
            if on_air || left_scene_at.elapsed() < LEFT_SCENE_GRACE {
                continue;
            }
            if view.busy {
                close_ready_camera(state, &camera).await;
            } else {
                pool.drop_idle(&key, &camera);
            }
            continue;
        }
        let kept_off = turns.keep_off(&pool.lock(), &key);
        if kept_off {
            if returning {
                pool.end_return(&camera);
            }
            // On air it keeps its effect until it leaves the scene.
            if view.busy && !on_air && left_scene_at.elapsed() >= LEFT_SCENE_GRACE {
                close_ready_camera(state, &camera).await;
            }
            continue;
        }
        let wrong_canvas = view.active && !on_air && view.canvas != canvas;
        let mut paused = usb_full_paused(current_usb_revision, &view);
        // W422: a scene shows it now, and a camera that is only ready has its
        // place.
        if paused
            && !view.busy
            && pool.is_among(&used.on_air, &key.id)
            && pool.room_may_help(state, &key.id, &camera, used).await
        {
            paused = false;
            if let Some(reopen) = pool.lock().reopen_of(&camera) {
                reopen.retry_at = None;
            }
        }
        if !paused
            && ((!view.busy && !view.unplugged)
                || wrong_canvas
                || needs_reopening(&key, is_iphone, &view, current_usb_revision))
        {
            // One on air waits for nobody, and one that is open has its place.
            if on_air || view.active || !pool.lets_one_return_first(state, &key.id, &camera) {
                open(state, &key, &camera);
            }
        } else if returning && !view.busy {
            pool.end_return(&camera);
        }
    }
}

/// An open camera that stopped delivering long enough ago to try again. An
/// iPhone comes back by itself when it is unlocked, and the SRT Camera waits
/// for its sender: neither is helped by a restart.
fn needs_reopening(
    key: &SourceKey,
    is_iphone: bool,
    view: &CameraEntryView,
    current_usb_revision: u64,
) -> bool {
    if !view.active
        || view.starting
        || view.unplugged
        || usb_full_paused(current_usb_revision, view)
        || crate::srt_camera::is_srt_camera_id(&key.id)
        || is_iphone
    {
        return false;
    }
    match view.frame_age {
        Some(age) => age >= REOPEN_STALLED_AFTER,
        None => view.status.no_video == Some(true),
    }
}

/// Plan 279 M4 (`G2a7l` point #4, G13dw M4b blocker B): pause automatic
/// reopens until `BucketReservationTable::revision()` advances ONLY when
/// `suspected` is `false` (confirmed Linux `ENOSPC`). When `suspected` is
/// `true` (Windows `"Could not run graph"` which may be another app holding
/// the camera, or macOS zero-frame warm-up which may be a USB 2 HDMI card
/// waiting for signal), keep retrying at the slow backoff so the camera comes
/// back when the other app closes or the HDMI signal returns.
fn usb_full_paused(current_revision: u64, view: &CameraEntryView) -> bool {
    matches!(
        view.bandwidth_reason,
        Some(PoolCameraReason::UsbFull {
            suspected: false,
            ..
        })
    ) && view.usb_full_revision == Some(current_revision)
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum MacOsZeroFrameAction {
    None,
    StepDown(usize),
    MarkUsbFull(PoolCameraReason),
}

/// Pure decision for macOS pre-frame-1 zero-frame warm-up step-down (plan 279
/// M4, `G2a7l` point #5): never fires after frame 1 has arrived, never exceeds
/// `MAX_BUS_FULL_STEP_DOWNS` retries, and emits `UsbFull { suspected: true }`
/// only when another camera is open in the same known USB bucket.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn macos_zero_frame_action(
    view: &CameraEntryView,
    topology: &crate::camera_topology::CameraBusTopology,
    open_peer_ids: &[String],
) -> MacOsZeroFrameAction {
    // Only act on known USB 1/2 shared buckets: USB 3 HDMI capture cards with
    // no signal must stay open and wait (G13dw M4b blocker 4).
    if !matches!(
        topology,
        crate::camera_topology::CameraBusTopology::Usb {
            side: crate::camera_topology::UsbSide::Usb1 | crate::camera_topology::UsbSide::Usb2,
            ..
        }
    ) {
        return MacOsZeroFrameAction::None;
    }
    if !view.active
        || view.starting
        || view.unplugged
        || view.frame_age.is_some()
        || view.status.frames_captured > 0
        || open_peer_ids.is_empty()
        || view
            .live_for
            .is_none_or(|live| live < MACOS_USB_WARMUP_TIMEOUT)
    {
        return MacOsZeroFrameAction::None;
    }
    let max_step_downs = if view.planned_rung_count > 0 {
        crate::camera_topology::MAX_BUS_FULL_STEP_DOWNS
            .min(view.planned_rung_count.saturating_sub(1))
    } else {
        crate::camera_topology::MAX_BUS_FULL_STEP_DOWNS
    };
    if view.macos_warmup_rung_offset < max_step_downs {
        return MacOsZeroFrameAction::StepDown(view.macos_warmup_rung_offset + 1);
    }
    match crate::camera_topology::classify_bus_full_start_failure(
        crate::camera_topology::CameraStartFailureEvidence::MacOsWarmupZeroFrames,
        topology,
        open_peer_ids,
    ) {
        crate::camera_topology::BusFailureAction::StepDownOrUsbFull(reason) => {
            MacOsZeroFrameAction::MarkUsbFull(reason)
        }
        _ => MacOsZeroFrameAction::None,
    }
}

/// Plan 279 M4 (macOS): steps down a shared-USB-2 ready session that acked
/// `Live` but delivered zero frames within `MACOS_USB_WARMUP_TIMEOUT`,
/// strictly before frame 1 (never touching the main camera). One in a scene has
/// a black box until then, so there is no picture to lose.
async fn maybe_step_down_macos_zero_frame(
    state: &AppState,
    key: &SourceKey,
    camera: &PreviewCameraSlot,
    is_main: bool,
    view: &CameraEntryView,
) -> bool {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (state, key, camera, is_main, view);
        false
    }
    #[cfg(target_os = "macos")]
    {
        // Never kill or mark Failed the main camera (G13dw M4b blocker 4).
        if is_main {
            return false;
        }
        let topology = state.camera_topology_for(&key.id);
        let slot_id = crate::preview_camera::camera_slot_id(camera);
        let open_peer_ids = state
            .camera_reservations
            .open_peer_ids_for_topology(&topology, slot_id);
        match macos_zero_frame_action(view, &topology, &open_peer_ids) {
            MacOsZeroFrameAction::None => false,
            MacOsZeroFrameAction::StepDown(next_offset) => {
                {
                    let mut slot = camera.lock().await;
                    slot.macos_warmup_rung_offset = next_offset;
                }
                open(state, key, camera);
                true
            }
            MacOsZeroFrameAction::MarkUsbFull(reason) => {
                // Run stop + teardown + Failed marking in its own task so a
                // stuck `stopRunning()` never stalls the keeper pass for other
                // cameras (G13dw M4b blocker A).
                {
                    let mut entries = state.cameras.lock();
                    let Some(reopen) = entries.reopen_of(camera) else {
                        return false;
                    };
                    if reopen.pausing {
                        return true;
                    }
                    reopen.pausing = true;
                }
                let (task_state, task_camera, camera_id) =
                    (state.clone(), Arc::clone(camera), key.id.clone());
                state.spawn_process_task(async move {
                    let marked =
                        pause_ready_camera_usb_full(&task_state, &task_camera, camera_id, reason)
                            .await;
                    if let Some(reopen) = task_state.cameras.lock().reopen_of(&task_camera) {
                        reopen.pausing = false;
                        if marked {
                            reopen.retry_at = Some(Instant::now() + REOPEN_BACKOFF_MAX);
                            reopen.failures = reopen.failures.saturating_add(1);
                        }
                    }
                    task_state.cameras.wake();
                });
                true
            }
        }
    }
}

/// Open or reopen a ready camera on its own task, no sooner than its backoff
/// allows.
fn open(state: &AppState, key: &SourceKey, camera: &PreviewCameraSlot) {
    let pool = &state.cameras;
    if pool.port_is_held(state, &key.id) {
        return;
    }
    let params = {
        let mut entries = pool.lock();
        let Some((video, ffmpeg_path)) = entries.canvas.clone() else {
            return;
        };
        let layout = entries.layout_for(&key.id);
        let Some(reopen) = entries.reopen_of(camera) else {
            return;
        };
        let now = Instant::now();
        if reopen.opening
            || reopen.pausing
            || reopen.retry_at.is_some_and(|retry_at| now < retry_at)
        {
            return;
        }
        reopen.retry_at = Some(now + reopen_backoff(reopen.failures));
        reopen.failures = reopen.failures.saturating_add(1);
        reopen.opening = true;
        if reopen.returns == room::Return::Waits {
            reopen.returns = room::Return::Opens;
        }
        PreviewCameraStartParams {
            sources: SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: Some(key.id.clone()),
                microphone_id: None,
                test_pattern: false,
            },
            layout,
            video,
            ffmpeg_path: Some(ffmpeg_path),
        }
    };
    let (state, key, camera) = (state.clone(), key.clone(), Arc::clone(camera));
    let runtime = state.clone();
    runtime.spawn_process_task(async move {
        if let Err(error) = start_ready_camera(&state, &camera, params).await {
            let mut slot = camera.lock().await;
            if slot.status.state != PreviewCameraState::Live {
                slot.status.state = PreviewCameraState::DeviceMissing;
                slot.status.camera_id = Some(key.id.clone());
                slot.status.message = Some(error);
            }
        }
        if let Some(reopen) = state.cameras.lock().reopen_of(&camera) {
            reopen.opening = false;
        }
        state.cameras.wake();
    });
}

fn reopen_backoff(failures: u32) -> Duration {
    Duration::from_secs(1u64 << failures.min(5)).min(REOPEN_BACKOFF_MAX)
}

/// The registry's consumers follow the entries: a camera beside the main one
/// has no Preview consumer, a camera off the list no Ready one.
async fn settle_consumers(state: &AppState) {
    let main = state.cameras.main();
    let main_active = camera_entry_view(&main).await.active;
    // The registry first: a start is admitted under it, so the entries can't
    // move between this look at them and what follows from it.
    let mut registry = state.source_registry.lock().await;
    let main_active = main_active && state.cameras.is_main(&main);
    let (main_key, beside, ready) = {
        let entries = state.cameras.lock();
        (
            entries.main_key.clone(),
            entries.beside.keys().cloned().collect::<Vec<_>>(),
            entries
                .main_key
                .iter()
                .chain(entries.beside.keys())
                .filter(|key| entries.is_ready(key))
                .cloned()
                .collect::<Vec<_>>(),
        )
    };
    for key in main_key.iter().filter(|_| main_active) {
        registry.acquire(key.clone(), SourceConsumerReason::Preview);
    }
    for key in main_key.iter().chain(&beside) {
        if ready.contains(key) {
            registry.acquire(key.clone(), SourceConsumerReason::Ready);
        } else {
            registry.release(key, &SourceConsumerReason::Ready);
        }
    }
    for key in &beside {
        registry.release(key, &SourceConsumerReason::Preview);
    }
}

/// `cameras.status`.
pub async fn cameras_status(state: &AppState) -> CamerasStatus {
    publish_if_changed(state).await;
    state
        .cameras
        .published
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

async fn publish_if_changed(state: &AppState) {
    let _publishing = state.cameras.publishing.lock().await;
    // Asked again here: a cut may have landed since the caller's own look.
    let used = crate::compositor::cameras_in_use(state).await;
    let cameras = read_cameras(state, &used).await;
    let changed = {
        let mut published = state
            .cameras
            .published
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let cameras = steady_rates(&published.cameras, cameras);
        if published.cameras == cameras {
            None
        } else {
            published.cameras = cameras;
            published.revision += 1;
            Some(published.clone())
        }
    };
    if let Some(status) = changed {
        state.emit_event("cameras.status.changed", status);
    }
}

/// A rate that moved by a frame is the same rate: keep the published one.
fn steady_rates(
    published: &[PoolCameraStatus],
    mut cameras: Vec<PoolCameraStatus>,
) -> Vec<PoolCameraStatus> {
    for camera in &mut cameras {
        let Some(mode) = camera.mode.as_mut() else {
            continue;
        };
        let before = published
            .iter()
            .find(|before| before.camera_id == camera.camera_id)
            .and_then(|before| before.mode);
        if let Some(before) = before
            && before.fps.abs_diff(mode.fps) <= FPS_HYSTERESIS
        {
            mode.fps = before.fps;
        }
    }
    cameras
}

async fn read_cameras(state: &AppState, used: &CamerasInUse) -> Vec<PoolCameraStatus> {
    let order = {
        let entries = state.cameras.lock();
        let mut order: Vec<(SourceKey, Option<PreviewCameraSlot>)> = entries
            .ready
            .iter()
            .map(|key| {
                let slot = if entries.main_is(key) {
                    Some(Arc::clone(&entries.main))
                } else {
                    entries
                        .beside(&key.id)
                        .map(|beside| Arc::clone(&beside.slot))
                };
                (key.clone(), slot)
            })
            .collect();
        if let Some(main_key) = entries.main_key.as_ref()
            && !entries.is_ready(main_key)
        {
            order.push((main_key.clone(), Some(Arc::clone(&entries.main))));
        }
        order
    };
    let turns = EffectTurns::now(state, &used.all).await;
    let mut cameras = Vec::with_capacity(order.len());
    for (key, slot) in order {
        let view = match slot {
            Some(slot) => Some(camera_entry_view(&slot).await),
            None => None,
        };
        let entries = state.cameras.lock();
        let is_iphone = entries.iphones.contains(&key.id);
        let (camera_state, reason) = view
            .as_ref()
            .map_or((PoolCameraState::Closed, None), |view| {
                camera_state(is_iphone, view)
            });
        let opening = entries
            .beside(&key.id)
            .is_some_and(|beside| beside.reopen.opening && beside.reopen.failures <= 1);
        let (camera_state, reason) = if opening && camera_state != PoolCameraState::Running {
            (PoolCameraState::Starting, None)
        } else {
            (camera_state, reason)
        };
        let kept_off =
            turns.keep_off(&entries, &key) && !view.as_ref().is_some_and(|view| view.busy);
        let (camera_state, reason) = if kept_off && !opening {
            let limit = turns.limit as u32;
            let reason = PoolCameraReason::BackgroundLimit { limit };
            (PoolCameraState::Closed, Some(reason))
        } else {
            (camera_state, reason)
        };
        let turned_off = entries.camera_off && camera_state == PoolCameraState::Closed;
        let reason = if turned_off {
            Some(PoolCameraReason::CameraOff)
        } else {
            reason
        };
        #[cfg(debug_assertions)]
        let (camera_state, reason) = entries
            .forced
            .get(&key.id)
            .cloned()
            .unwrap_or((camera_state, reason));
        cameras.push(PoolCameraStatus {
            name: entries
                .names
                .get(&key.id)
                .filter(|name| !name.is_empty())
                .cloned(),
            mode: view
                .as_ref()
                .filter(|_| camera_state == PoolCameraState::Running)
                .and_then(running_mode),
            full_mode: bandwidth_full_mode_for_status(view.as_ref(), reason.as_ref()),
            background_limit: turns.full_for(&entries, &key),
            state: camera_state,
            reason,
            main: entries.main_is(&key),
            ready: entries.is_ready(&key),
            on_stream: used
                .on_air
                .iter()
                .any(|id| entries.same_camera(id, &key.id)),
            held_ms: entries
                .hold_for(&key.id)
                .map_or(0, |hold| hold.as_millis() as u32),
            too_slow: entries.is_too_slow(&key.id),
            camera_id: key.id,
        });
    }
    learn_names(state, &cameras);
    cameras
}

/// Names come from the device list, once per camera, off this path: one list
/// takes over a second on a Mac.
fn learn_names(state: &AppState, cameras: &[PoolCameraStatus]) {
    let unknown: Vec<String> = cameras
        .iter()
        .filter(|camera| camera.name.is_none())
        .map(|camera| camera.camera_id.clone())
        .collect();
    let ffmpeg_path = {
        let mut entries = state.cameras.lock();
        if unknown.is_empty() || !entries.keeper_running {
            return;
        }
        let Some((_, ffmpeg_path)) = entries.canvas.clone() else {
            return;
        };
        // Asked for: an id the list does not know keeps its place without one.
        let new: Vec<_> = unknown
            .into_iter()
            .filter(|id| !entries.names.contains_key(id))
            .collect();
        if new.is_empty() {
            return;
        }
        for id in new {
            entries.names.insert(id, String::new());
        }
        ffmpeg_path
    };
    let state = state.clone();
    let runtime = state.clone();
    runtime.spawn_process_task(async move {
        let list = crate::devices::list_devices_shared(&ffmpeg_path).await;
        {
            let mut entries = state.cameras.lock();
            for device in list.devices {
                // The words `list_native_cameras` gives a Continuity Camera.
                if device
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.starts_with("iPhone camera"))
                {
                    entries.iphones.insert(device.id.clone());
                }
                // The list names a twin by its new id; the pool may know the
                // other one.
                for id in device.alternate_id.iter().chain([&device.id]) {
                    if let Some(name) = entries.names.get_mut(id) {
                        name.clone_from(&device.name);
                    }
                }
            }
        }
        state.cameras.wake();
    });
}

fn running_mode(view: &CameraEntryView) -> Option<PoolCameraMode> {
    let status = &view.status;
    Some(PoolCameraMode {
        width: status.actual_width.or(status.width)?,
        height: status.actual_height.or(status.height)?,
        fps: status.source_fps.map_or(status.target_fps, |fps| {
            fps.round().clamp(0.0, 1000.0) as u32
        }),
    })
}

/// Never opened, or closed since. Its status says `DeviceMissing` then, like
/// that of a camera that is gone, but a start that failed names its camera.
fn is_not_open(view: &CameraEntryView) -> bool {
    !view.busy
        && view.status.state == PreviewCameraState::DeviceMissing
        && view.status.camera_id.is_none()
}

/// Plan 279 M4: attach `full_mode` only when a USB bandwidth reason applies.
fn bandwidth_full_mode_for_status(
    view: Option<&CameraEntryView>,
    reason: Option<&PoolCameraReason>,
) -> Option<PoolCameraMode> {
    if matches!(
        reason,
        Some(PoolCameraReason::UsbShared { .. } | PoolCameraReason::UsbFull { .. })
    ) {
        view.and_then(|v| v.bandwidth_full_mode)
    } else {
        None
    }
}

/// Pure: a camera's state and reason from what its entry says.
fn camera_state(
    is_iphone: bool,
    view: &CameraEntryView,
) -> (PoolCameraState, Option<PoolCameraReason>) {
    if view.lent_to_talk_show {
        return (
            PoolCameraState::Closed,
            Some(PoolCameraReason::LentToTalkShow),
        );
    }
    if view.unplugged {
        return (PoolCameraState::Paused, Some(PoolCameraReason::Unplugged));
    }
    if is_not_open(view) {
        return (PoolCameraState::Closed, None);
    }
    match view.status.state {
        PreviewCameraState::Starting => (PoolCameraState::Starting, None),
        PreviewCameraState::Live => match view.frame_age {
            Some(age) if age < STALLED_AFTER => {
                (PoolCameraState::Running, view.bandwidth_reason.clone())
            }
            None if view.status.no_video != Some(true) => (PoolCameraState::Starting, None),
            _ => (
                PoolCameraState::Paused,
                Some(PoolCameraReason::Stalled {
                    continuity: is_iphone,
                }),
            ),
        },
        PreviewCameraState::PermissionNeeded => {
            (PoolCameraState::Failed, Some(PoolCameraReason::Permission))
        }
        PreviewCameraState::DeviceMissing => {
            (PoolCameraState::Failed, Some(PoolCameraReason::Unplugged))
        }
        PreviewCameraState::Failed => (
            PoolCameraState::Failed,
            Some(
                view.bandwidth_reason
                    .clone()
                    .unwrap_or_else(|| failure_reason(view.status.message.as_deref())),
            ),
        ),
        PreviewCameraState::Disconnected => (PoolCameraState::Closed, None),
    }
}

/// Pure: what a failed start says. Linux answers `EBUSY` and a DirectShow
/// graph names the device in use; anything else keeps the system's words.
fn failure_reason(message: Option<&str>) -> PoolCameraReason {
    let lower = message.unwrap_or_default().to_ascii_lowercase();
    if [
        "device or resource busy",
        "already in use",
        "in use by another",
    ]
    .iter()
    .any(|words| lower.contains(words))
    {
        return PoolCameraReason::InUse;
    }
    PoolCameraReason::Failed {
        detail: message.map(ToString::to_string),
    }
}

/// `test.cameras.forceState` (debug builds, smoke RPC only): what the status
/// says about a camera, so the app's lines can be seen without breaking a real
/// one. `None` lifts it. The camera itself keeps running, and a cut to it is
/// refused as the state says.
#[cfg(debug_assertions)]
pub async fn force_state(
    state: &AppState,
    camera_id: String,
    forced: Option<(PoolCameraState, Option<PoolCameraReason>)>,
) -> CamerasStatus {
    {
        let mut entries = state.cameras.lock();
        match forced {
            Some(forced) => entries.forced.insert(camera_id, forced),
            None => entries.forced.remove(&camera_id),
        };
    }
    cameras_status(state).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_fixture::numbered_fixture_device_id;
    // The public command answers at admission on Windows, before the camera
    // runs. These tests need a running one, on every system.
    use crate::preview_camera::start_preview_camera_and_wait as start_preview_camera;
    use crate::preview_camera::{
        begin_preview_camera_stop, preview_camera_status, test_camera_generation,
    };
    use crate::protocol::VideoPreset;

    fn test_state() -> AppState {
        let (events, _) = tokio::sync::broadcast::channel(256);
        AppState::new(
            "camera-pool-test-token".to_string(),
            1234,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        )
    }

    fn video() -> VideoSettings {
        VideoSettings {
            preset: VideoPreset::Custom,
            width: 320,
            height: 180,
            fps: 30,
            bitrate_kbps: 1000,
        }
    }

    fn ready(numbers: &[usize]) -> CamerasReadySetParams {
        CamerasReadySetParams {
            cameras: numbers
                .iter()
                .map(|number| ReadyCamera {
                    camera_id: numbered_fixture_device_id(*number),
                    ..ReadyCamera::default()
                })
                .collect(),
            video: video(),
            ffmpeg_path: Some("ffmpeg".to_string()),
            camera_off: false,
        }
    }

    fn show(number: usize) -> PreviewCameraStartParams {
        PreviewCameraStartParams {
            sources: SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: Some(numbered_fixture_device_id(number)),
                microphone_id: None,
                test_pattern: false,
            },
            layout: default_layout_settings(),
            video: video(),
            ffmpeg_path: Some("ffmpeg".to_string()),
        }
    }

    fn key(number: usize) -> SourceKey {
        SourceKey::camera(numbered_fixture_device_id(number))
    }

    fn entry(state: &AppState, number: usize) -> PreviewCameraSlot {
        state
            .cameras
            .entry_showing(Some(&numbered_fixture_device_id(number)))
    }

    async fn wait_for(
        state: &AppState,
        what: &str,
        done: impl Fn(&CamerasStatus) -> bool,
    ) -> CamerasStatus {
        for _ in 0..200 {
            let status = cameras_status(state).await;
            if done(&status) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{what}: {:?}", cameras_status(state).await);
    }

    fn running(status: &CamerasStatus) -> usize {
        status
            .cameras
            .iter()
            .filter(|camera| camera.state == PoolCameraState::Running)
            .count()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_ready_list_opens_every_camera_in_its_order() {
        let state = test_state();
        let status = set_ready_cameras(&state, ready(&[3, 1, 4, 2]))
            .await
            .unwrap();
        assert_eq!(status.cameras.len(), 4);
        let status = wait_for(&state, "four cameras running", |s| running(s) == 4).await;
        assert_eq!(
            status
                .cameras
                .iter()
                .map(|camera| camera.camera_id.clone())
                .collect::<Vec<_>>(),
            [3, 1, 4, 2].map(numbered_fixture_device_id)
        );
        for camera in &status.cameras {
            assert!(camera.ready && !camera.main && !camera.on_stream);
            let mode = camera.mode.expect("a running camera names its mode");
            assert_eq!((mode.width, mode.height), (320, 180));
        }
        // None of them is the app's preview camera.
        assert_eq!(preview_camera_status(&state).await.camera_id, None);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    /// Plan 279 M8: `(number, delay, trim)` of each ready camera.
    fn timed(cameras: &[(usize, i32, i32)]) -> CamerasReadySetParams {
        let mut params = ready(&cameras.iter().map(|(n, ..)| *n).collect::<Vec<_>>());
        for (camera, (_, delay_ms, trim_ms)) in params.cameras.iter_mut().zip(cameras) {
            camera.delay_ms = Some(*delay_ms);
            camera.trim_ms = *trim_ms;
        }
        params
    }

    fn holds(status: &CamerasStatus) -> Vec<u32> {
        status.cameras.iter().map(|camera| camera.held_ms).collect()
    }

    fn too_slow(status: &CamerasStatus) -> Vec<bool> {
        status
            .cameras
            .iter()
            .map(|camera| camera.too_slow)
            .collect()
    }

    /// The age of the frame an output gets now, in ms.
    async fn shown_age(state: &AppState, number: usize) -> u128 {
        let id = numbered_fixture_device_id(number);
        let source = crate::preview_camera::camera_frame_source_showing(state, Some(&id)).await;
        let (frame, _) = source.unwrap().latest_frame_blocking().unwrap();
        frame.captured_at.elapsed().as_millis()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn faster_cameras_are_shown_as_late_as_the_slowest() {
        let state = test_state();
        let cameras = [(1, 40, 0), (2, 160, 0), (3, 900, 0)];
        set_ready_cameras(&state, timed(&cameras)).await.unwrap();
        let status = wait_for(&state, "three running", |s| running(s) == 3).await;
        assert_eq!(holds(&status), [120, 0, 0]);
        assert_eq!(too_slow(&status), [false, false, true]);
        for _ in 0..30 {
            // The rule: never a frame newer than the delay allows.
            assert!(shown_age(&state, 1).await >= 120);
            tokio::time::sleep(Duration::from_millis(7)).await;
        }
        // The slowest one waits for nobody. A busy computer makes its frames
        // late too, so more than one look: held back, no look would pass.
        let mut fresh = false;
        for _ in 0..200 {
            fresh = shown_age(&state, 2).await < 120;
            if fresh {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(fresh, "the slowest camera is held back");
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    /// They are on by default and run whenever nothing else does.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn clips_alone_never_keep_the_cameras_on_an_old_clock() {
        let state = test_state();
        let mut audio = crate::protocol::AudioSettings::default();
        let cameras = [(1, 40, 0), (2, 160, 0)];
        set_ready_cameras(&state, timed(&cameras)).await.unwrap();
        let clips = state.cameras.start_session_clock(&state, true).await;
        clips.move_microphone(&mut audio);
        assert_eq!(audio.microphone_sync_offset_ms, 160);
        // A check that found other times, and a camera slower than both.
        let cameras = [(1, 90, 0), (2, 160, 0), (3, 200, 0)];
        let status = set_ready_cameras(&state, timed(&cameras)).await.unwrap();
        assert_eq!(holds(&status), [110, 40, 0]);
        assert_eq!(too_slow(&status), [false; 3]);
        drop(clips);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_session_keeps_the_clock_it_started_with() {
        let state = test_state();
        let mut audio = crate::protocol::AudioSettings {
            microphone_sync_offset_ms: -30,
            ..Default::default()
        };
        // One clock needs two cameras: the streamer's own offset stands.
        set_ready_cameras(&state, timed(&[(1, 40, 0)]))
            .await
            .unwrap();
        let alone = state.cameras.start_session_clock(&state, false).await;
        alone.move_microphone(&mut audio);
        assert_eq!(audio.microphone_sync_offset_ms, -30);
        let cameras = [(1, 40, 0), (2, 160, 0)];
        let status = set_ready_cameras(&state, timed(&cameras)).await.unwrap();
        assert_eq!(holds(&status), [0, 0]);
        drop(alone);
        assert_eq!(holds(&cameras_status(&state).await), [120, 0]);

        let session = state.cameras.start_session_clock(&state, false).await;
        session.move_microphone(&mut audio);
        assert_eq!(audio.microphone_sync_offset_ms, 160);
        // A new check, a new trim and a camera opened during the session.
        let cameras = [(1, 90, 0), (2, 160, -20), (3, 100, 0), (4, 200, 0)];
        let status = set_ready_cameras(&state, timed(&cameras)).await.unwrap();
        assert_eq!(holds(&status), [120, 0, 60, 0]);
        // The last one is slower than the clock that runs, and says so.
        assert_eq!(too_slow(&status), [false, false, false, true]);
        drop(session);
        let status = cameras_status(&state).await;
        assert_eq!(holds(&status), [110, 20, 100, 0]);
        assert_eq!(too_slow(&status), [false; 4]);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_held_camera_is_starting_until_an_output_can_show_it() {
        let state = test_state();
        let cameras = [(1, 0, 0), (2, 250, 0)];
        set_ready_cameras(&state, timed(&cameras)).await.unwrap();
        let camera = entry(&state, 1);
        let mut waited = false;
        loop {
            let view = camera_entry_view(&camera).await;
            if view.frame_age.is_some() {
                break;
            }
            waited |= view.status.state == PreviewCameraState::Live;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(waited && shown_age(&state, 1).await >= 250);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn closing_one_camera_never_disturbs_the_one_on_air() {
        // Rule 1: opening, failing or closing camera B never restarts, stalls
        // or re-times camera A, and never calls off A's recovery.
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        let on_air = entry(&state, 1);
        assert!(state.cameras.is_main(&on_air));
        let generation = test_camera_generation(&on_air).await;
        let recovery = state.capture_recovery_camera_mutation_epoch();
        // A busy computer makes the fixture slow too, so the camera is held to
        // its own pace: how long its newest picture got to be, in one second.
        let oldest_picture = async || {
            let (started, mut oldest) = (Instant::now(), Duration::ZERO);
            while started.elapsed() < Duration::from_secs(1) {
                let age = camera_entry_view(&on_air).await.frame_age.unwrap();
                oldest = oldest.max(age);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            oldest
        };
        let usual = oldest_picture().await;
        let (before, closed_at) = (camera_entry_view(&on_air).await, Instant::now());

        close_ready_camera(&state, &entry(&state, 2)).await;
        let oldest = oldest_picture().await;

        assert_eq!(test_camera_generation(&on_air).await, generation);
        assert_eq!(state.capture_recovery_camera_mutation_epoch(), recovery);
        let after = camera_entry_view(&on_air).await;
        assert_eq!(after.status.state, PreviewCameraState::Live);
        assert!(
            oldest < (usual * 3).max(Duration::from_millis(350)),
            "a picture stood for {oldest:?}, before the close for {usual:?}"
        );
        let frames = after.status.frames_captured - before.status.frames_captured;
        let per_second = frames as f64 / closed_at.elapsed().as_secs_f64();
        assert!(
            (1.0..=45.0).contains(&per_second),
            "{per_second} frames in a second"
        );
        // The one that closed is in the list, so it comes back.
        wait_for(&state, "camera 2 back", |s| running(s) == 2).await;
        assert_eq!(test_camera_generation(&on_air).await, generation);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_ready_camera_outlives_a_scene_without_it_and_an_iso_reconcile() {
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        let camera = entry(&state, 1);
        let generation = test_camera_generation(&camera).await;

        // The scene shows no camera: the app stops its preview camera.
        let stop = begin_preview_camera_stop(&state).await;
        crate::preview_camera::finish_preview_camera_stop(stop).await;
        assert_eq!(preview_camera_status(&state).await.camera_id, None);
        crate::live_layout::reconcile_source_iso_capture_demand(&state).await;
        tokio::time::sleep(LEFT_SCENE_GRACE * 2 + KEEPER_TICK).await;
        assert!(Arc::ptr_eq(&camera, &entry(&state, 1)));
        assert_eq!(test_camera_generation(&camera).await, generation);

        // Back in a scene, it is the same running session.
        let status = start_preview_camera(state.clone(), show(1)).await;
        assert_eq!(status.state, PreviewCameraState::Live);
        assert!(state.cameras.is_main(&camera));
        assert_eq!(test_camera_generation(&camera).await, generation);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_scene_that_names_another_ready_camera_restarts_neither() {
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        let (first, second) = (entry(&state, 1), entry(&state, 2));
        let generations = (
            test_camera_generation(&first).await,
            test_camera_generation(&second).await,
        );
        let started = Instant::now();
        let status = start_preview_camera(state.clone(), show(2)).await;
        assert_eq!(status.camera_id, Some(numbered_fixture_device_id(2)));
        assert_eq!(status.state, PreviewCameraState::Live);
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(state.cameras.is_main(&second));
        assert_eq!(
            generations,
            (
                test_camera_generation(&first).await,
                test_camera_generation(&second).await
            )
        );
        let status = wait_for(&state, "both still running", |s| running(s) == 2).await;
        assert_eq!(
            status
                .cameras
                .iter()
                .map(|camera| camera.main)
                .collect::<Vec<_>>(),
            [false, true]
        );
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_strip_gets_each_cameras_own_picture_and_never_another_ones() {
        use crate::preview_bmp::{LatestPreviewBmpPoll, PreviewBmpCursor};
        use crate::preview_camera::latest_camera_picture;

        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        // One camera, and no list: an id that is not open has no picture.
        let missing = numbered_fixture_device_id(3);
        assert!(
            latest_camera_picture(&state, &missing, None, None)
                .await
                .is_none()
        );
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;

        let mut pictures = Vec::new();
        for number in [1, 2] {
            let id = numbered_fixture_device_id(number);
            let poll = latest_camera_picture(&state, &id, Some(80), None).await;
            let Some(LatestPreviewBmpPoll::Frame(picture)) = poll else {
                panic!("camera {number} has no picture");
            };
            assert_eq!((picture.width, picture.height), (80, 45));
            pictures.push(picture);
        }
        assert_ne!(pictures[0].generation, pictures[1].generation);
        // The 54-byte header is the same; the plain colour of the first rows
        // is each camera's own.
        assert_ne!(pictures[0].bytes[..200], pictures[1].bytes[..200]);
        assert!(
            latest_camera_picture(&state, &missing, None, None)
                .await
                .is_none()
        );
        // A cursor from one camera never says "unchanged" for the other.
        let cursor = PreviewBmpCursor {
            generation: pictures[0].generation.clone(),
            sequence: u64::MAX,
        };
        let second = numbered_fixture_device_id(2);
        assert!(matches!(
            latest_camera_picture(&state, &second, None, Some(cursor)).await,
            Some(LatestPreviewBmpPoll::Frame(_))
        ));
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    /// The last guard's ground has its frame's number. A strip that already
    /// shows that very frame is told to change, or it would go on showing it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_strip_never_keeps_the_picture_the_last_guard_took_away() {
        use crate::preview_bmp::{LatestPreviewBmpPoll, PreviewBmpCursor};
        use crate::preview_camera::effect_stage::NEUTRAL_GROUND_BGRA;
        use crate::preview_camera::latest_camera_picture;

        let state = test_state();
        state.cameras.test_run_effects_here();
        start_preview_camera(state.clone(), show(1)).await;
        runs_again(&state, 1, None).await;
        let id = numbered_fixture_device_id(1);
        let is_ground = |bytes: &[u8]| {
            let (pixels, _) = bytes[54..].as_chunks::<4>();
            pixels.iter().all(|pixel| *pixel == NEUTRAL_GROUND_BGRA)
        };
        let mut layout = default_layout_settings();
        // The camera's next frame may come between the two requests, so more
        // than once.
        for round in 0..20 {
            layout.camera_background = None;
            state.cameras.note_background(&id, &layout);
            let poll = latest_camera_picture(&state, &id, Some(80), None).await;
            let Some(LatestPreviewBmpPoll::Frame(shown)) = poll else {
                panic!("round {round}: no picture");
            };
            assert!(!is_ground(&shown.bytes), "round {round}");
            // Only the word: nothing tells the running effect stage.
            layout.camera_background = Some(blur());
            state.cameras.note_background(&id, &layout);
            let cursor = PreviewBmpCursor {
                generation: shown.generation,
                sequence: shown.sequence,
            };
            let poll = latest_camera_picture(&state, &id, Some(80), Some(cursor)).await;
            let Some(LatestPreviewBmpPoll::Frame(shown)) = poll else {
                panic!("round {round}: the strip keeps the room");
            };
            assert!(is_ground(&shown.bytes), "round {round}");
        }
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_camera_taken_off_the_list_is_closed_and_the_main_one_stays() {
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        let generation = test_camera_generation(&entry(&state, 1)).await;
        set_ready_cameras(&state, ready(&[])).await.unwrap();
        for _ in 0..200 {
            if state.cameras.entries().len() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(state.cameras.entries().len(), 1, "camera 2 is closed");
        let status = cameras_status(&state).await;
        assert_eq!(status.cameras.len(), 1);
        assert!(status.cameras[0].main && !status.cameras[0].ready);
        assert_eq!(test_camera_generation(&entry(&state, 1)).await, generation);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test]
    async fn a_start_never_takes_the_device_of_a_ready_camera() {
        let pool = CameraPool::default();
        let main = pool.main();
        {
            let mut entries = pool.lock();
            entries.main_key = Some(key(1));
        }
        // With a pool of one, another camera takes the main entry over.
        assert!(Arc::ptr_eq(&main, &pool.entry_for_start(&key(2))));
        assert!(Arc::ptr_eq(
            &main,
            &pool.entry_for_start(&SourceKey::camera(crate::srt_camera::SRT_CAMERA_ID))
        ));
        pool.lock().ready = vec![key(1)];
        assert!(Arc::ptr_eq(&main, &pool.entry_for_start(&key(1))));
        let other = pool.entry_for_start(&key(2));
        assert!(!Arc::ptr_eq(&main, &other));
        // Asking does not change the main camera.
        assert!(pool.is_main(&main));
        // The next start of that camera, and the ready list, find its entry.
        assert!(Arc::ptr_eq(&other, &pool.entry_for_start(&key(2))));
        pool.lock().ready.push(key(2));
        assert!(Arc::ptr_eq(&other, &pool.entry_for_start(&key(2))));
        assert_eq!(pool.entries().len(), 2, "no second entry for a device");

        // The SRT Camera opens beside a local camera like any other.
        let srt = SourceKey::camera(crate::srt_camera::SRT_CAMERA_ID);
        let srt_entry = pool.entry_for_start(&srt);
        move_main(&mut pool.lock(), &srt_entry, &srt);
        assert!(pool.is_main(&srt_entry));
        assert!(pool.holds(&srt, &srt_entry) && pool.holds(&key(1), &main));
        assert_eq!(pool.entries().len(), 3);
    }

    #[tokio::test]
    async fn an_entry_whose_start_came_to_nothing_is_dropped_but_never_under_a_start() {
        let pool = CameraPool::default();
        {
            let mut entries = pool.lock();
            entries.main_key = Some(key(1));
            entries.ready = vec![key(1)];
        }
        let (entry, starting) = pool.lock_for_start(&key(2)).await;
        pool.drop_idle(&key(2), &entry);
        assert!(pool.holds(&key(2), &entry), "a start holds it");
        drop(starting);
        pool.lock().ready.push(key(2));
        pool.drop_idle(&key(2), &entry);
        assert!(pool.holds(&key(2), &entry), "it is in the ready list now");
        pool.lock().ready.pop();
        pool.drop_idle(&key(2), &entry);
        assert_eq!(pool.entries().len(), 1);
    }

    #[tokio::test]
    async fn the_keeper_waits_longer_between_tries_for_the_main_camera_too() {
        // In the list, in no scene, and it can't be opened.
        let state = test_state();
        let broken = SourceKey::camera("camera:not-a-camera".to_string());
        {
            let mut entries = state.cameras.lock();
            entries.main_key = Some(broken.clone());
            entries.ready = vec![broken];
            entries.canvas = Some((video(), "ffmpeg".to_string()));
        }
        for _ in 0..200 {
            open_and_close(&state, &Default::default()).await;
            tokio::time::sleep(Duration::from_millis(1)).await;
            if !state.cameras.lock().main_reopen.opening {
                break;
            }
        }
        let main = camera_entry_view(&state.cameras.main()).await;
        assert_eq!(main.status.state, PreviewCameraState::DeviceMissing);
        for _ in 0..20 {
            open_and_close(&state, &Default::default()).await;
        }
        let entries = state.cameras.lock();
        assert_eq!(entries.main_reopen.failures, 1, "one try, then a pause");
        assert!(entries.main_reopen.retry_at.is_some());
    }

    /// Camera Off closes the ready cameras too and keeps the list. One on air
    /// stays: the app may have said Off before the scene let it go.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn camera_off_closes_the_ready_cameras_and_keeps_the_list() {
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        let stop = begin_preview_camera_stop(&state).await;
        crate::preview_camera::finish_preview_camera_stop(stop).await;

        let mut off = ready(&[1, 2]);
        off.camera_off = true;
        set_ready_cameras(&state, off).await.unwrap();
        let is_off = |status: &CamerasStatus, number| {
            let camera = of(status, number);
            camera.ready
                && camera.state == PoolCameraState::Closed
                && camera.reason == Some(PoolCameraReason::CameraOff)
        };
        wait_for(&state, "both off", |s| is_off(s, 1) && is_off(s, 2)).await;
        tokio::time::sleep(KEEPER_TICK * 3).await;
        let status = cameras_status(&state).await;
        assert!(is_off(&status, 1) && is_off(&status, 2), "{status:?}");

        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both back", |s| running(s) == 2).await;
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_camera_that_goes_on_air_as_it_is_closed_stays_open() {
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        let second = entry(&state, 2);
        let generation = test_camera_generation(&second).await;
        let held = second.lock().await;
        let closing = tokio::spawn({
            let (state, second) = (state.clone(), Arc::clone(&second));
            async move { close_ready_camera(&state, &second).await }
        });
        // The close is waiting for the entry when the camera goes on air.
        tokio::time::sleep(Duration::from_millis(50)).await;
        move_main(&mut state.cameras.lock(), &second, &key(2));
        drop(held);
        closing.await.unwrap();
        assert_eq!(test_camera_generation(&second).await, generation);
        assert!(camera_entry_view(&second).await.active);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_effect_in_the_ready_list_reaches_the_main_camera_at_once() {
        // No scene shows it, so no layout commit brings the effect.
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        let main = state.cameras.main();
        assert!(crate::preview_camera::test_raw_frames_reach_consumers(&main).await);
        let mut list = ready(&[1]);
        list.cameras[0].background = Some(blur());
        set_ready_cameras(&state, list).await.unwrap();
        assert!(state.cameras.is_main(&main));
        assert!(!crate::preview_camera::test_raw_frames_reach_consumers(&main).await);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    fn blur() -> CameraBackground {
        CameraBackground {
            mode: CameraBackgroundMode::Blur,
            blur_pct: 70,
            edges: crate::protocol::CameraBackgroundEdges::Balanced,
            asset_id: None,
            key: None,
        }
    }

    /// The ready list with a blur on each of `blurred`.
    fn ready_with_blur(numbers: &[usize], blurred: &[usize]) -> CamerasReadySetParams {
        let mut list = ready(numbers);
        for (number, camera) in numbers.iter().zip(&mut list.cameras) {
            camera.background = blurred.contains(number).then(blur);
        }
        list
    }

    fn show_with_blur(number: usize) -> PreviewCameraStartParams {
        let mut params = show(number);
        params.layout.camera_background = Some(blur());
        params
    }

    fn of(status: &CamerasStatus, number: usize) -> &PoolCameraStatus {
        let id = numbered_fixture_device_id(number);
        status
            .cameras
            .iter()
            .find(|camera| camera.camera_id == id)
            .expect("the camera has a status")
    }

    fn is_kept_off(status: &CamerasStatus, number: usize, limit: u32) -> bool {
        let camera = of(status, number);
        camera.state == PoolCameraState::Closed
            && camera.reason == Some(PoolCameraReason::BackgroundLimit { limit })
    }

    #[test]
    fn the_main_camera_keeps_its_effect_and_nobody_loses_one_to_a_later_camera() {
        use EffectClaim::{Failing, Main, OnAir, Open, Waiting};
        let run = |claims: &[Option<EffectClaim>], limit| effects_that_run(claims, limit);
        assert_eq!(
            run(&[Some(Waiting), Some(Waiting)], 1),
            [true, false],
            "the list's order"
        );
        assert_eq!(run(&[Some(Waiting), Some(Open)], 1), [false, true]);
        assert_eq!(run(&[Some(Open), Some(Main)], 1), [false, true]);
        assert_eq!(
            run(&[Some(Open), Some(OnAir), Some(Main)], 2),
            [false, true, true]
        );
        assert_eq!(run(&[Some(Failing), Some(Waiting)], 1), [false, true]);
        assert_eq!(run(&[None, Some(Failing), None], 1), [false, true, false]);
        assert_eq!(run(&[], 1), [false; 0]);
    }

    #[test]
    fn a_green_screen_is_no_effect() {
        let picked = |mode| is_effect(Some(&CameraBackground { mode, ..blur() }));
        assert!(picked(CameraBackgroundMode::Blur) && picked(CameraBackgroundMode::Image));
        assert!(!picked(CameraBackgroundMode::Green) && !picked(CameraBackgroundMode::Off));
        assert!(!is_effect(None));
    }

    /// Where no effect runs, one saved on a Mac or by an older version keeps no
    /// camera off: it opens and shows its cover, never the room.
    #[cfg(not(target_os = "macos"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn without_effects_on_this_system_no_camera_is_kept_off() {
        let state = test_state();
        set_ready_cameras(&state, ready_with_blur(&[1, 2, 3], &[1, 2, 3]))
            .await
            .unwrap();
        let status = wait_for(&state, "all running", |s| running(s) == 3).await;
        for number in [1, 2, 3] {
            assert_eq!(of(&status, number).background_limit, None);
            let camera = entry(&state, number);
            assert!(!crate::preview_camera::test_raw_frames_reach_consumers(&camera).await);
        }
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_camera_over_the_limit_stays_off_and_never_shows_the_room() {
        let state = test_state();
        state.cameras.lock().max_effects = 1;
        start_preview_camera(state.clone(), show_with_blur(1)).await;
        set_ready_cameras(&state, ready_with_blur(&[1, 2, 3], &[1, 2]))
            .await
            .unwrap();
        let status = wait_for(&state, "cameras 1 and 3 running", |s| running(s) == 2).await;
        assert!(is_kept_off(&status, 2, 1), "{status:?}");
        // Its Background tiles are off, and so are those of the plain camera.
        let limits = [1, 2, 3].map(|number| of(&status, number).background_limit);
        assert_eq!(limits, [None, Some(1), Some(1)]);

        // It is not opened later either, and has no picture anywhere: not in
        // the strip, not by a cut, not in a scene that names it.
        tokio::time::sleep(KEEPER_TICK * 2).await;
        let second = numbered_fixture_device_id(2);
        assert_eq!(test_camera_generation(&entry(&state, 2)).await, None);
        assert!(
            crate::preview_camera::latest_camera_picture(&state, &second, None, None)
                .await
                .is_none()
        );
        assert_eq!(
            state.cameras.running_entry(&second).await.err(),
            Some(CameraCutRefusal::NotReady)
        );
        let mut scene = show_with_blur(1);
        scene.sources.cameras = vec![second.clone(), numbered_fixture_device_id(3)];
        let _ = keep_running_cameras(&state, &mut scene.sources, &scene.layout).await;
        assert_eq!(scene.sources.cameras, [numbered_fixture_device_id(3)]);

        // The effect on camera 1 ends: camera 2 opens, with its own.
        let main = state.cameras.main();
        crate::preview_camera::apply_camera_background(
            &state,
            Some(&numbered_fixture_device_id(1)),
            &show(1).layout,
        )
        .await;
        assert!(crate::preview_camera::test_raw_frames_reach_consumers(&main).await);
        let status = wait_for(&state, "camera 2 running", |s| running(s) == 3).await;
        assert!(!crate::preview_camera::test_raw_frames_reach_consumers(&entry(&state, 2)).await);
        let limits = [1, 2, 3].map(|number| of(&status, number).background_limit);
        assert_eq!(limits, [Some(1), None, Some(1)]);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_running_camera_given_an_effect_over_the_limit_is_covered_then_closed() {
        let state = test_state();
        state.cameras.lock().max_effects = 1;
        start_preview_camera(state.clone(), show_with_blur(1)).await;
        set_ready_cameras(&state, ready_with_blur(&[1, 2], &[1]))
            .await
            .unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        let second = entry(&state, 2);
        assert!(crate::preview_camera::test_raw_frames_reach_consumers(&second).await);
        state
            .cameras
            .lock()
            .beside
            .get_mut(&key(2))
            .unwrap()
            .left_scene_at = Instant::now();
        set_ready_cameras(&state, ready_with_blur(&[1, 2], &[1, 2]))
            .await
            .unwrap();
        // No frame of the room from here on, though it still runs.
        assert!(camera_entry_view(&second).await.active);
        assert!(!crate::preview_camera::test_raw_frames_reach_consumers(&second).await);
        let status = wait_for(&state, "camera 2 off", |s| is_kept_off(s, 2, 1)).await;
        assert_eq!(running(&status), 1);
        // Without the effect it is an ordinary camera again.
        set_ready_cameras(&state, ready_with_blur(&[1, 2], &[1]))
            .await
            .unwrap();
        wait_for(&state, "both running again", |s| running(s) == 2).await;
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    async fn shows_its_room(state: &AppState, number: usize) -> bool {
        crate::preview_camera::test_raw_frames_reach_consumers(&entry(state, number)).await
    }

    /// The app's word about camera `number`, as a layout of its own brings it.
    async fn say(state: &AppState, number: usize, background: Option<CameraBackground>) {
        let id = numbered_fixture_device_id(number);
        let mut layout = default_layout_settings();
        layout.camera_background = background;
        crate::preview_camera::apply_camera_background(state, Some(&id), &layout).await;
    }

    /// Waits for the session that follows `before`, and for whatever started it
    /// to be done: a reconnect ends by revoking a recovery's admission, a
    /// moment after its camera is live.
    async fn runs_again(state: &AppState, number: usize, before: Option<u64>) {
        for _ in 0..400 {
            let camera = entry(state, number);
            let now = test_camera_generation(&camera).await;
            let view = camera_entry_view(&camera).await;
            if now.is_some()
                && now != before
                && view.status.state == PreviewCameraState::Live
                && view.active
                && !state
                    .lock_capture_recovery_admission_gate()
                    .explicit_camera_mutation_is_active()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("camera {number} never came back");
    }

    /// Unplugged, then plugged in again.
    async fn reconnect(state: &AppState, number: usize) {
        let camera = entry(state, number);
        let before = test_camera_generation(&camera).await;
        let unique_id = camera.lock().await.status.device_unique_id.clone();
        for connected in [false, true] {
            let event = crate::device_watch::CameraConnectionEvent {
                unique_id: unique_id.clone().expect("a running camera's device"),
                alternate_unique_id: None,
                name: "Fixture".into(),
                connected,
                timestamp: String::new(),
                device_type: String::new(),
                transport: 0,
            };
            crate::preview_camera::camera_connection_changed(state, &event).await;
        }
        runs_again(state, number, before).await;
    }

    /// The recovery's restart of the main camera. Like the app's, it is let in
    /// only once no change of the camera is still ending: a reconnect's camera
    /// is Live a moment before the reconnect itself is over.
    async fn recover(state: &AppState) {
        let ending = || {
            state
                .lock_capture_recovery_admission_gate()
                .explicit_camera_mutation_is_active()
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            while ending() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the change before the recovery ends");
        let epoch = 77;
        state.set_capture_recovery_admission_epoch(epoch);
        let snapshot = crate::preview_camera::preview_camera_restart_snapshot(state)
            .await
            .expect("a running camera");
        let before = test_camera_generation(&state.cameras.main()).await;
        let restarted =
            crate::preview_camera::force_restart_preview_camera(state.clone(), &snapshot, epoch)
                .await;
        let crate::preview_camera::PreviewCameraForceRestartResult::Restarted {
            status,
            generation,
        } = restarted
        else {
            panic!("the restart was refused");
        };
        assert_eq!(status.state, PreviewCameraState::Live, "{status:?}");
        assert_ne!(Some(generation), before, "a restart");
        let now = test_camera_generation(&state.cameras.main()).await;
        assert_eq!(now, Some(generation), "and it is the one that runs");
    }

    /// The backend opens it again with a layout it kept, and at another rate.
    async fn reopen(state: &AppState, mut kept: PreviewCameraStartParams, fps: u32) {
        kept.video.fps = fps;
        let before = test_camera_generation(&state.cameras.main()).await;
        let status =
            crate::preview_camera::reopen_preview_camera_and_wait(state.clone(), kept).await;
        assert_eq!(status.state, PreviewCameraState::Live);
        assert_ne!(
            test_camera_generation(&state.cameras.main()).await,
            before,
            "a restart"
        );
    }

    /// Whatever opens a camera again: it has the background the app last gave
    /// it, never the one of its first start, and Off stays Off.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn every_restart_takes_the_background_the_camera_has_now() {
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        assert!(shows_its_room(&state, 1).await);
        say(&state, 1, Some(blur())).await;
        assert!(!shows_its_room(&state, 1).await);
        reconnect(&state, 1).await;
        assert!(!shows_its_room(&state, 1).await, "after a reconnect");
        recover(&state).await;
        assert!(!shows_its_room(&state, 1).await, "after a recovery");
        // A layout read before the blur was turned on.
        reopen(&state, show(1), 15).await;
        assert!(!shows_its_room(&state, 1).await, "after a changed setting");
        reconnect(&state, 1).await;
        assert!(!shows_its_room(&state, 1).await, "and the next reconnect");

        say(&state, 1, None).await;
        assert!(shows_its_room(&state, 1).await, "Off");
        reconnect(&state, 1).await;
        assert!(shows_its_room(&state, 1).await, "Off, after a reconnect");
        recover(&state).await;
        assert!(shows_its_room(&state, 1).await, "Off, after a recovery");
        reopen(&state, show_with_blur(1), 30).await;
        assert!(shows_its_room(&state, 1).await, "an older layout's blur");
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    /// What the first tick of a new scene reads a second camera through while
    /// its entry is held.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_scene_hands_its_second_camera_over_until_something_happens_to_it() {
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        let [first, second] = [1, 2].map(numbered_fixture_device_id);
        let handed = |id: &str| {
            let handle = state.cameras.scene_handle(id)?;
            Some(handle.source_key().unwrap().id.clone())
        };
        let scene = async |cameras: &[&String]| {
            let mut scene = show(1);
            scene.sources.cameras = cameras.iter().map(ToString::to_string).collect();
            let _ = keep_running_cameras(&state, &mut scene.sources, &scene.layout).await;
        };
        assert_eq!(handed(&second), None);
        scene(&[&second]).await;
        assert_eq!(handed(&second), Some(second.clone()));
        assert_eq!(handed(&first), None, "the main one has its own way");
        reconnect(&state, 2).await;
        assert_eq!(handed(&second), None, "never the session before");
        scene(&[&second]).await;
        assert_eq!(handed(&second), Some(second.clone()));
        // The vertical scene, say, that doesn't show it.
        scene(&[]).await;
        assert_eq!(handed(&second), Some(second.clone()), "the program does");
        assert_eq!(state.cameras.lock().scene_handles.len(), 1, "one each");
        set_ready_cameras(&state, ready(&[1])).await.unwrap();
        let kept = async || {
            keep_once(&state).await;
            state.cameras.lock().scene_handles.len()
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            while kept().await > 0 {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("nothing is kept of a closed camera");
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_ready_camera_comes_back_with_the_background_it_has_now() {
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        assert!(shows_its_room(&state, 2).await);
        for (blurred, room) in [(vec![2], false), (vec![], true)] {
            let list = ready_with_blur(&[1, 2], &blurred);
            set_ready_cameras(&state, list).await.unwrap();
            assert_eq!(shows_its_room(&state, 2).await, room);
            reconnect(&state, 2).await;
            assert_eq!(shows_its_room(&state, 2).await, room, "after a reconnect");
            assert!(shows_its_room(&state, 1).await, "the other never had one");
        }
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    /// Which of a layout's, a first start's, a pick's and an unspoken pick's
    /// camera the last guard hides with this background.
    fn hidden_with(pool: &CameraPool, background: Option<CameraBackground>) -> [bool; 4] {
        let plain = default_layout_settings();
        let mut layout = plain.clone();
        layout.camera_background = background.clone();
        pool.note_background("said", &layout);
        pool.look_or("new", &layout);
        pool.note_picked("picked", Some(&PickedCamera { background }));
        pool.note_picked("no word", None);
        ["said", "new", "picked", "no word"].map(|id| pool.look_or(id, &plain).plain.is_hidden())
    }

    #[test]
    fn only_a_named_effect_hides_a_camera() {
        use CameraBackgroundMode::{Blue, Blur, Cutout, Green, Image, Off, Video};
        let hidden = |mode: Option<CameraBackgroundMode>| {
            let pool = CameraPool::default();
            pool.test_run_effects_here();
            hidden_with(&pool, mode.map(|mode| CameraBackground { mode, ..blur() }))
        };
        for mode in [None, Some(Off), Some(Green), Some(Blue)] {
            assert_eq!(hidden(mode), [false; 4], "{mode:?}");
        }
        for mode in [Blur, Image, Video, Cutout] {
            assert_eq!(hidden(Some(mode)), [true, true, true, false], "{mode:?}");
        }
    }

    /// Windows and Linux run no effect: the last guard hides nothing there,
    /// also with a blur in a settings file that came from a Mac.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn where_no_effect_runs_the_last_guard_hides_nothing() {
        for background in [None, Some(blur())] {
            assert_eq!(hidden_with(&CameraPool::default(), background), [false; 4]);
        }
    }

    /// A fresh install, settings of 0.39 and an engine that starts again after
    /// a crash all come without a word about a background.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_camera_without_a_setting_appears_at_once_however_it_starts() {
        let appears = async |state: &AppState, number: usize, how: &str| {
            assert!(shows_its_room(state, number).await, "{how}");
            let id = numbered_fixture_device_id(number);
            let look = state.cameras.look_or(&id, &default_layout_settings());
            assert!(!look.plain.is_hidden(), "{how}");
        };
        // The app's start, as 0.39 wrote it: the layout has no such fields.
        let state = test_state();
        state.cameras.test_run_effects_here();
        let mut old = serde_json::to_value(show(1)).unwrap();
        let layout = old["layout"].as_object_mut().unwrap();
        layout.remove("cameraBackground");
        layout.remove("cameraChromaKeyEdges");
        let old: PreviewCameraStartParams = serde_json::from_value(old).unwrap();
        start_preview_camera(state.clone(), old.clone()).await;
        appears(&state, 1, "the app's start").await;
        // Another one is plugged in, and the list names only its id.
        let list = serde_json::json!({
            "cameras": [{ "cameraId": key(1).id }, { "cameraId": key(2).id }],
            "video": video(),
            "ffmpegPath": "ffmpeg",
        });
        set_ready_cameras(&state, serde_json::from_value(list).unwrap())
            .await
            .unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        appears(&state, 2, "plugged in").await;
        reconnect(&state, 2).await;
        appears(&state, 2, "plugged in again").await;
        recover(&state).await;
        appears(&state, 1, "a recovery").await;
        crate::preview_camera::shutdown_preview_camera(&state).await;

        // A new engine that knows nothing opens it for a session, before the
        // app has sent anything else.
        let state = test_state();
        state.cameras.test_run_effects_here();
        crate::preview_camera::reopen_preview_camera_and_wait(state.clone(), old).await;
        appears(&state, 1, "Record right after launch").await;
        recover(&state).await;
        appears(&state, 1, "and a recovery then").await;
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    /// A camera that has opened and is not the running one yet.
    async fn opened_but_held(state: &AppState) {
        let waiting = &state.cameras.installs.waiting;
        for _ in 0..400 {
            if waiting.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no camera opened");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_blur_turned_on_while_a_camera_opens_is_on_from_its_first_frame() {
        // The main camera, by a layout.
        let state = test_state();
        let held = state.cameras.test_hold_installs().await;
        let start = tokio::spawn(start_preview_camera(state.clone(), show(1)));
        opened_but_held(&state).await;
        say(&state, 1, Some(blur())).await;
        drop(held);
        assert_eq!(start.await.unwrap().state, PreviewCameraState::Live);
        assert!(!shows_its_room(&state, 1).await);

        // A ready one, by the list.
        let held = state.cameras.test_hold_installs().await;
        let list = ready_with_blur(&[1, 2], &[1]);
        set_ready_cameras(&state, list).await.unwrap();
        opened_but_held(&state).await;
        let list = ready_with_blur(&[1, 2], &[1, 2]);
        set_ready_cameras(&state, list).await.unwrap();
        drop(held);
        wait_for(&state, "both running", |s| running(s) == 2).await;
        assert!(!shows_its_room(&state, 2).await);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    /// The same with every effect the computer can take already running: the
    /// camera is closed again, and until then nobody sees its room.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_blur_over_the_limit_while_a_camera_opens_never_shows_its_room() {
        let state = test_state();
        state.cameras.lock().max_effects = 1;
        start_preview_camera(state.clone(), show_with_blur(1)).await;
        let held = state.cameras.test_hold_installs().await;
        let list = ready_with_blur(&[1, 2], &[1]);
        set_ready_cameras(&state, list).await.unwrap();
        opened_but_held(&state).await;
        let list = ready_with_blur(&[1, 2], &[1, 2]);
        set_ready_cameras(&state, list).await.unwrap();
        // The keeper waits, so the camera runs long enough to look at it.
        let keeper = state.cameras.test_hold_keeper().await;
        drop(held);
        let camera = entry(&state, 2);
        for _ in 0..400 {
            if camera_entry_view(&camera).await.active {
                assert!(!crate::preview_camera::test_raw_frames_reach_consumers(&camera).await);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        drop(keeper);
        wait_for(&state, "camera 2 off", |s| is_kept_off(s, 2, 1)).await;
        assert!(!shows_its_room(&state, 1).await);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[test]
    fn a_layout_is_dressed_for_the_camera_it_shows() {
        use crate::protocol::{CameraBackgroundKey, CameraKeyEdges};
        let pool = CameraPool::default();
        let hide_edges = CameraKeyEdges {
            left_pct: 7,
            ..Default::default()
        };
        let green = CameraBackground {
            mode: CameraBackgroundMode::Green,
            key: Some(CameraBackgroundKey {
                similarity_pct: 31,
                smoothness_pct: 12,
                spill_pct: 9,
                hide_edges,
            }),
            ..blur()
        };
        {
            let mut entries = pool.lock();
            entries.note_look("green", Some(&green), false);
            entries.note_look("blurred", Some(&blur()), false);
            entries.note_look("off", None, false);
        }
        let mut layout = default_layout_settings();
        pool.dress("green", &mut layout);
        assert!(layout.camera_chroma_key_enabled);
        assert_eq!(layout.camera_chroma_key_color, "#00FF00");
        assert_eq!(layout.camera_chroma_key_similarity_pct, 31);
        assert_eq!(layout.camera_chroma_key_edges, hide_edges);
        assert_eq!(layout.camera_background, Some(green));
        for (camera, background) in [("off", None), ("blurred", Some(blur()))] {
            let mut next = layout.clone();
            pool.dress(camera, &mut next);
            assert!(!next.camera_chroma_key_enabled, "{camera}");
            assert_eq!(next.camera_background, background);
        }
        // The scene's own key is no camera's.
        layout.camera_background = None;
        pool.dress("off", &mut layout);
        assert!(layout.camera_chroma_key_enabled);
    }

    /// A twin plugged in or out gives a camera another id, while its entry
    /// keeps the one it was opened under.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_limit_knows_a_camera_by_both_its_ids() {
        let state = test_state();
        state.cameras.lock().max_effects = 1;
        start_preview_camera(state.clone(), show_with_blur(1)).await;
        set_ready_cameras(&state, ready_with_blur(&[1, 2], &[1]))
            .await
            .unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        let second = entry(&state, 2);
        state
            .cameras
            .lock()
            .beside
            .get_mut(&key(2))
            .unwrap()
            .left_scene_at = Instant::now();
        // Cameras 1 and 2 are now listed as 3 and 4, and 4 is given an effect.
        state.cameras.test_alias(&key(1).id, &key(3).id);
        state.cameras.test_alias(&key(2).id, &key(4).id);
        set_ready_cameras(&state, ready_with_blur(&[3, 4], &[3, 4]))
            .await
            .unwrap();
        assert!(camera_entry_view(&second).await.active);
        assert!(!crate::preview_camera::test_raw_frames_reach_consumers(&second).await);
        // While it still runs, no scene brings it, by either id.
        for id in [2, 4] {
            let mut scene = show_with_blur(3);
            scene.sources.cameras = vec![numbered_fixture_device_id(id)];
            let _ = keep_running_cameras(&state, &mut scene.sources, &scene.layout).await;
            assert!(scene.sources.cameras.is_empty(), "by id {id}");
        }
        // The keeper closes it, and the main camera keeps its own effect.
        let status = wait_for(&state, "camera 4 off", |s| is_kept_off(s, 4, 1)).await;
        assert!(!camera_entry_view(&second).await.busy);
        assert_eq!(of(&status, 3).state, PoolCameraState::Running);
        assert_eq!(of(&status, 3).background_limit, None);
        assert_eq!(of(&status, 4).background_limit, Some(1));
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    /// Closed, opening or failed: a ready camera keeps its box. One nobody made
    /// ready has none.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_ready_camera_that_does_not_run_keeps_its_box() {
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        let second = numbered_fixture_device_id(2);
        let shown = async |others: &[&str]| {
            let mut scene = show(1);
            scene.sources.cameras = others.iter().map(ToString::to_string).collect();
            let _ = keep_running_cameras(&state, &mut scene.sources, &scene.layout).await;
            scene.sources.cameras
        };
        let asked = ["camera:gone", second.as_str(), second.as_str()];
        let _gone = state.cameras.test_hold_keeper().await;
        close_ready_camera(&state, &entry(&state, 2)).await;
        assert_eq!(shown(&asked).await, [second.as_str()], "closed");
        for camera_state in [
            PoolCameraState::Starting,
            PoolCameraState::Paused,
            PoolCameraState::Failed,
        ] {
            state.cameras.lock().forced = [(second.clone(), (camera_state, None))].into();
            assert_eq!(shown(&asked).await, [second.as_str()], "{camera_state:?}");
        }
        assert!(shown(&["camera:gone"]).await.is_empty());
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_scene_brings_its_main_camera_and_the_other_effect_gives_way() {
        let state = test_state();
        state.cameras.lock().max_effects = 1;
        start_preview_camera(state.clone(), show_with_blur(1)).await;
        set_ready_cameras(&state, ready_with_blur(&[1, 2], &[1, 2]))
            .await
            .unwrap();
        let status = wait_for(&state, "camera 1 running", |s| running(s) == 1).await;
        assert!(is_kept_off(&status, 2, 1));

        // A scene that names camera 2 opens it, and leaves camera 1 out of its
        // second box: two effects would run.
        let mut scene = show_with_blur(2);
        scene.sources.cameras = vec![numbered_fixture_device_id(1)];
        let _ = keep_running_cameras(&state, &mut scene.sources, &scene.layout).await;
        assert!(scene.sources.cameras.is_empty());
        let status = start_preview_camera(state.clone(), scene).await;
        assert_eq!(status.state, PreviewCameraState::Live);
        assert!(!crate::preview_camera::test_raw_frames_reach_consumers(&entry(&state, 2)).await);
        let status = wait_for(&state, "camera 1 off", |s| is_kept_off(s, 1, 1)).await;
        assert!(of(&status, 2).main);
        assert_eq!(of(&status, 2).state, PoolCameraState::Running);

        // Beside a main camera without an effect, camera 1 has room again.
        let mut plain = show(2);
        plain.sources.cameras = vec![numbered_fixture_device_id(1)];
        crate::preview_camera::apply_camera_background(
            &state,
            Some(&numbered_fixture_device_id(2)),
            &plain.layout,
        )
        .await;
        wait_for(&state, "both running", |s| running(s) == 2).await;
        let _ = keep_running_cameras(&state, &mut plain.sources, &plain.layout).await;
        assert_eq!(plain.sources.cameras, [numbered_fixture_device_id(1)]);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_mac_runs_two_effects_and_keeps_a_third_camera_off() {
        let state = test_state();
        state.cameras.lock().max_effects = 2;
        set_ready_cameras(&state, ready_with_blur(&[3, 1, 2], &[1, 2, 3]))
            .await
            .unwrap();
        let status = wait_for(&state, "two running", |s| running(s) == 2).await;
        assert!(
            is_kept_off(&status, 2, 2),
            "the last of the list: {status:?}"
        );
        for number in [1, 3] {
            let camera = entry(&state, number);
            assert!(!crate::preview_camera::test_raw_frames_reach_consumers(&camera).await);
        }
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test]
    async fn the_main_lock_follows_the_main_camera() {
        let pool = CameraPool::default();
        let first = pool.main();
        let held = Arc::clone(&first).lock_owned().await;
        let waiting = tokio::spawn({
            let pool = pool.clone();
            async move { pool.lock_main().await }
        });
        tokio::task::yield_now().await;
        let second = new_entry();
        {
            let mut entries = pool.lock();
            entries.main_key = Some(key(1));
            move_main(&mut entries, &second, &key(2));
        }
        drop(held);
        let guard = waiting.await.unwrap();
        assert!(
            second.try_lock().is_err(),
            "the waiter holds the camera that is the main one now"
        );
        assert!(first.try_lock().is_ok());
        drop(guard);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_twin_plugged_in_never_reopens_the_camera_it_renames() {
        // M1: the running camera is listed under a new id from now on, and the
        // app may send either one.
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        let (first, second) = (entry(&state, 1), entry(&state, 2));
        let generations = [
            test_camera_generation(&first).await,
            test_camera_generation(&second).await,
        ];
        // Cameras 1 and 2 are now listed as 3 and 4.
        state.cameras.lock().aliases = vec![
            (numbered_fixture_device_id(1), numbered_fixture_device_id(3)),
            (numbered_fixture_device_id(2), numbered_fixture_device_id(4)),
        ];
        let status = set_ready_cameras(&state, ready(&[3, 4])).await.unwrap();
        tokio::time::sleep(LEFT_SCENE_GRACE + KEEPER_TICK).await;
        assert_eq!(state.cameras.entries().len(), 2, "no second open");
        assert!(state.cameras.is_main(&first));
        assert!(Arc::ptr_eq(&second, &entry(&state, 4)));
        assert_eq!(
            generations,
            [
                test_camera_generation(&first).await,
                test_camera_generation(&second).await
            ]
        );
        // The strip asks for its pictures by the new ids too.
        for number in [3, 4] {
            let id = numbered_fixture_device_id(number);
            let picture =
                crate::preview_camera::latest_camera_picture(&state, &id, None, None).await;
            assert!(
                matches!(
                    picture,
                    Some(crate::preview_bmp::LatestPreviewBmpPoll::Frame(_))
                ),
                "camera {number} has no picture"
            );
        }
        // The status answers in the ids the app sent.
        assert_eq!(
            status
                .cameras
                .iter()
                .map(|camera| (camera.camera_id.clone(), camera.main, camera.ready))
                .collect::<Vec<_>>(),
            [
                (numbered_fixture_device_id(3), true, true),
                (numbered_fixture_device_id(4), false, true)
            ]
        );
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_scene_shows_its_second_camera_by_the_id_it_runs_under() {
        let state = test_state();
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        // Cameras 1 and 2 are now listed as 3 and 4.
        state.cameras.test_alias(&key(1).id, &key(3).id);
        state.cameras.test_alias(&key(2).id, &key(4).id);

        let options = videorc_protocol::cameras::CameraOptions {
            zoom: 180,
            ..Default::default()
        };
        let place = serde_json::from_value(serde_json::json!({
            "x": 0.1, "y": 0.2, "width": 0.3, "height": 0.4
        }))
        .unwrap();
        let mut layout = default_layout_settings();
        layout.layout_preset = crate::protocol::LayoutPreset::DualSplit;
        layout.camera_options.insert(key(4).id, options.clone());
        layout
            .source_transform_overrides
            .insert(other_camera_source_id(&key(4).id), place);
        let mut sources = show(1).sources;
        let scene_of = |sources: &SourceSelection, layout: &LayoutSettings| {
            crate::scene::scene_from_capture_config(crate::protocol::SceneConfigParams {
                transition_ms: None,
                sources: sources.clone(),
                layout: layout.clone(),
                video: Some(video()),
                background: None,
                protected_overlay_window_ids: Vec::new(),
            })
        };
        // The main camera by its new id, one that never ran, and camera 2
        // twice.
        sources.cameras = vec![key(3).id, "camera:gone".into(), key(4).id, key(2).id];
        let mut scene = {
            let mut asked = sources.clone();
            asked.cameras = vec![key(4).id];
            scene_of(&asked, &layout)
        };

        let renamed = keep_running_cameras(&state, &mut sources, &default_layout_settings()).await;
        renamed.in_layout(&mut layout);
        renamed.in_scene(&mut scene);

        assert_eq!(sources.cameras, [key(2).id]);
        assert_eq!(layout.camera_options.get(&key(2).id), Some(&options));
        assert_eq!(layout.camera_options.len(), 1);
        let places: Vec<_> = layout.source_transform_overrides.keys().collect();
        assert_eq!(places, [&other_camera_source_id(&key(2).id)]);
        // A scene that came with the request, and one built from it, name the
        // camera its frames come from.
        for scene in [scene, scene_of(&sources, &layout)] {
            let cameras: Vec<_> = scene
                .sources
                .iter()
                .map(|source| (source.id.clone(), source.device_id.clone()))
                .collect();
            assert_eq!(
                cameras,
                [
                    ("source:camera".to_string(), Some(key(1).id)),
                    (other_camera_source_id(&key(2).id), Some(key(2).id)),
                ]
            );
        }
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test]
    async fn a_camera_keeps_its_effect_and_its_entry_under_either_id() {
        let pool = CameraPool::default();
        pool.lock().aliases = vec![(key(1).id, key(3).id)];
        let mut layout = default_layout_settings();
        layout.camera_mirror = true;
        pool.note_background(&key(1).id, &layout);
        assert!(pool.lock().layout_for(&key(3).id).camera_mirror);
        assert!(!pool.lock().layout_for(&key(2).id).camera_mirror, "a twin");

        let main = pool.main();
        {
            let mut entries = pool.lock();
            entries.main_key = Some(key(1));
            entries.ready = vec![key(1)];
        }
        assert!(pool.is_ready(&key(3).id) && !pool.is_ready(&key(2).id));
        pool.lock().names.insert(key(1).id, "Desk".into());
        pool.lock().names.insert(key(3).id, String::new());
        assert_eq!(pool.name_of(&key(3).id).as_deref(), Some("Desk"));
        assert_eq!(pool.name_of(&key(2).id), None);
        assert!(Arc::ptr_eq(&main, &pool.entry_for_start(&key(3))));
        assert!(!Arc::ptr_eq(&main, &pool.entry_for_start(&key(2))));
        // Beside another camera, a start under the new id takes its entry.
        let other = pool.entry_for_start(&key(2));
        move_main(&mut pool.lock(), &other, &key(2));
        assert!(Arc::ptr_eq(&main, &pool.entry_for_start(&key(3))));
        move_main(&mut pool.lock(), &main, &key(3));
        assert_eq!(pool.entries().len(), 2);
        assert!(pool.holds(&key(1), &main) && pool.holds(&key(2), &other));
    }

    #[test]
    fn a_camera_under_a_new_id_keeps_its_effect_until_that_id_gets_one_or_says_off() {
        let blur = blur();
        let off = CameraBackground {
            mode: CameraBackgroundMode::Off,
            ..blur.clone()
        };
        let (old, new) = (key(1).id, key(3).id);
        let pool = CameraPool::default();
        pool.test_alias(&old, &new);
        let mut entries = pool.lock();
        entries.note_look(&old, Some(&blur), false);
        // The app does not know the new id: every commit leaves the field out.
        for _ in 0..2 {
            entries.note_look(&new, None, true);
            assert_eq!(entries.background(&new, None), Some(blur.clone()));
            assert_eq!(
                entries.layout_for(&new).camera_background,
                Some(blur.clone())
            );
            assert!(entries.layout_for(&new).camera_mirror);
        }
        assert_eq!(entries.background(&key(2).id, None), None, "another camera");
        // Off said out loud counts under any id.
        entries.note_look(&new, Some(&off), false);
        assert_eq!(entries.background(&new, None), None);
        // Given under the new id, it is that id's: leaving it out is Off again.
        entries.note_look(&old, Some(&blur), false);
        entries.note_look(&new, Some(&blur), false);
        entries.note_look(&new, None, false);
        assert_eq!(entries.background(&new, None), None);
        assert_eq!(entries.layout_for(&old).camera_background, None);
    }

    #[test]
    fn a_list_the_pool_cannot_hold_is_refused_whole() {
        assert!(validate_ready_list(&ready(&[1, 2, 3, 4]).cameras).is_ok());
        let mut with_srt = ready(&[1, 2, 3, 4]).cameras;
        with_srt.push(ReadyCamera {
            camera_id: crate::srt_camera::SRT_CAMERA_ID.to_string(),
            ..ReadyCamera::default()
        });
        assert!(
            validate_ready_list(&with_srt).is_ok(),
            "four and the SRT Camera"
        );
        with_srt.push(ReadyCamera {
            camera_id: "camera:avfoundation-native:616263".to_string(),
            ..ReadyCamera::default()
        });
        assert_eq!(
            validate_ready_list(&with_srt).unwrap_err().0,
            CAMERAS_TOO_MANY_CODE
        );
        assert_eq!(
            validate_ready_list(&ready(&[1, 1]).cameras).unwrap_err().0,
            CAMERAS_DUPLICATE_CODE
        );
    }

    fn view(state: PreviewCameraState, frame_age: Option<Duration>) -> CameraEntryView {
        CameraEntryView {
            status: crate::protocol::PreviewCameraStatus {
                state,
                ..crate::preview_camera::test_idle_status()
            },
            busy: true,
            starting: false,
            active: true,
            canvas: None,
            unplugged: false,
            frame_age,
            frame_size: None,
            live_for: Some(Duration::from_secs(60)),
            lent_to_talk_show: false,
            bandwidth_reason: None,
            bandwidth_full_mode: None,
            usb_full_revision: None,
            macos_warmup_rung_offset: 0,
            planned_rung_count: 0,
        }
    }

    #[test]
    fn a_camera_says_what_it_is_doing() {
        use PreviewCameraState as Entry;
        let fresh = Some(Duration::from_millis(30));
        let old = Some(Duration::from_secs(3));
        let say = |view: &CameraEntryView| camera_state(false, view);
        assert_eq!(
            say(&view(Entry::Live, fresh)),
            (PoolCameraState::Running, None)
        );
        assert_eq!(
            say(&view(Entry::Live, None)),
            (PoolCameraState::Starting, None)
        );
        assert_eq!(
            camera_state(true, &view(Entry::Live, old)),
            (
                PoolCameraState::Paused,
                Some(PoolCameraReason::Stalled { continuity: true })
            )
        );
        // Not open is no fault of the camera; not found is.
        let mut closed = CameraEntryView {
            busy: false,
            ..view(Entry::DeviceMissing, None)
        };
        assert_eq!(say(&closed), (PoolCameraState::Closed, None));
        assert_eq!(
            effect_claim(Some(&closed), false, false, true),
            Some(EffectClaim::Waiting)
        );
        closed.status.camera_id = Some("camera-1".to_string());
        assert_eq!(
            say(&closed),
            (PoolCameraState::Failed, Some(PoolCameraReason::Unplugged))
        );
        assert_eq!(
            effect_claim(Some(&closed), false, false, true),
            Some(EffectClaim::Failing)
        );
        let unplugged = CameraEntryView {
            unplugged: true,
            ..view(Entry::Disconnected, old)
        };
        assert_eq!(
            say(&unplugged),
            (PoolCameraState::Paused, Some(PoolCameraReason::Unplugged))
        );
        assert_eq!(
            say(&view(Entry::PermissionNeeded, None)),
            (PoolCameraState::Failed, Some(PoolCameraReason::Permission))
        );
        let mut busy = view(Entry::Failed, None);
        busy.status.message = Some("/dev/video0: Device or resource busy".to_string());
        assert_eq!(
            say(&busy),
            (PoolCameraState::Failed, Some(PoolCameraReason::InUse))
        );
        busy.status.message = Some("odd".to_string());
        assert_eq!(
            say(&busy).1,
            Some(PoolCameraReason::Failed {
                detail: Some("odd".to_string())
            })
        );
    }

    #[test]
    fn only_a_camera_a_restart_can_help_is_reopened() {
        let stalled = view(PreviewCameraState::Live, Some(REOPEN_STALLED_AFTER));
        assert!(needs_reopening(&key(1), false, &stalled, 0));
        assert!(!needs_reopening(&key(1), true, &stalled, 0), "an iPhone");
        let srt = SourceKey::camera(crate::srt_camera::SRT_CAMERA_ID);
        assert!(!needs_reopening(&srt, false, &stalled, 0));
        assert!(!needs_reopening(
            &key(1),
            false,
            &view(PreviewCameraState::Live, Some(STALLED_AFTER)),
            0,
        ));
        assert_eq!(reopen_backoff(0), Duration::from_secs(1));
        assert_eq!(reopen_backoff(3), Duration::from_secs(8));
        assert_eq!(reopen_backoff(40), REOPEN_BACKOFF_MAX);
    }

    #[test]
    fn a_rate_that_wobbles_is_not_a_change() {
        let camera = |fps| PoolCameraStatus {
            camera_id: "camera:a".to_string(),
            name: None,
            state: PoolCameraState::Running,
            reason: None,
            main: true,
            ready: true,
            on_stream: true,
            mode: Some(PoolCameraMode {
                width: 1920,
                height: 1080,
                fps,
            }),
            full_mode: None,
            background_limit: None,
            held_ms: 0,
            too_slow: false,
        };
        let rate = |before, now| {
            steady_rates(&[camera(before)], vec![camera(now)])[0]
                .mode
                .unwrap()
                .fps
        };
        assert_eq!(rate(30, 29), 30);
        assert_eq!(rate(30, 31), 30);
        assert_eq!(rate(30, 24), 24);
    }

    fn video_1080p() -> VideoSettings {
        VideoSettings {
            preset: VideoPreset::Custom,
            width: 1920,
            height: 1080,
            fps: 30,
            bitrate_kbps: 6000,
        }
    }

    fn shared_usb2_topology() -> crate::camera_topology::CameraBusTopology {
        crate::camera_topology::CameraBusTopology::Usb {
            controller_id: "xhci-test-14".to_string(),
            side: crate::camera_topology::UsbSide::Usb2,
            link_speed_mbps: Some(480),
            port_path: Some("1-2".to_string()),
            root_hub: Some("usb1".to_string()),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn usb_bandwidth_main_reservation_is_seen_by_ready_cameras_without_disturbing_main() {
        let state = test_state();
        let topo = shared_usb2_topology();
        for n in [1, 2, 3] {
            state
                .camera_topology
                .insert(numbered_fixture_device_id(n), topo.clone());
        }

        // Open camera 1 as the main on-air camera at 1080p30.
        let mut cam1_start = show(1);
        cam1_start.video = video_1080p();
        start_preview_camera(state.clone(), cam1_start).await;
        let on_air = entry(&state, 1);
        let main_slot_id = crate::preview_camera::camera_slot_id(&on_air);
        assert!(
            state.camera_reservations.has_reservation(main_slot_id),
            "main camera must hold a USB reservation"
        );
        let generation = test_camera_generation(&on_air).await;

        // Open cameras 2 and 3 beside it on the same USB 2 controller.
        let mut ready_params = ready(&[1, 2, 3]);
        ready_params.video = video_1080p();
        set_ready_cameras(&state, ready_params).await.unwrap();
        let status = wait_for(&state, "all three cameras running", |s| running(s) == 3).await;

        // Rule 1 & #3437 5-point rule: opening cameras 2 and 3 never disturbed
        // camera 1, and calculated numbers alone never pre-lower any camera's
        // first try — all three open at 1080p30 with reason None while holding
        // their slot reservations.
        assert_eq!(test_camera_generation(&on_air).await, generation);
        for n in [1, 2, 3] {
            let cam_id = numbered_fixture_device_id(n);
            let cam_status = status
                .cameras
                .iter()
                .find(|c| c.camera_id == cam_id)
                .expect("camera status");
            assert_eq!(cam_status.reason, None);
            let slot = state.cameras.entry_showing(Some(&cam_id));
            let slot_view = camera_entry_view(&slot).await;
            assert_eq!(
                slot_view.canvas.as_ref().map(|(v, _)| (v.width, v.height)),
                Some((1920, 1080)),
                "ActivePreviewCamera.video must stay at the asked canvas (G2a7l point #1)"
            );
            assert_eq!(
                (
                    slot_view.status.selected_format_width,
                    slot_view.status.selected_format_height,
                ),
                (Some(1920), Some(1080)),
                "calculated numbers alone must never pre-lower camera {n}"
            );
            assert!(
                state
                    .camera_reservations
                    .has_reservation(crate::preview_camera::camera_slot_id(&slot))
            );
        }

        // Taking camera 3 off the ready list closes it, releases its
        // reservation, and bumps revision (since it delivered frames).
        let rev_before = state.camera_reservations.revision();
        let cam3_slot = entry(&state, 3);
        let cam3_slot_id = crate::preview_camera::camera_slot_id(&cam3_slot);
        let mut kept_ready = ready(&[1, 2]);
        kept_ready.video = video_1080p();
        set_ready_cameras(&state, kept_ready).await.unwrap();
        let deadline = tokio::time::Instant::now() + LEFT_SCENE_GRACE + KEEPER_TICK * 3;
        while state.camera_reservations.has_reservation(cam3_slot_id)
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!state.camera_reservations.has_reservation(cam3_slot_id));
        assert!(state.camera_reservations.revision() > rev_before);

        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn usb_bandwidth_ready_camera_reservations_are_seen_by_main_camera_without_prelowering() {
        let state = test_state();
        let topo = shared_usb2_topology();
        for n in [1, 2, 3] {
            state
                .camera_topology
                .insert(numbered_fixture_device_id(n), topo.clone());
        }

        // Open Ready cameras 1 and 2 first (220 Mbit/s reserved on USB 2).
        let mut ready_params = ready(&[1, 2]);
        ready_params.video = video_1080p();
        set_ready_cameras(&state, ready_params).await.unwrap();
        wait_for(&state, "two ready cameras running", |s| running(s) == 2).await;

        // Now start main camera 3 on the same USB 2 controller: per G16il's
        // decision, the camera on air opens at full 1080p30 (never lowered by
        // calculated numbers alone) and records its reservation alongside both
        // open peers in the bucket.
        let mut cam3_start = show(3);
        cam3_start.video = video_1080p();
        start_preview_camera(state.clone(), cam3_start).await;
        let main_slot = entry(&state, 3);
        let main_view = camera_entry_view(&main_slot).await;
        assert_eq!(
            (
                main_view.status.selected_format_width,
                main_view.status.selected_format_height,
            ),
            (Some(1920), Some(1080))
        );
        assert_eq!(main_view.bandwidth_reason, None);
        let main_slot_id = crate::preview_camera::camera_slot_id(&main_slot);
        assert!(state.camera_reservations.has_reservation(main_slot_id));
        let peers = state
            .camera_reservations
            .open_peer_ids_for_topology(&topo, main_slot_id);
        assert_eq!(peers.len(), 2);

        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[test]
    fn usb_full_pauses_keeper_until_revision_advances_and_macos_warmup_stops_after_frame_one() {
        let full_reason = PoolCameraReason::UsbFull {
            other_camera_ids: vec!["cam-1".to_string()],
            suspected: false,
        };
        let mut failed = view(PreviewCameraState::Failed, None);
        failed.bandwidth_reason = Some(full_reason.clone());
        failed.usb_full_revision = Some(7);

        // camera_state prefers bandwidth_reason over generic Failed message.
        assert_eq!(
            camera_state(false, &failed),
            (PoolCameraState::Failed, Some(full_reason))
        );
        // Paused while revision matches; unpaused the moment revision advances.
        assert!(usb_full_paused(7, &failed));
        assert!(!usb_full_paused(8, &failed));

        // Confirmed UsbFull (suspected = false, Linux ENOSPC) pauses fully
        // until revision advances; suspected UsbFull (Windows "Could not run
        // graph" / macOS warm-up) keeps retrying at slow backoff (G13dw M4b B).
        let mut confirmed_stalled = view(PreviewCameraState::Live, Some(REOPEN_STALLED_AFTER));
        confirmed_stalled.bandwidth_reason = Some(PoolCameraReason::UsbFull {
            other_camera_ids: vec!["cam-1".to_string()],
            suspected: false,
        });
        confirmed_stalled.usb_full_revision = Some(7);
        assert!(!needs_reopening(&key(1), false, &confirmed_stalled, 7));
        assert!(needs_reopening(&key(1), false, &confirmed_stalled, 8));

        let mut suspected_failed = view(PreviewCameraState::Failed, None);
        suspected_failed.bandwidth_reason = Some(PoolCameraReason::UsbFull {
            other_camera_ids: vec!["cam-1".to_string()],
            suspected: true,
        });
        suspected_failed.usb_full_revision = Some(7);
        assert!(!usb_full_paused(7, &suspected_failed));
        let mut suspected_stalled = view(PreviewCameraState::Live, Some(REOPEN_STALLED_AFTER));
        suspected_stalled.bandwidth_reason = suspected_failed.bandwidth_reason.clone();
        suspected_stalled.usb_full_revision = Some(7);
        assert!(needs_reopening(&key(1), false, &suspected_stalled, 7));

        // macOS zero-frame warm-up: steps down up to min(2, planned_rung_count - 1)
        // before frame 1 on USB 1/2, then UsbFull; NEVER touches USB 3 capture cards
        // (no HDMI signal) or unknown buckets, and NEVER fires after frame 1 arrives.
        let topo = shared_usb2_topology();
        let usb3_topo = crate::camera_topology::CameraBusTopology::Usb {
            controller_id: "xhci-usb3-card".to_string(),
            side: crate::camera_topology::UsbSide::Usb3,
            link_speed_mbps: Some(5000),
            port_path: Some("2-1".to_string()),
            root_hub: Some("usb2".to_string()),
        };
        let peers = vec!["cam-1".to_string()];
        let mut zero_frame = view(PreviewCameraState::Live, None);
        zero_frame.live_for = Some(MACOS_USB_WARMUP_TIMEOUT);
        zero_frame.status.frames_captured = 0;
        zero_frame.planned_rung_count = 3;
        assert_eq!(
            macos_zero_frame_action(&zero_frame, &topo, &peers),
            MacOsZeroFrameAction::StepDown(1)
        );
        zero_frame.macos_warmup_rung_offset = 1;
        assert_eq!(
            macos_zero_frame_action(&zero_frame, &topo, &peers),
            MacOsZeroFrameAction::StepDown(2)
        );
        zero_frame.macos_warmup_rung_offset = 2;
        assert_eq!(
            macos_zero_frame_action(&zero_frame, &topo, &peers),
            MacOsZeroFrameAction::MarkUsbFull(PoolCameraReason::UsbFull {
                other_camera_ids: peers.clone(),
                suspected: true,
            })
        );
        // A single-rung camera must NOT reopen twice at the same size (G13dw note 4).
        let mut single_rung = view(PreviewCameraState::Live, None);
        single_rung.live_for = Some(MACOS_USB_WARMUP_TIMEOUT);
        single_rung.status.frames_captured = 0;
        single_rung.planned_rung_count = 1;
        assert_eq!(
            macos_zero_frame_action(&single_rung, &topo, &peers),
            MacOsZeroFrameAction::MarkUsbFull(PoolCameraReason::UsbFull {
                other_camera_ids: peers.clone(),
                suspected: true,
            })
        );
        // USB 3 capture card with no HDMI signal stays open and waits (G13dw blocker 4).
        let mut usb3_zero = view(PreviewCameraState::Live, None);
        usb3_zero.live_for = Some(MACOS_USB_WARMUP_TIMEOUT);
        usb3_zero.status.frames_captured = 0;
        assert_eq!(
            macos_zero_frame_action(&usb3_zero, &usb3_topo, &peers),
            MacOsZeroFrameAction::None
        );
        // Unknown bucket withholds UsbFull and step-downs.
        assert_eq!(
            macos_zero_frame_action(
                &zero_frame,
                &crate::camera_topology::CameraBusTopology::Unknown,
                &peers,
            ),
            MacOsZeroFrameAction::None
        );
        // Once frame 1 has arrived, zero-frame warm-up NEVER triggers (G2a7l #5).
        let mut after_frame_one = view(PreviewCameraState::Live, Some(Duration::from_millis(33)));
        after_frame_one.status.frames_captured = 1;
        after_frame_one.live_for = Some(Duration::from_secs(10));
        assert_eq!(
            macos_zero_frame_action(&after_frame_one, &topo, &peers),
            MacOsZeroFrameAction::None
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn pause_ready_camera_usb_full_waits_for_stop_supervisor_and_leaves_main_alone() {
        let state = test_state();
        let topo = shared_usb2_topology();
        for n in [1, 2] {
            state
                .camera_topology
                .insert(numbered_fixture_device_id(n), topo.clone());
        }

        let mut cam1_start = show(1);
        cam1_start.video = video_1080p();
        start_preview_camera(state.clone(), cam1_start).await;
        let main_slot = entry(&state, 1);

        let cam2_slot = new_entry();
        {
            let mut entries = state.cameras.lock();
            entries.beside.insert(
                key(2),
                BesideCamera::new(Arc::clone(&cam2_slot), Reopen::default()),
            );
        }
        let mut cam2_start = show(2);
        cam2_start.video = video_1080p();
        start_ready_camera(&state, &cam2_slot, cam2_start)
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !camera_entry_view(&cam2_slot).await.active && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(camera_entry_view(&cam2_slot).await.active);

        let reason = PoolCameraReason::UsbFull {
            other_camera_ids: vec![numbered_fixture_device_id(1)],
            suspected: true,
        };

        // Main camera must NEVER be marked Failed by pause_ready_camera_usb_full.
        assert!(
            !pause_ready_camera_usb_full(
                &state,
                &main_slot,
                numbered_fixture_device_id(1),
                reason.clone(),
            )
            .await
        );
        assert!(camera_entry_view(&main_slot).await.active);

        // Ready camera waits for stop supervisor teardown, drops its
        // reservation, and holds Failed + UsbFull at the post-teardown revision.
        assert!(
            pause_ready_camera_usb_full(
                &state,
                &cam2_slot,
                numbered_fixture_device_id(2),
                reason.clone(),
            )
            .await
        );
        let cam2_slot_id = crate::preview_camera::camera_slot_id(&cam2_slot);
        assert!(!state.camera_reservations.has_reservation(cam2_slot_id));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let paused_view = camera_entry_view(&cam2_slot).await;
        let rev_after = state.camera_reservations.revision();
        assert_eq!(paused_view.status.state, PreviewCameraState::Failed);
        assert_eq!(paused_view.bandwidth_reason, Some(reason));
        assert_eq!(paused_view.usb_full_revision, Some(rev_after));
        // Suspected UsbFull is NOT hard-paused (retries at slow backoff, G13dw B).
        assert!(!usb_full_paused(rev_after, &paused_view));

        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn refused_ready_camera_stays_quiet_with_no_main_status_recovery_reset_or_record_hold() {
        // G2a7l note 2 & G13dw #3437 test: a refused ready camera emits no
        // `preview.camera.status`, triggers no recovery reset / generation
        // change on the main camera, and holds no Preview consumer (Record
        // never waits on it).
        let state = test_state();
        let topo = shared_usb2_topology();
        for n in [1, 2] {
            state
                .camera_topology
                .insert(numbered_fixture_device_id(n), topo.clone());
        }

        let mut cam1_start = show(1);
        cam1_start.video = video_1080p();
        start_preview_camera(state.clone(), cam1_start).await;
        let main_slot = entry(&state, 1);
        let main_gen_before = test_camera_generation(&main_slot).await;

        let cam2_slot = new_entry();
        {
            let mut entries = state.cameras.lock();
            entries.beside.insert(
                key(2),
                BesideCamera::new(Arc::clone(&cam2_slot), Reopen::default()),
            );
        }
        let mut cam2_start = show(2);
        cam2_start.video = video_1080p();
        start_ready_camera(&state, &cam2_slot, cam2_start)
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !camera_entry_view(&cam2_slot).await.active && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let mut events_rx = state.events.subscribe();
        let reason = PoolCameraReason::UsbFull {
            other_camera_ids: vec![numbered_fixture_device_id(1)],
            suspected: false,
        };
        assert!(
            pause_ready_camera_usb_full(
                &state,
                &cam2_slot,
                numbered_fixture_device_id(2),
                reason.clone(),
            )
            .await
        );

        // 1. No `preview.camera.status` event was emitted for the refused ready
        // camera (or turning main Failed/Idle).
        let cam2_id = numbered_fixture_device_id(2);
        let mut leaked_ready_status = false;
        while let Ok(event) = events_rx.try_recv() {
            if event.event == "preview.camera.status" {
                let for_cam2 = event.payload.get("cameraId").and_then(|v| v.as_str())
                    == Some(cam2_id.as_str());
                let non_live = event
                    .payload
                    .get("state")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| s != "live");
                if for_cam2 || non_live {
                    leaked_ready_status = true;
                }
            }
        }
        assert!(
            !leaked_ready_status,
            "refused ready camera must never emit preview.camera.status or disturb main status"
        );

        // 2. Main camera kept its exact generation and active state (no recovery reset).
        assert_eq!(test_camera_generation(&main_slot).await, main_gen_before);
        assert!(camera_entry_view(&main_slot).await.active);

        // 3. Refused ready camera holds neither Preview nor Ready consumers (never holds Record).
        let registry = state.source_registry.lock().await.snapshot();
        let cam2_consumers = registry
            .entries
            .iter()
            .find(|e| e.key == key(2))
            .map(|e| e.consumers.clone())
            .unwrap_or_default();
        assert!(
            cam2_consumers.is_empty(),
            "refused ready camera must release consumers and never hold Record: {cam2_consumers:?}"
        );

        // 4. Camera status names the exact camera that has no picture (G16il condition).
        let paused_view = camera_entry_view(&cam2_slot).await;
        assert_eq!(
            paused_view.status.camera_id.as_deref(),
            Some(numbered_fixture_device_id(2).as_str())
        );
        assert_eq!(
            camera_state(false, &paused_view),
            (PoolCameraState::Failed, Some(reason))
        );

        // 5. Linux/Windows path: a ready camera refused during `start_ready_camera`
        // (`NativeCameraStartup::Failed` with `UsbFull`) stays equally quiet,
        // does not bump reservation revision, holds no Preview consumer, and
        // leaves main undisturbed (G13dw #3437 early read).
        let refused_topo = crate::camera_topology::CameraBusTopology::Usb {
            controller_id: "xhci-test-14".to_string(),
            side: crate::camera_topology::UsbSide::Usb2,
            link_speed_mbps: Some(480),
            port_path: Some("test-refuse-usb-full".to_string()),
            root_hub: Some("usb1".to_string()),
        };
        state
            .camera_topology
            .insert(numbered_fixture_device_id(3), refused_topo);
        let cam3_slot = new_entry();
        {
            let mut entries = state.cameras.lock();
            entries.beside.insert(
                key(3),
                BesideCamera::new(Arc::clone(&cam3_slot), Reopen::default()),
            );
        }
        let rev_before_refusal = state.camera_reservations.revision();
        let mut events_rx_3 = state.events.subscribe();
        let mut cam3_start = show(3);
        cam3_start.video = video_1080p();
        start_ready_camera(&state, &cam3_slot, cam3_start)
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let v = camera_entry_view(&cam3_slot).await;
            if v.status.state == PreviewCameraState::Failed && v.bandwidth_reason.is_some() {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let cam3_view = camera_entry_view(&cam3_slot).await;
        let cam3_id = numbered_fixture_device_id(3);
        assert_eq!(cam3_view.status.state, PreviewCameraState::Failed);
        assert_eq!(
            cam3_view.status.camera_id.as_deref(),
            Some(cam3_id.as_str())
        );
        assert_eq!(
            cam3_view.bandwidth_reason,
            Some(PoolCameraReason::UsbFull {
                other_camera_ids: vec![numbered_fixture_device_id(1)],
                suspected: false,
            })
        );
        assert_eq!(
            state.camera_reservations.revision(),
            rev_before_refusal,
            "refused try that never delivered a frame must not bump revision"
        );
        assert!(usb_full_paused(
            state.camera_reservations.revision(),
            &cam3_view
        ));
        let mut leaked_cam3_status = false;
        while let Ok(event) = events_rx_3.try_recv() {
            if event.event == "preview.camera.status" {
                let for_cam3 = event.payload.get("cameraId").and_then(|v| v.as_str())
                    == Some(cam3_id.as_str());
                let non_live = event
                    .payload
                    .get("state")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| s != "live");
                if for_cam3 || non_live {
                    leaked_cam3_status = true;
                }
            }
        }
        assert!(
            !leaked_cam3_status,
            "start_ready_camera refusal must never emit preview.camera.status"
        );
        assert_eq!(test_camera_generation(&main_slot).await, main_gen_before);
        assert!(camera_entry_view(&main_slot).await.active);
        let registry = state.source_registry.lock().await.snapshot();
        let cam3_has_preview = registry
            .entries
            .iter()
            .find(|e| e.key == key(3))
            .is_some_and(|e| e.consumers.contains(&SourceConsumerReason::Preview));
        assert!(
            !cam3_has_preview,
            "refused ready camera must never hold a Preview consumer (no hold on Record)"
        );

        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn background_limit_beats_usb_full_and_keeps_camera_closed() {
        // G2a7l M9+M4 interaction: a camera that is both over the background
        // limit and on a full port must show BackgroundLimit and stay closed.
        let state = test_state();
        state.cameras.lock().max_effects = 1;
        state
            .camera_topology
            .insert(numbered_fixture_device_id(1), shared_usb2_topology());
        state.camera_topology.insert(
            numbered_fixture_device_id(2),
            crate::camera_topology::CameraBusTopology::Usb {
                controller_id: "xhci-test-14".to_string(),
                side: crate::camera_topology::UsbSide::Usb2,
                link_speed_mbps: Some(480),
                port_path: Some("test-refuse-usb-full".to_string()),
                root_hub: Some("usb1".to_string()),
            },
        );
        start_preview_camera(state.clone(), show_with_blur(1)).await;
        set_ready_cameras(&state, ready_with_blur(&[1, 2], &[1, 2]))
            .await
            .unwrap();
        let status = wait_for(&state, "camera 2 kept off by limit", |s| {
            is_kept_off(s, 2, 1)
        })
        .await;
        assert_eq!(of(&status, 2).full_mode, None);

        // Even if the slot also holds a UsbFull failure from an earlier try,
        // BackgroundLimit still wins and the camera stays closed.
        let cam2 = entry(&state, 2);
        {
            let mut slot = cam2.lock().await;
            slot.status.state = PreviewCameraState::Failed;
            slot.status.camera_id = Some(numbered_fixture_device_id(2));
            slot.bandwidth_reason = Some(PoolCameraReason::UsbFull {
                other_camera_ids: vec![numbered_fixture_device_id(1)],
                suspected: false,
            });
            slot.bandwidth_full_mode = Some(PoolCameraMode {
                width: 1920,
                height: 1080,
                fps: 30,
            });
            slot.usb_full_revision = Some(state.camera_reservations.revision());
        }
        tokio::time::sleep(KEEPER_TICK * 3).await;
        let status = cameras_status(&state).await;
        assert!(is_kept_off(&status, 2, 1));
        assert_eq!(of(&status, 2).full_mode, None);
        assert_eq!(test_camera_generation(&cam2).await, None);

        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    /// Fixture cameras `numbers` on one USB port with room for `room` of them.
    fn on_one_port(state: &AppState, numbers: &[usize], room: &str) {
        for &number in numbers {
            state.camera_topology.insert(
                numbered_fixture_device_id(number),
                crate::camera_topology::CameraBusTopology::Usb {
                    controller_id: "xhci-test-14".to_string(),
                    side: crate::camera_topology::UsbSide::Usb2,
                    link_speed_mbps: Some(480),
                    port_path: Some(room.to_string()),
                    root_hub: Some("usb1".to_string()),
                },
            );
        }
    }

    fn has_no_room(status: &CamerasStatus, number: usize, beside: usize) -> bool {
        let camera = of(status, number);
        camera.state == PoolCameraState::Failed
            && camera.reason
                == Some(PoolCameraReason::UsbFull {
                    other_camera_ids: vec![numbered_fixture_device_id(beside)],
                    suspected: false,
                })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_ready_camera_gives_way_on_a_full_port_and_comes_back() {
        let state = test_state();
        on_one_port(&state, &[1, 2, 3], "test-room-for-2");
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both ready", |s| running(s) == 2).await;
        let first = test_camera_generation(&entry(&state, 1)).await;
        let mut events = state.events.subscribe();

        // Camera 3 goes on air. The last one of the list gives way, not both.
        let status = start_preview_camera(state.clone(), show(3)).await;
        assert_eq!(status.state, PreviewCameraState::Live, "{status:?}");
        assert!(state.cameras.lock().holds_no_port());
        let on_air = test_camera_generation(&entry(&state, 3)).await;
        let status = wait_for(&state, "camera 2 without room", |s| has_no_room(s, 2, 3)).await;
        assert_eq!(of(&status, 1).state, PoolCameraState::Running);
        while let Ok(event) = events.try_recv() {
            assert!(
                event.event != "preview.camera.status" || event.payload["state"] != "failed",
                "the refusal is never announced: {event:?}"
            );
        }

        // It stays closed while the port is full, and disturbs nobody.
        tokio::time::sleep(KEEPER_TICK * 3).await;
        assert!(has_no_room(&cameras_status(&state).await, 2, 3));
        assert_eq!(test_camera_generation(&entry(&state, 1)).await, first);
        assert_eq!(test_camera_generation(&entry(&state, 3)).await, on_air);

        // Camera 3 goes off air and closes: camera 2 is back by itself.
        let stop = begin_preview_camera_stop(&state).await;
        crate::preview_camera::finish_preview_camera_stop(stop).await;
        wait_for(&state, "camera 2 back", |s| running(s) == 2).await;
        assert_eq!(test_camera_generation(&entry(&state, 1)).await, first);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_camera_that_gave_way_for_nothing_comes_back_at_once() {
        let state = test_state();
        on_one_port(&state, &[1], "test-room-for-2");
        on_one_port(&state, &[2], "test-refuse-usb-full");
        set_ready_cameras(&state, ready(&[1])).await.unwrap();
        wait_for(&state, "camera 1 ready", |s| running(s) == 1).await;
        let before = test_camera_generation(&entry(&state, 1)).await;

        let status = start_preview_camera(state.clone(), show(2)).await;
        assert_eq!(status.state, PreviewCameraState::Failed);
        wait_for(&state, "camera 1 back", |s| {
            of(s, 1).state == PoolCameraState::Running
        })
        .await;
        let after = test_camera_generation(&entry(&state, 1)).await;
        assert_ne!(after, before, "it did give way");

        // Recovery tries again and again: camera 1 is left alone from now on.
        let camera = entry(&state, 2);
        let refused = PoolCameraReason::UsbFull {
            other_camera_ids: vec![numbered_fixture_device_id(1)],
            suspected: false,
        };
        let mut room = room::PortRoom::new(&state, &numbered_fixture_device_id(2), false);
        assert!(!room.make(&camera, &refused, true).await);
        room.settle(false).await;
        assert_eq!(test_camera_generation(&entry(&state, 1)).await, after);
        assert!(state.cameras.lock().holds_no_port());
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_camera_on_air_never_gives_way() {
        // Camera 1 is ready too, and the program and the 9:16 scene show it.
        // Camera 3 wants the port for itself.
        let state = test_state();
        on_one_port(&state, &[1, 2], "test-room-for-2");
        on_one_port(&state, &[3], "test-room-for-1");
        crate::camera_cut::tests::put_two_cameras_on_air(&state, None).await;
        let shown = test_camera_generation(&entry(&state, 1)).await;
        let only_ready = test_camera_generation(&entry(&state, 2)).await;

        let status = start_preview_camera(state.clone(), show(3)).await;
        assert_eq!(status.state, PreviewCameraState::Failed, "{status:?}");
        assert_eq!(test_camera_generation(&entry(&state, 1)).await, shown);
        wait_for(&state, "camera 2 back", |s| running(s) == 2).await;
        assert_ne!(test_camera_generation(&entry(&state, 2)).await, only_ready);
        assert_eq!(test_camera_generation(&entry(&state, 1)).await, shown);
        assert!(state.cameras.lock().holds_no_port());
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    /// W422: the scene shows `numbers` side by side, the first as its main one.
    async fn put_in_scene(state: &AppState, revision: u64, numbers: &[usize]) {
        let mut sources = show(numbers[0]).sources;
        sources.cameras = numbers[1..].iter().map(|number| key(*number).id).collect();
        let mut layout = default_layout_settings();
        layout.layout_preset = if numbers.len() > 1 {
            crate::protocol::LayoutPreset::DualSplit
        } else {
            crate::protocol::LayoutPreset::CameraOnly
        };
        let scene = crate::scene::scene_from_capture_config(crate::protocol::SceneConfigParams {
            transition_ms: None,
            sources,
            layout: layout.clone(),
            video: Some(video()),
            background: None,
            protected_overlay_window_ids: Vec::new(),
        });
        crate::compositor::update_compositor_scene(
            state,
            crate::protocol::CompositorSceneUpdateParams {
                revision,
                scene: Some(scene),
                layout,
                active_screen: None,
                transition_ms: None,
            },
        )
        .await;
        let shown = crate::compositor::cameras_in_use(state).await.on_air;
        let asked: Vec<_> = numbers.iter().map(|number| key(*number).id).collect();
        assert!(shown.starts_with(&asked), "the scene shows them: {shown:?}");
    }

    /// The 9:16 scene shows camera `number`.
    async fn put_in_vertical_scene(state: &AppState, number: usize) {
        let mut layout = default_layout_settings();
        layout.layout_preset = crate::protocol::LayoutPreset::VerticalCameraOnly;
        let scene = crate::scene::scene_from_capture_config(crate::protocol::SceneConfigParams {
            transition_ms: None,
            sources: show(number).sources,
            layout: layout.clone(),
            video: Some(video()),
            background: None,
            protected_overlay_window_ids: Vec::new(),
        });
        crate::compositor::update_compositor_simulcast_scene(
            state,
            crate::protocol::CompositorSceneUpdateParams {
                revision: 1,
                scene: Some(scene),
                layout,
                active_screen: None,
                transition_ms: None,
            },
        )
        .await;
    }

    /// Camera 1 on air, camera 2 ready, and no room left for camera 3.
    async fn third_camera_without_room(room: &str) -> AppState {
        let state = test_state();
        on_one_port(&state, &[1, 2], "test-room-for-2");
        on_one_port(&state, &[3], room);
        put_in_scene(&state, 1, &[1]).await;
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[1, 2])).await.unwrap();
        wait_for(&state, "both running", |s| running(s) == 2).await;
        set_ready_cameras(&state, ready(&[1, 2, 3])).await.unwrap();
        wait_for(&state, "camera 3 without room", |s| no_room(s, 3)).await;
        assert_eq!(running(&cameras_status(&state).await), 2);
        state
    }

    fn no_room(status: &CamerasStatus, number: usize) -> bool {
        let camera = of(status, number);
        camera.state == PoolCameraState::Failed
            && matches!(camera.reason, Some(PoolCameraReason::UsbFull { .. }))
    }

    fn is_running(status: &CamerasStatus, number: usize) -> bool {
        of(status, number).state == PoolCameraState::Running
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_ready_camera_gives_way_to_the_scenes_second_camera() {
        let state = third_camera_without_room("test-room-for-2").await;
        let main = test_camera_generation(&entry(&state, 1)).await;
        let ready = test_camera_generation(&entry(&state, 2)).await;
        // While it is only ready itself, camera 3 takes nobody's place.
        tokio::time::sleep(KEEPER_TICK * 3).await;
        assert_eq!(test_camera_generation(&entry(&state, 2)).await, ready);

        put_in_scene(&state, 2, &[1, 3]).await;
        wait_for(&state, "camera 3 on air, camera 2 closed", |s| {
            is_running(s, 3) && has_no_room(s, 2, 3)
        })
        .await;
        let second = test_camera_generation(&entry(&state, 3)).await;

        // Off air again both are only ready: nobody asks for the other's place.
        put_in_scene(&state, 3, &[1]).await;
        tokio::time::sleep(KEEPER_TICK * 3).await;
        let status = cameras_status(&state).await;
        assert!(is_running(&status, 3) && no_room(&status, 2), "{status:?}");
        assert_eq!(test_camera_generation(&entry(&state, 3)).await, second);

        // The scene with camera 2 gets its camera the same way.
        put_in_scene(&state, 4, &[1, 2]).await;
        wait_for(&state, "camera 2 on air, camera 3 closed", |s| {
            is_running(s, 2) && has_no_room(s, 3, 2)
        })
        .await;
        assert_eq!(test_camera_generation(&entry(&state, 1)).await, main);
        assert!(state.cameras.lock().holds_no_port());
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_ready_camera_gives_way_to_a_second_camera_in_vain_only_once() {
        let state = third_camera_without_room("test-refuse-usb-full").await;
        let main = test_camera_generation(&entry(&state, 1)).await;
        let before = test_camera_generation(&entry(&state, 2)).await;
        let refused = crate::preview_camera::test_start_generation(&entry(&state, 3)).await;

        put_in_scene(&state, 2, &[1, 3]).await;
        let mut after = before;
        for _ in 0..400 {
            after = test_camera_generation(&entry(&state, 2)).await;
            if after != before && after.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            after != before && after.is_some(),
            "it gave way and is back"
        );

        // The scene still shows camera 3, and the keeper leaves camera 2 alone.
        tokio::time::sleep(KEEPER_TICK * 4).await;
        assert!(no_room(&cameras_status(&state).await, 3));
        // A second start of camera 3 would get in the way of camera 2 coming
        // back, which then stayed closed.
        assert_eq!(
            crate::preview_camera::test_start_generation(&entry(&state, 3)).await,
            refused + 1,
            "one start for the scene"
        );
        assert_eq!(test_camera_generation(&entry(&state, 2)).await, after);
        assert_eq!(test_camera_generation(&entry(&state, 1)).await, main);
        assert!(state.cameras.lock().holds_no_port());
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_second_camera_never_takes_the_place_of_one_on_air() {
        // The 9:16 scene shows camera 2, the program asks for camera 3.
        let state = third_camera_without_room("test-room-for-2").await;
        put_in_vertical_scene(&state, 2).await;
        let main = test_camera_generation(&entry(&state, 1)).await;
        let vertical = test_camera_generation(&entry(&state, 2)).await;
        put_in_scene(&state, 2, &[1, 3]).await;
        let shown = crate::compositor::cameras_in_use(&state).await.on_air;
        assert_eq!(shown, [key(1).id, key(3).id, key(2).id]);

        tokio::time::sleep(KEEPER_TICK * 4).await;
        assert!(no_room(&cameras_status(&state).await, 3));
        assert_eq!(test_camera_generation(&entry(&state, 1)).await, main);
        assert_eq!(test_camera_generation(&entry(&state, 2)).await, vertical);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    /// Camera 1 is the main one, camera 2 is ready, and the scene shows 1 and 3.
    /// Camera 3 is not in the list, so only the test asks for its room.
    async fn a_scene_with_a_camera_off_the_list() -> AppState {
        let state = test_state();
        on_one_port(&state, &[1, 2, 3], "test-room-for-2");
        start_preview_camera(state.clone(), show(1)).await;
        set_ready_cameras(&state, ready(&[2])).await.unwrap();
        wait_for(&state, "camera 2 ready", |s| is_running(s, 2)).await;
        put_in_scene(&state, 1, &[1, 3]).await;
        state
    }

    fn refused(suspected: bool) -> PoolCameraReason {
        PoolCameraReason::UsbFull {
            other_camera_ids: vec![key(1).id, key(2).id],
            suspected,
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_second_camera_waits_until_the_main_one_has_its_place() {
        let state = a_scene_with_a_camera_off_the_list().await;
        let ready = test_camera_generation(&entry(&state, 2)).await;
        let stop = begin_preview_camera_stop(&state).await;
        crate::preview_camera::finish_preview_camera_stop(stop).await;
        let main = state.cameras.main();
        main.lock().await.bandwidth_reason = Some(refused(false));
        let used = crate::compositor::cameras_in_use(&state).await;
        let camera = new_entry();
        let third = key(3).id;

        // The main camera was refused on the full port: its place comes first.
        let pool = &state.cameras;
        assert!(!pool.room_may_help(&state, &third, &camera, &used).await);
        let mut room = room::PortRoom::new(&state, &third, true);
        assert!(!room.make(&camera, &refused(false), false).await);
        room.settle(false).await;
        assert_eq!(test_camera_generation(&entry(&state, 2)).await, ready);

        // It failed for another reason: the second one need not wait for it.
        main.lock().await.bandwidth_reason = None;
        assert!(pool.room_may_help(&state, &third, &camera, &used).await);

        // A start the keeper began is the main camera's by now: it never waits
        // for itself.
        main.lock().await.bandwidth_reason = Some(refused(false));
        let mut room = room::PortRoom::new(&state, &key(1).id, true);
        assert!(room.make(&main, &refused(false), false).await);
        assert!(!is_running(&cameras_status(&state).await, 2));
        room.settle(false).await;
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_camera_the_vertical_scene_takes_over_never_gives_way_in_between() {
        let state = a_scene_with_a_camera_off_the_list().await;
        put_in_scene(&state, 2, &[1, 2]).await;
        for _ in 0..200 {
            if state.cameras.lock().beside[&key(2)].on_air {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let keeper = state.cameras.test_hold_keeper().await;
        {
            // No keeper pass helps from here on: the look of the start itself
            // has to see that camera 2 left just now.
            let mut entries = state.cameras.lock();
            let second = entries.beside.get_mut(&key(2)).unwrap();
            assert!(second.on_air);
            second.left_scene_at = Instant::now() - LEFT_SCENE_GRACE * 5;
        }
        let before = test_camera_generation(&entry(&state, 2)).await;

        // The program goes from 1 and 2 to 1 and 3. The 9:16 scene, which comes
        // right after it, shows camera 2.
        put_in_scene(&state, 3, &[1, 3]).await;
        let camera = new_entry();
        let mut room = room::PortRoom::new(&state, &key(3).id, true);
        let reason = refused(false);
        let (made_room, ()) = tokio::join!(room.make(&camera, &reason, false), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            put_in_vertical_scene(&state, 2).await;
        });
        assert!(!made_room);
        room.settle(false).await;
        drop(keeper);
        assert_eq!(test_camera_generation(&entry(&state, 2)).await, before);
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[test]
    fn a_camera_that_just_left_the_scene_is_given_time_to_come_back() {
        // The 9:16 scene, which comes after the program's, may show it again.
        let pool = CameraPool::default();
        let long_ago = Instant::now() - LEFT_SCENE_GRACE * 5;
        let mut beside = BesideCamera::new(new_entry(), Reopen::default());
        beside.left_scene_at = long_ago;
        pool.lock().beside.insert(key(2), beside);
        let left_scene_at = || pool.lock().beside[&key(2)].left_scene_at;

        pool.note_on_air(&[key(1).id]);
        assert_eq!(left_scene_at(), long_ago, "it was not on air");
        pool.note_on_air(&[key(1).id, key(2).id]);
        pool.lock().beside.get_mut(&key(2)).unwrap().left_scene_at = long_ago;
        pool.note_on_air(&[key(1).id]);
        let left = left_scene_at();
        assert!(left > long_ago, "it left just now");
        pool.note_on_air(&[key(1).id]);
        assert_eq!(left_scene_at(), left, "and only once");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_camera_that_gave_way_opens_before_another_ready_one() {
        // Camera 1 on air, 2 ready, and 4 ready too but without room.
        let state = a_scene_with_a_camera_off_the_list().await;
        on_one_port(&state, &[4], "test-room-for-2");
        set_ready_cameras(&state, ready(&[2, 4])).await.unwrap();
        wait_for(&state, "camera 4 without room", |s| no_room(s, 4)).await;
        let starts = crate::preview_camera::test_start_generation;
        let before = test_camera_generation(&entry(&state, 2)).await;
        let fourth = starts(&entry(&state, 4)).await;

        // Camera 2 gives way to camera 3, which does not start, and is kept on
        // its way back.
        let camera = new_entry();
        let mut room = room::PortRoom::new(&state, &key(3).id, true);
        assert!(room.make(&camera, &refused(false), false).await);
        let held = state.cameras.test_hold_installs().await;
        room.settle(false).await;
        opened_but_held(&state).await;
        tokio::time::sleep(KEEPER_TICK * 2).await;
        assert_eq!(starts(&entry(&state, 4)).await, fourth, "it waits");
        drop(held);

        // Then camera 4 has its turn, and finds the port full again.
        wait_for(&state, "camera 2 is back", |s| is_running(s, 2)).await;
        for _ in 0..200 {
            if starts(&entry(&state, 4)).await != fourth {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(starts(&entry(&state, 4)).await, fourth + 1, "one try");
        wait_for(&state, "camera 4 without room", |s| no_room(s, 4)).await;
        let after = test_camera_generation(&entry(&state, 2)).await;
        assert!(after.is_some() && after != before);
        assert!(is_running(&cameras_status(&state).await, 1));
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_guessed_full_port_closes_no_camera_for_a_second_one() {
        let state = a_scene_with_a_camera_off_the_list().await;
        let camera = new_entry();
        let mut room = room::PortRoom::new(&state, &key(3).id, true);
        assert!(!room.make(&camera, &refused(true), false).await);
        assert!(is_running(&cameras_status(&state).await, 2));
        assert!(room.make(&camera, &refused(false), false).await);
        assert!(!is_running(&cameras_status(&state).await, 2));
        room.settle(false).await;
        crate::preview_camera::shutdown_preview_camera(&state).await;
    }
}
