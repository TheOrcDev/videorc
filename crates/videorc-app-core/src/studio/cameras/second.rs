//! A second camera with one click (plan 279, W169): which cameras a scene can
//! show beside its main one, and turning one on for the layout that was
//! pressed.
//!
//! Only a press opens a camera, and only the one it is for. The scene changes
//! once that camera sends pictures, so viewers never see an empty half, and a
//! camera that doesn't open, or that nobody waits for any more, leaves the
//! ready list again: otherwise it could come on by itself minutes later.
//!
//! The ready list carries the camera's own background in the request that
//! opens it, so its first picture already has it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use videorc_protocol::{Device, DeviceKind, DeviceStatus};

use super::{canvas_with_camera, ids_of, ready_list, saved_ready, text};
use crate::cameras::options::is_two_camera_layout;
use crate::cameras::view::reason_line;
use crate::cameras::{CameraEntry, MAX_READY, State, copy, entries, ids};
use crate::notices::{NoticeCommand, ToastRequest};
use crate::studio::scene_switch::LayoutTarget;
use crate::studio::settings::{StudioSettings, keys};
use crate::studio::{Inner, Studio, StudioBackend, live_sources};

/// How long a press waits for the camera's first picture. An iPhone takes
/// several seconds; a camera that can't open says so sooner.
const OPEN_LIMIT: Duration = Duration::from_secs(15);
const OPEN_POLL: Duration = Duration::from_millis(200);
const TOAST_ID: &str = "second-camera";

/// The camera a press is turning on. The newest press has it.
#[derive(Debug, Default)]
pub(in crate::studio) struct SecondCamera {
    turn: u64,
    opening: Option<Opening>,
}

#[derive(Debug, Clone)]
struct Opening {
    turn: u64,
    camera_id: String,
    /// The layout it is for; none when it joins the layout that is on.
    layout: Option<LayoutTarget>,
}

impl SecondCamera {
    /// The layout that waits for its camera, for its pending mark.
    pub(in crate::studio) fn layout(&self) -> Option<&LayoutTarget> {
        self.opening.as_ref()?.layout.as_ref()
    }

    /// The camera goes by another id now ([`ids`]).
    pub(super) fn move_ids(&mut self, moved: &[ids::Moved]) {
        if let Some(opening) = &mut self.opening {
            let id = std::slice::from_ref(&opening.camera_id);
            opening.camera_id = ids::move_ids(id, moved).remove(0);
        }
    }
}

/// A camera a scene can show beside its main one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraToShow {
    pub id: String,
    pub name: String,
    /// Open already; any other one is turned on by the pick.
    pub ready: bool,
    /// Why it can't be picked; none when it can.
    pub locked: Option<&'static str>,
}

/// The second camera of the scene on stream, for the Scene page and Studio.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SecondCameraView {
    /// Every camera but the main one: the ready ones in their order, then the
    /// other connected ones.
    pub cameras: Vec<CameraToShow>,
    /// Whether a layout with two cameras is on, with a main camera in it.
    pub two_on: bool,
    /// The one it shows, plugged in or not; none when that one is off the ready
    /// list.
    pub shown: Option<String>,
    /// Whether any camera is connected: with none, two cameras are no choice.
    pub connected: bool,
    /// Why no layout with two cameras can be picked; none when one can.
    pub locked: Option<&'static str>,
    /// The name of the camera that picking such a layout turns on.
    pub turns_on: Option<String>,
    /// The camera that is on its way, by its id.
    pub opening: Option<String>,
    /// The ones Freeform's Add camera offers; none outside Freeform.
    pub to_add: Vec<CameraToShow>,
}

impl SecondCameraView {
    /// Which camera is the second one is a question once there is another one.
    pub fn has_choice(&self) -> bool {
        let shown = self.shown.as_ref();
        self.two_on && self.cameras.iter().any(|one| Some(&one.id) != shown)
    }
}

/// How the wait for a camera ended.
enum Opened {
    /// It sends pictures.
    Running,
    Failed(Option<Box<(CameraEntry, Vec<CameraEntry>)>>),
    /// The scene, its layout or its main camera is another one now: nobody
    /// waits any more.
    Left,
    /// A newer press has the camera, or the streamer took it off the list.
    NotOurs,
}

impl Inner {
    fn is_same_camera(&self, device: &Device, id: &str) -> bool {
        ids::connected(&self.sources.devices.devices, id).is_some_and(|own| own.id == device.id)
    }

    /// [`SecondCameraView::cameras`].
    fn cameras_to_show(&self) -> Vec<CameraToShow> {
        let main = self.main_camera_id();
        let ready = self.cameras_ready_now();
        let devices = &self.sources.devices.devices;
        let held = ready
            .iter()
            .filter(|id| Some(id.as_str()) != main)
            .map(|id| CameraToShow {
                id: id.clone(),
                name: self
                    .camera_by_id(id)
                    .name
                    .unwrap_or_else(|| copy::UNNAMED.to_string()),
                ready: true,
                locked: None,
            });
        let known = |device: &Device| {
            main.into_iter()
                .chain(ready.iter().map(String::as_str))
                .any(|id| self.is_same_camera(device, id))
        };
        let others = devices
            .iter()
            .filter(|device| device.kind == DeviceKind::Camera)
            .filter(|device| device.status != DeviceStatus::Unavailable && !known(device))
            .map(|device| CameraToShow {
                id: device.id.clone(),
                name: device.name.clone(),
                ready: false,
                locked: if device.status == DeviceStatus::PermissionRequired {
                    Some(copy::PERMISSION)
                } else if ready.len() >= MAX_READY {
                    Some(copy::FULL_LOCKED)
                } else {
                    None
                },
            });
        held.chain(others).collect()
    }

    /// The camera a layout with two cameras has to turn on first: none while a
    /// ready one can stand beside the main one, or the box waits for the scene's
    /// own, which is ready but away. The scene's own comes before the first one
    /// connected. The error says why there is none to show.
    fn camera_to_turn_on(
        &self,
        cameras: &[CameraToShow],
    ) -> Result<Option<CameraToShow>, &'static str> {
        if self.main_camera_id().is_none() {
            return Err(copy::NO_MAIN_CAMERA);
        }
        let scene = self.scenes.on_stream.as_deref();
        let scene = scene.and_then(|id| self.stored_scene(id));
        let own = self
            .own_second_camera(&self.capture.config["sources"], scene.as_ref())
            .flatten();
        let mut ready = cameras.iter().filter(|camera| camera.ready);
        if ready.any(|camera| own.as_ref() == Some(&camera.id) || self.is_plugged_in(&camera.id)) {
            return Ok(None);
        }
        let closed = || cameras.iter().filter(|camera| !camera.ready);
        let free = || closed().filter(|camera| camera.locked.is_none());
        let own = own.and_then(|own| {
            let device = ids::connected(&self.sources.devices.devices, &own)?;
            free().find(|camera| camera.id == device.id)
        });
        if let Some(camera) = own.or_else(|| free().next()) {
            return Ok(Some(camera.clone()));
        }
        match closed().find_map(|camera| camera.locked) {
            Some(why) => Err(why),
            // A ready one that is away gets its box when it is back.
            None if !cameras.is_empty() => Ok(None),
            None => Err(copy::ONE_CAMERA),
        }
    }

    pub(in crate::studio) fn second_camera_view(&self) -> SecondCameraView {
        let config = &self.capture.config;
        let cameras = self.cameras_to_show();
        let turn_on = self.camera_to_turn_on(&cameras);
        let two_on = is_two_camera_layout(&config["layout"]) && self.main_camera_id().is_some();
        let shown = config["sources"]["cameras"][0].as_str();
        let mut devices = self.sources.devices.devices.iter();
        let opening = self.scenes.switch.second_camera.opening.as_ref();
        SecondCameraView {
            two_on,
            shown: shown.filter(|_| two_on).map(str::to_string),
            connected: devices.any(|device| device.kind == DeviceKind::Camera),
            locked: turn_on.as_ref().err().copied(),
            turns_on: turn_on.ok().flatten().map(|camera| camera.name),
            opening: opening.map(|opening| opening.camera_id.clone()),
            to_add: cameras
                .iter()
                .filter(|camera| {
                    self.main_camera_id().is_some()
                        && canvas_with_camera(config, None, &camera.id).is_some()
                })
                .cloned()
                .collect(),
            cameras,
        }
    }

    /// The saved ready list without `camera`; empty with the main one alone,
    /// which is held without a list.
    fn ready_without(&self, camera: Option<&str>) -> Vec<String> {
        let settings = StudioSettings::load(self.settings.get(keys::SETTINGS));
        let main = self.main_camera_id();
        let mut list = ready_list(&ids_of(&saved_ready(&settings)), main);
        list.retain(|id| Some(id.as_str()) != camera);
        if list.iter().all(|id| Some(id.as_str()) == main) {
            list.clear();
        }
        list
    }

    /// Where a press for a second camera was made.
    fn scene_and_layout(&self) -> (Option<String>, LayoutTarget) {
        (
            self.scenes.on_stream.clone(),
            LayoutTarget::of(&self.capture.config["layout"]),
        )
    }

    /// Whether the scene on stream shows `camera` beside the main one in
    /// `layout`; yes for none.
    pub(super) fn scene_shows(&self, layout: &Value, camera: Option<&str>) -> bool {
        let scene = self.scenes.on_stream.as_deref();
        let scene = scene.and_then(|id| self.stored_scene(id));
        let sources = &self.capture.config["sources"];
        camera.is_none_or(|camera| {
            let shown = self.other_cameras_of(layout, sources, scene.as_ref());
            shown.iter().any(|id| id == camera)
        })
    }

    /// Whether another switch is on its way: it is the newer wish.
    fn goes_elsewhere(&self) -> bool {
        let switch = &self.scenes.switch;
        switch.pending_layout.is_some()
            || (switch.pending_id.is_some() && switch.pending_id != self.scenes.on_stream)
    }
}

impl<B: StudioBackend> Studio<B> {
    /// Before a layout with two cameras: turns the second one on when no ready
    /// one can stand there. `Ok(Some)` is the camera that was turned on;
    /// `Err(())` has said why the layout can't be shown.
    pub(super) async fn second_camera_for_layout(
        self: &Arc<Self>,
        preset: &str,
    ) -> Result<Option<String>, ()> {
        let camera = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let opening = inner.scenes.switch.second_camera.opening.as_ref();
            match opening.filter(|_| inner.main_camera_id().is_some()) {
                // This layout for the camera that is on its way.
                Some(opening) => Ok(Some(opening.camera_id.clone())),
                None => inner
                    .camera_to_turn_on(&inner.cameras_to_show())
                    .map(|camera| camera.map(|camera| camera.id)),
            }
        };
        match camera {
            Ok(None) => Ok(None),
            Ok(Some(camera)) => {
                let layout = LayoutTarget {
                    preset: preset.to_string(),
                    freeform: false,
                };
                self.turn_on(&camera, Some(layout))
                    .await
                    .map(Some)
                    .ok_or(())
            }
            Err(why) => {
                self.say_second_camera(why, None);
                Err(())
            }
        }
    }

    /// The camera, turned on when it isn't ready yet. `Err(())` when it
    /// didn't open, with the reason said. Another one that is on its way for an
    /// older press goes off.
    pub(super) async fn turned_on(self: &Arc<Self>, camera_id: &str) -> Result<(String, bool), ()> {
        let waits = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let opening = inner.scenes.switch.second_camera.opening.as_ref();
            opening.is_some_and(|opening| opening.camera_id == camera_id)
                || !inner.cameras_ready_now().iter().any(|id| id == camera_id)
        };
        if !waits {
            self.stop_opening().await;
            return Ok((camera_id.to_string(), false));
        }
        let opened = self.turn_on(camera_id, None).await;
        opened.map(|id| (id, true)).ok_or(())
    }

    /// Puts the camera on the ready list and waits for its first picture. The
    /// answer is its id; none when it didn't open, or nobody waits for it.
    async fn turn_on(
        self: &Arc<Self>,
        camera_id: &str,
        layout: Option<LayoutTarget>,
    ) -> Option<String> {
        self.wait_for_layout_proof().await;
        // The list is read and kept under the lock that says whose press it is:
        // two presses at once can't write over each other.
        let (turn, from, kept) = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let from = inner.scene_and_layout();
            // One that is on its way for an older press goes off for this one.
            let before = inner.scenes.switch.second_camera.opening.as_ref();
            let before = before.map(|opening| opening.camera_id.as_str());
            let list = (before != Some(camera_id)).then(|| {
                let mut list = inner.ready_without(before);
                if list.is_empty() {
                    list.extend(inner.main_camera_id().map(str::to_string));
                }
                if !list.iter().any(|id| id == camera_id) {
                    list.push(camera_id.to_string());
                }
                list
            });
            if list.as_ref().is_some_and(|list| list.len() > MAX_READY) {
                drop(guard);
                self.say_second_camera(copy::FULL_LOCKED, None);
                return None;
            }
            let kept = list.map(|list| inner.keep_ready_cameras(&list, &self.config.logger));
            let second = &mut inner.scenes.switch.second_camera;
            second.turn += 1;
            second.opening = Some(Opening {
                turn: second.turn,
                camera_id: camera_id.to_string(),
                layout,
            });
            (second.turn, from, kept)
        };
        self.publish();
        if let Some(kept) = kept
            && let Err(error) = self.send_kept_ready_cameras(kept).await
        {
            self.config.logger.warn(format!(
                "Studio: a second camera wasn't turned on: {} ({})",
                error.message, error.code
            ));
            if let Some(camera) = self.end_opening(turn) {
                self.turn_off_unused(&camera).await;
                self.say_second_camera(
                    copy::COULDNT_CHANGE_READY,
                    Some(live_sources::copy::TRY_AGAIN.to_string()),
                );
            }
            return None;
        }
        let opened = self.wait_for_pictures(turn, &from).await;
        if matches!(opened, Opened::NotOurs) {
            return None;
        }
        // None: a press made since the last look has the camera now.
        let id = self.end_opening(turn)?;
        match opened {
            Opened::Running => Some(id),
            Opened::NotOurs => None,
            Opened::Left => {
                self.turn_off_unused(&id).await;
                None
            }
            Opened::Failed(status) => {
                let name = {
                    let inner = self.lock();
                    let known = inner.camera_by_id(&id).name;
                    known.unwrap_or_else(|| copy::UNNAMED.to_string())
                };
                let why = status.and_then(|status| reason_line(&status.0, &status.1));
                self.turn_off_unused(&id).await;
                let why = why.unwrap_or_else(|| copy::failed(&name));
                self.say_second_camera(&copy::not_ready(&name), Some(why));
                None
            }
        }
    }

    async fn wait_for_pictures(&self, turn: u64, from: &(Option<String>, LayoutTarget)) -> Opened {
        let began = tokio::time::Instant::now();
        loop {
            let camera = match self.camera_waited_for(turn, from) {
                Ok(camera) => camera,
                Err(ended) => return ended,
            };
            let status = self.cameras_status().await.ok();
            let devices = self.lock().sources.devices.devices.clone();
            let all = status.map(|status| entries(&status, &devices));
            let all = all.unwrap_or_default();
            let mut ready = all.iter().filter(|entry| entry.ready);
            let entry = ready.find(|entry| entry.id == camera).cloned();
            let state = entry.as_ref().map(|entry| entry.state);
            let late = began.elapsed() >= OPEN_LIMIT;
            let kept_off = entry.as_ref().is_some_and(CameraEntry::is_kept_off);
            if state == Some(State::Running) {
                // The scene may have moved on while the backend answered.
                return match self.camera_waited_for(turn, from) {
                    Ok(_) => Opened::Running,
                    Err(ended) => ended,
                };
            }
            if state == Some(State::Failed) || kept_off || late {
                // The newest press answers for the camera, not this one.
                return match self.camera_waited_for(turn, from) {
                    Ok(_) => Opened::Failed(entry.map(|entry| Box::new((entry, all)))),
                    Err(ended) => ended,
                };
            }
            tokio::time::sleep(OPEN_POLL).await;
        }
    }

    /// The camera this press still waits for, by the id it goes by now.
    fn camera_waited_for(
        &self,
        turn: u64,
        from: &(Option<String>, LayoutTarget),
    ) -> Result<String, Opened> {
        let mut guard = self.lock();
        let inner = &mut *guard;
        inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
        let opening = inner.scenes.switch.second_camera.opening.as_ref();
        let Some(opening) = opening.filter(|opening| opening.turn == turn) else {
            return Err(Opened::NotOurs);
        };
        let camera = opening.camera_id.clone();
        if !inner.cameras_ready_now().contains(&camera) {
            // Turned off in Sources meanwhile.
            inner.scenes.switch.second_camera.opening = None;
            return Err(Opened::NotOurs);
        }
        let main = inner.main_camera_id();
        if main.is_none_or(|main| main == camera)
            || inner.goes_elsewhere()
            || inner.scene_and_layout() != *from
        {
            return Err(Opened::Left);
        }
        Ok(camera)
    }

    /// The camera, by the id it goes by now, if the press still had it.
    fn end_opening(&self, turn: u64) -> Option<String> {
        let ended = {
            let mut inner = self.lock();
            let opening = &mut inner.scenes.switch.second_camera.opening;
            opening.take_if(|opening| opening.turn == turn)
        };
        self.publish();
        ended.map(|opening| opening.camera_id)
    }

    /// A newer press that needs no camera opened: the one that is on its way
    /// goes off, and its press ends.
    pub(in crate::studio) async fn stop_opening(&self) {
        let opening = self.lock().scenes.switch.second_camera.opening.take();
        if let Some(opening) = opening {
            self.publish();
            self.turn_off_unused(&opening.camera_id).await;
        }
    }

    /// Whether there is a main camera to put another one beside; says so when
    /// there is none.
    pub(super) fn has_main_camera(&self) -> bool {
        let has = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            inner.main_camera_id().is_some()
        };
        if !has {
            self.say_second_camera(copy::NO_MAIN_CAMERA, None);
        }
        has
    }

    /// Turns a camera off again that a press turned on and no scene shows.
    pub(super) async fn turn_off_unused(&self, camera_id: &str) {
        let kept = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let switch = &inner.scenes.switch;
            // A newer press or a switch on its way may be about to show it.
            let opening = switch.second_camera.opening.as_ref();
            let wanted = opening.is_some_and(|opening| opening.camera_id == camera_id);
            let sources = &inner.capture.config["sources"];
            let shown = text(sources, "cameraId") == Some(camera_id)
                || super::camera_ids(sources.get("cameras"))
                    .iter()
                    .any(|id| id == camera_id);
            let listed = inner.cameras_ready_now().iter().any(|id| id == camera_id);
            if wanted || shown || !listed {
                return;
            }
            let list = inner.ready_without(Some(camera_id));
            inner.keep_ready_cameras(&list, &self.config.logger)
        };
        if let Err(error) = self.send_kept_ready_cameras(kept).await {
            self.config.logger.warn(format!(
                "Studio: a camera nobody waits for wasn't turned off: {} ({})",
                error.message, error.code
            ));
        }
    }

    /// The answer to a press: a toast, not an entry behind the bell.
    fn say_second_camera(&self, title: &str, detail: Option<String>) {
        let mut toast = ToastRequest::warning(title).id(TOAST_ID);
        if let Some(detail) = detail {
            toast = toast.description(detail);
        }
        self.post_press_answers(vec![NoticeCommand::Show(toast.finish())]);
    }

    /// Whether the canvas takes this camera, before it is turned on for it.
    pub(super) fn canvas_takes(&self, camera_id: &str) -> bool {
        let mut guard = self.lock();
        let inner = &mut *guard;
        inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
        let config: &Value = &inner.capture.config;
        inner.main_camera_id().is_some() && canvas_with_camera(config, None, camera_id).is_some()
    }
}
