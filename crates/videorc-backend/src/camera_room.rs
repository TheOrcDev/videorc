//! Plan 279 M4: room on a full USB port for the camera going on air.
//!
//! A start of the main camera that the system refused, because the port it
//! shares is full, closes one camera that is only ready and tries again, until
//! it runs or none is left to close. Meanwhile the keeper opens nothing on that
//! port. A camera on air, or one a file records, never gives way.
//!
//! A camera that gave way stays closed while the port is full, like any ready
//! camera without room on it (`super::usb_full_paused`), and the keeper opens it
//! again when the port has room. If the start came to nothing, that is at once.
use std::time::Duration;

use videorc_protocol::cameras::PoolCameraReason;

use super::{CameraPool, LEFT_SCENE_GRACE, PoolState};
use crate::camera_topology::UsbBucketKey;
use crate::preview_camera::{
    PreviewCameraSlot, camera_slot_id, confirm_usb_full, pause_ready_camera_usb_full,
};
use crate::source_registry::SourceKey;
use crate::state::AppState;

/// A camera that takes longer to close doesn't hold up the one going on air.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// What one start of the main camera closed to get on its port.
pub(crate) struct PortRoom {
    state: AppState,
    camera_id: String,
    /// The port, while this keeps it free of ready cameras.
    held: Option<UsbBucketKey>,
    gave_way: Vec<PreviewCameraSlot>,
    try_again: bool,
    live: bool,
}

enum Candidate {
    Close(SourceKey, PreviewCameraSlot),
    /// It just left the scene, or was just opened: the scene commit in flight
    /// may still show it.
    Wait(Duration),
}

impl PortRoom {
    pub(crate) fn new(state: &AppState, camera_id: &str) -> Self {
        Self {
            state: state.clone(),
            camera_id: camera_id.to_string(),
            held: None,
            gave_way: Vec::new(),
            try_again: false,
            live: false,
        }
    }

    /// Whether [`Self::make`] closed a camera since the last look.
    pub(crate) fn take_try_again(&mut self) -> bool {
        std::mem::take(&mut self.try_again)
    }

    /// `camera` was refused for `reason`: close one ready camera on its port.
    /// `false` when there is none, and for a `recovery` of a camera that did
    /// not start with that room either, so repeated tries never close and open
    /// the ready cameras in turns.
    pub(crate) async fn make(
        &mut self,
        camera: &PreviewCameraSlot,
        reason: &PoolCameraReason,
        recovery: bool,
    ) -> bool {
        let PoolCameraReason::UsbFull { suspected, .. } = reason else {
            return false;
        };
        let Some(port) = self.state.camera_topology_for(&self.camera_id).bucket_key() else {
            return false;
        };
        {
            let mut pool = self.state.cameras.lock();
            if recovery && pool.no_room_helped.as_ref() == Some(&self.camera_id) {
                return false;
            }
            if self.held.is_none() {
                pool.held_ports.push(port.clone());
                self.held = Some(port.clone());
            }
        }
        loop {
            let used = crate::compositor::cameras_in_use(&self.state).await.all;
            match self.next(camera, &port, &used) {
                None => return false,
                Some(Candidate::Wait(rest)) => tokio::time::sleep(rest).await,
                Some(Candidate::Close(key, slot)) => {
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

    /// The next camera to close, marked so that the keeper leaves it alone: one
    /// nobody asked for any more, then the ready list from its end.
    fn next(
        &self,
        camera: &PreviewCameraSlot,
        port: &UsbBucketKey,
        used: &[String],
    ) -> Option<Candidate> {
        let mut pool = self.state.cameras.lock();
        let (key, slot, rest) = pool
            .beside
            .iter()
            .filter(|(key, beside)| {
                !std::sync::Arc::ptr_eq(&beside.slot, camera)
                    && !beside.reopen.pausing
                    && !used.iter().any(|id| pool.same_camera(id, &key.id))
                    && self
                        .state
                        .camera_reservations
                        .has_reservation(camera_slot_id(&beside.slot))
                    && self
                        .state
                        .camera_topology_for(&key.id)
                        .bucket_key()
                        .as_ref()
                        == Some(port)
            })
            .max_by_key(|(key, _)| {
                pool.ready
                    .iter()
                    .position(|ready| pool.same_camera(&ready.id, &key.id))
                    .unwrap_or(usize::MAX)
            })
            .map(|(key, beside)| {
                let rest = LEFT_SCENE_GRACE.saturating_sub(beside.left_scene_at.elapsed());
                (key.clone(), std::sync::Arc::clone(&beside.slot), rest)
            })?;
        if !rest.is_zero() {
            return Some(Candidate::Wait(rest));
        }
        pool.reopen_of(&slot)?.pausing = true;
        Some(Candidate::Close(key, slot))
    }

    /// The start is over. Once the camera runs, the port is known to be full
    /// for the ones that gave way.
    pub(crate) async fn settle(mut self, live: bool) {
        self.live = live;
        if live {
            for slot in &self.gave_way {
                confirm_usb_full(&self.state, slot, &self.camera_id).await;
            }
        }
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
        {
            let mut pool = self.state.cameras.lock();
            if let Some(at) = pool.held_ports.iter().position(|held| *held == port) {
                pool.held_ports.remove(at);
            }
            if in_vain {
                pool.no_room_helped = Some(self.camera_id.clone());
            } else if self.live {
                pool.no_room_helped = None;
            }
        }
        if in_vain {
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
}

impl PoolState {
    #[cfg(test)]
    pub(super) fn holds_no_port(&self) -> bool {
        self.held_ports.is_empty()
    }
}
