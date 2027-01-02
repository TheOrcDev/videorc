//! Plan 279 M4: room on a full USB port for the camera going on air.
//!
//! A start of the main camera that the system refused, because the port it
//! shares is full, closes one camera that is only ready and tries again, until
//! it runs or none is left to close. Meanwhile the keeper opens nothing on that
//! port. A camera on air, or one a file records, never gives way.
//!
//! A scene's second camera asks for room the same way (W422), but only where the
//! system says for certain that the port is full, and never before the scene's
//! main camera has its place. The keeper starts it again for that, on its next
//! pass, when a scene shows it ([`CameraPool::room_may_help`]). If it asked in
//! vain, it asks no more until no scene shows it.
//!
//! A camera that gave way stays closed while the port is full, like any ready
//! camera without room on it (`super::usb_full_paused`), and the keeper opens it
//! again when the port has room. If the start came to nothing, that is at once,
//! and before any other ready camera on that port ([`Return`]).
use std::time::{Duration, Instant};

use videorc_protocol::cameras::PoolCameraReason;

use super::{CameraPool, LEFT_SCENE_GRACE, PoolState};
use crate::camera_topology::UsbBucketKey;
use crate::compositor::CamerasInUse;
use crate::preview_camera::{
    PreviewCameraSlot, camera_entry_view, camera_slot_id, confirm_usb_full, lift_usb_full_pause,
    pause_ready_camera_usb_full,
};
use crate::source_registry::SourceKey;
use crate::state::AppState;

/// A camera that takes longer to close doesn't hold up the one going on air.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// The way back of a camera that gave way for nothing. Two ready cameras that
/// open together on a port with one place left can both be refused, and then
/// both stay closed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Return {
    #[default]
    None,
    /// The keeper opens it on its next pass.
    Waits,
    /// It was started, and runs or is refused before anyone else has a turn.
    Opens,
}

/// What one start of a camera closed to get on its port.
pub(crate) struct PortRoom {
    state: AppState,
    camera_id: String,
    /// Not the main camera: a ready one, which gets room only while a scene
    /// shows it beside the main one.
    beside: bool,
    /// The port, while this keeps it free of ready cameras.
    held: Option<UsbBucketKey>,
    gave_way: Vec<PreviewCameraSlot>,
    /// A camera was asked to close, whether it did or not.
    asked: bool,
    try_again: bool,
    live: bool,
    /// [`Self::settle`] told each camera that gave way what follows.
    settled: bool,
}

enum Candidate {
    Close(SourceKey, PreviewCameraSlot),
    /// It just left the scene, or was just opened: the scene commit in flight
    /// may still show it.
    Wait(Duration),
}

impl PortRoom {
    pub(crate) fn new(state: &AppState, camera_id: &str, beside: bool) -> Self {
        Self {
            state: state.clone(),
            camera_id: camera_id.to_string(),
            beside,
            held: None,
            gave_way: Vec::new(),
            asked: false,
            try_again: false,
            live: false,
            settled: false,
        }
    }

    /// Whether [`Self::make`] closed a camera since the last look.
    pub(crate) fn take_try_again(&mut self) -> bool {
        std::mem::take(&mut self.try_again)
    }

    /// `camera` was refused for `reason`: close one ready camera on its port.
    /// `false` when there is none, and for a `recovery` (or any start of a
    /// second camera) of one that did not start with that room either, so
    /// repeated tries never close and open the ready cameras in turns.
    pub(crate) async fn make(
        &mut self,
        camera: &PreviewCameraSlot,
        reason: &PoolCameraReason,
        recovery: bool,
    ) -> bool {
        let PoolCameraReason::UsbFull { suspected, .. } = reason else {
            return false;
        };
        // A guess is not enough to close a camera for a second one.
        if self.beside && *suspected {
            return false;
        }
        let Some(port) = self.state.camera_topology_for(&self.camera_id).bucket_key() else {
            return false;
        };
        {
            let mut pool = self.state.cameras.lock();
            if (recovery || self.beside) && pool.no_room_helped.contains(&self.camera_id) {
                return false;
            }
            if self.held.is_none() {
                pool.held_ports.push(port.clone());
                self.held = Some(port.clone());
            }
        }
        loop {
            let used = crate::compositor::cameras_in_use(&self.state).await;
            let cameras = &self.state.cameras;
            cameras.note_on_air(&used.on_air);
            if self.beside
                && (!cameras.is_among(&used.on_air, &self.camera_id)
                    || cameras
                        .main_goes_first(&self.state, camera, &port, &used.on_air)
                        .await)
            {
                return false;
            }
            match self.next(camera, &port, &used.all) {
                None => return false,
                Some(Candidate::Wait(rest)) => tokio::time::sleep(rest).await,
                Some(Candidate::Close(key, slot)) => {
                    self.asked = true;
                    let reason = PoolCameraReason::UsbFull {
                        other_camera_ids: vec![self.camera_id.clone()],
                        suspected: *suspected,
                    };
                    tracing::info!(
                        "Camera {} gives way on a full USB port to {}, which goes on air.",
                        key.id,
                        self.camera_id
                    );
                    let closed = tokio::time::timeout(
                        CLOSE_TIMEOUT,
                        pause_ready_camera_usb_full(&self.state, &slot, key.id, reason),
                    )
                    .await;
                    if let Some(reopen) = self.state.cameras.lock().reopen_of(&slot) {
                        reopen.pausing = false;
                    }
                    let freed = !self
                        .state
                        .camera_reservations
                        .has_reservation(camera_slot_id(&slot));
                    if closed.is_err() || !freed {
                        return false;
                    }
                    self.gave_way.push(slot);
                    self.try_again = true;
                    return true;
                }
            }
        }
    }

    /// The next camera to close, marked so that the keeper leaves it alone.
    fn next(
        &self,
        camera: &PreviewCameraSlot,
        port: &UsbBucketKey,
        used: &[String],
    ) -> Option<Candidate> {
        let mut pool = self.state.cameras.lock();
        let (key, slot, rest) = pool.only_ready_on(&self.state, camera, port, used)?;
        if !rest.is_zero() {
            return Some(Candidate::Wait(rest));
        }
        pool.reopen_of(&slot)?.pausing = true;
        Some(Candidate::Close(key, slot))
    }

    /// The start is over. Once the camera runs, the port is known to be full
    /// for the ones that gave way. If it does not, they open again, ahead of
    /// the other ready cameras. The refused camera is not started again, as a
    /// new revision of the port would do: that start could take the place of
    /// the one coming back.
    pub(crate) async fn settle(mut self, live: bool) {
        self.live = live;
        for slot in &self.gave_way {
            if live {
                confirm_usb_full(&self.state, slot, &self.camera_id).await;
            } else {
                lift_usb_full_pause(slot).await;
            }
            if let Some(reopen) = self.state.cameras.lock().reopen_of(slot) {
                if live {
                    reopen.returns = Return::None;
                } else {
                    reopen.returns = Return::Waits;
                    reopen.retry_at = None;
                }
            }
        }
        self.settled = true;
    }
}

/// Also when the start panicked or was called off: the port is let go, and what
/// gave way for nothing comes back.
impl Drop for PortRoom {
    fn drop(&mut self) {
        let Some(port) = self.held.take() else {
            return;
        };
        let in_vain = !self.live && !self.gave_way.is_empty();
        // The keeper starts a second camera again by itself: one answer is
        // enough, also when the camera asked to close did not.
        let no_help = in_vain || (self.beside && !self.live && self.asked);
        {
            let mut pool = self.state.cameras.lock();
            if let Some(at) = pool.held_ports.iter().position(|held| *held == port) {
                pool.held_ports.remove(at);
            }
            if no_help {
                pool.no_room_helped.insert(self.camera_id.clone());
            } else if self.live {
                pool.no_room_helped.clear();
            }
        }
        if in_vain && !self.settled {
            self.state
                .camera_reservations
                .note_topology_or_ready_change();
        }
        self.state.cameras.wake();
    }
}

impl CameraPool {
    /// Whether a camera going on air is being given the port `camera_id` is on.
    pub(super) fn port_is_held(&self, state: &AppState, camera_id: &str) -> bool {
        // Almost always empty, and a topology may have to be read.
        if self.lock().held_ports.is_empty() {
            return false;
        }
        let port = state.camera_topology_for(camera_id).bucket_key();
        port.is_some_and(|port| self.lock().held_ports.contains(&port))
    }

    /// Whether a ready camera that is not open has to let another one on its
    /// port come back first.
    pub(super) fn lets_one_return_first(
        &self,
        state: &AppState,
        camera_id: &str,
        camera: &PreviewCameraSlot,
    ) -> bool {
        let pool = self.lock();
        let mut returning = pool
            .beside
            .values()
            .filter(|beside| beside.reopen.returns != Return::None)
            .peekable();
        // Almost always none, and a topology may have to be read. The ones that
        // gave way together had their places side by side.
        if returning.peek().is_none()
            || returning.any(|beside| std::sync::Arc::ptr_eq(&beside.slot, camera))
        {
            return false;
        }
        let port = state.camera_topology_for(camera_id).bucket_key();
        port.is_some()
            && pool.beside.iter().any(|(key, beside)| {
                beside.reopen.returns != Return::None
                    && state.camera_topology_for(&key.id).bucket_key() == port
            })
    }

    /// Nobody waits for `camera` any longer: it runs again, was refused, or is
    /// not wanted open now. Only after a look at the camera that is younger than
    /// its [`Return`]: an older one still shows it paused.
    pub(super) fn end_return(&self, camera: &PreviewCameraSlot) {
        if let Some(reopen) = self.lock().reopen_of(camera) {
            reopen.returns = Return::None;
        }
    }

    pub(super) fn is_among(&self, cameras: &[String], camera_id: &str) -> bool {
        let pool = self.lock();
        cameras.iter().any(|id| pool.same_camera(id, camera_id))
    }

    /// The moment a camera beside the main one leaves the scenes counts from
    /// the first look that no longer finds it there.
    pub(super) fn note_on_air(&self, on_air: &[String]) {
        let mut pool = self.lock();
        let shown: Vec<SourceKey> = pool
            .beside
            .keys()
            .filter(|key| on_air.iter().any(|id| pool.same_camera(id, &key.id)))
            .cloned()
            .collect();
        for (key, beside) in &mut pool.beside {
            let is_on_air = shown.contains(key);
            if is_on_air || beside.on_air {
                beside.left_scene_at = Instant::now();
            }
            beside.on_air = is_on_air;
        }
    }

    /// Whether the scene's main camera is on `port` and still without its
    /// place there: a second one must not take it. Not when `camera` is the
    /// main one itself by now, nor when the main one failed for another reason.
    async fn main_goes_first(
        &self,
        state: &AppState,
        camera: &PreviewCameraSlot,
        port: &UsbBucketKey,
        on_air: &[String],
    ) -> bool {
        let (main_id, main) = {
            let pool = self.lock();
            let Some(key) = pool.main_key.as_ref() else {
                return false;
            };
            if std::sync::Arc::ptr_eq(&pool.main, camera)
                || pool.no_room_helped.contains(&key.id)
                || !on_air.iter().any(|id| pool.same_camera(id, &key.id))
            {
                return false;
            }
            (key.id.clone(), std::sync::Arc::clone(&pool.main))
        };
        if state.camera_topology_for(&main_id).bucket_key().as_ref() != Some(port) {
            return false;
        }
        let view = camera_entry_view(&main).await;
        let refused = matches!(
            view.bandwidth_reason,
            Some(PoolCameraReason::UsbFull { .. })
        );
        !view.active && (view.busy || refused) && !view.unplugged && !view.lent_to_talk_show
    }

    /// A camera no scene shows any more may ask for room again next time.
    pub(super) fn forget_no_room_helped(&self, on_air: &[String]) {
        let mut pool = self.lock();
        if pool.no_room_helped.is_empty() {
            return;
        }
        let mut asked = std::mem::take(&mut pool.no_room_helped);
        asked.retain(|asked| {
            pool.main_key.as_ref().is_some_and(|main| main.id == *asked)
                || on_air.iter().any(|id| pool.same_camera(id, asked))
        });
        pool.no_room_helped = asked;
    }

    /// Whether a second camera of a scene, closed for a full port, is worth
    /// another start: one that is only ready holds the port and was not asked
    /// in vain yet.
    pub(super) async fn room_may_help(
        &self,
        state: &AppState,
        camera_id: &str,
        camera: &PreviewCameraSlot,
        used: &CamerasInUse,
    ) -> bool {
        let Some(port) = state.camera_topology_for(camera_id).bucket_key() else {
            return false;
        };
        if self
            .main_goes_first(state, camera, &port, &used.on_air)
            .await
        {
            return false;
        }
        let pool = self.lock();
        !pool.no_room_helped.contains(camera_id)
            && pool
                .only_ready_on(state, camera, &port, &used.all)
                .is_some()
    }
}

impl PoolState {
    /// The open camera on `port` to close first, other than `camera` and the
    /// ones `used`: one nobody asked for any more, then the ready list from its
    /// end. With it, how long the scene commit in flight may still show it.
    fn only_ready_on(
        &self,
        state: &AppState,
        camera: &PreviewCameraSlot,
        port: &UsbBucketKey,
        used: &[String],
    ) -> Option<(SourceKey, PreviewCameraSlot, Duration)> {
        self.beside
            .iter()
            .filter(|(key, beside)| {
                !std::sync::Arc::ptr_eq(&beside.slot, camera)
                    && !beside.reopen.pausing
                    && !used.iter().any(|id| self.same_camera(id, &key.id))
                    && state
                        .camera_reservations
                        .has_reservation(camera_slot_id(&beside.slot))
                    && state.camera_topology_for(&key.id).bucket_key().as_ref() == Some(port)
            })
            .max_by_key(|(key, _)| {
                self.ready
                    .iter()
                    .position(|ready| self.same_camera(&ready.id, &key.id))
                    .unwrap_or(usize::MAX)
            })
            .map(|(key, beside)| {
                let rest = LEFT_SCENE_GRACE.saturating_sub(beside.left_scene_at.elapsed());
                (key.clone(), std::sync::Arc::clone(&beside.slot), rest)
            })
    }

    #[cfg(test)]
    pub(super) fn holds_no_port(&self) -> bool {
        self.held_ports.is_empty()
    }
}
