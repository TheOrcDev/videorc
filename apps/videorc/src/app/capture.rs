//! Main's capture state (plan 260 S2.6a): the backend's `recording.status`
//! merged with `cloud.state` (`CloudRoomActivity`) via `guard_capture_state`,
//! one watch the guards read. The display sleep guard holds while a session
//! writes, streams, or runs in a cloud room; a permission grant's backend
//! restart and Reopen Videorc wait while capture is active or unknown. A lost
//! connection is unknown.

#[cfg(debug_assertions)]
use std::sync::{Mutex, OnceLock};

use tokio::sync::{broadcast, watch};
use videorc_app_core::BackendEvent;
use videorc_app_core::desktop::capture_state::{
    CloudRoomActivity, MainCaptureState, guard_capture_state,
};

#[cfg(debug_assertions)]
struct SmokeCaptureControl {
    tx: watch::Sender<MainCaptureState>,
    override_state: Option<MainCaptureState>,
    local: MainCaptureState,
    room: Option<CloudRoomActivity>,
    /// A room the smoke seeded: held until it clears it, not replaced by
    /// the real (no) room each backend status republishes (on Windows the
    /// clips ring sends those mid-check).
    seeded_room: bool,
}

#[cfg(debug_assertions)]
static SMOKE_CAPTURE: OnceLock<Mutex<Option<SmokeCaptureControl>>> = OnceLock::new();

#[cfg(debug_assertions)]
fn smoke_capture_slot() -> &'static Mutex<Option<SmokeCaptureControl>> {
    SMOKE_CAPTURE.get_or_init(|| Mutex::new(None))
}

#[cfg(debug_assertions)]
fn publish(
    tx: &watch::Sender<MainCaptureState>,
    local: MainCaptureState,
    room: Option<CloudRoomActivity>,
) {
    let mut slot = smoke_capture_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let next = if let Some(ctrl) = slot.as_mut() {
        ctrl.local = local;
        if !ctrl.seeded_room {
            ctrl.room = room;
        }
        ctrl.override_state
            .unwrap_or_else(|| guard_capture_state(local, ctrl.room))
    } else {
        guard_capture_state(local, room)
    };
    tx.send_if_modified(|state| {
        let changed = *state != next;
        *state = next;
        changed
    });
}

#[cfg(not(debug_assertions))]
fn publish(
    tx: &watch::Sender<MainCaptureState>,
    local: MainCaptureState,
    room: Option<CloudRoomActivity>,
) {
    let next = guard_capture_state(local, room);
    tx.send_if_modified(|state| {
        let changed = *state != next;
        *state = next;
        changed
    });
}

/// Debug-only smoke seam: overrides the effective guarded capture state
/// (or feeds a synthetic `CloudRoomActivity` through `guard_capture_state`)
/// so `DisplaySleepGuard` and `PermissionRestarts` can be verified live.
#[cfg(debug_assertions)]
pub fn smoke_set_override(override_state: Option<MainCaptureState>) -> Option<MainCaptureState> {
    let mut slot = smoke_capture_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let ctrl = slot.as_mut()?;
    ctrl.override_state = override_state;
    let next = override_state.unwrap_or_else(|| guard_capture_state(ctrl.local, ctrl.room));
    ctrl.tx.send_if_modified(|state| {
        let changed = *state != next;
        *state = next;
        changed
    });
    Some(next)
}

/// Debug-only smoke seam: feeds a synthetic `cloud.state` room activity while
/// preserving the real `guard_capture_state(local, room)` policy.
#[cfg(debug_assertions)]
pub fn smoke_set_cloud_room(room: Option<CloudRoomActivity>) -> Option<MainCaptureState> {
    let mut slot = smoke_capture_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let ctrl = slot.as_mut()?;
    ctrl.room = room;
    ctrl.seeded_room = room.is_some();
    let effective_local = if ctrl.local == MainCaptureState::Unknown {
        MainCaptureState::Idle
    } else {
        ctrl.local
    };
    let next = ctrl
        .override_state
        .unwrap_or_else(|| guard_capture_state(effective_local, room));
    ctrl.tx.send_if_modified(|state| {
        let changed = *state != next;
        *state = next;
        changed
    });
    Some(next)
}

/// Follows the backend's events on the core's runtime. Unknown until the
/// first status arrives.
pub fn follow(
    runtime: &tokio::runtime::Handle,
    mut events: broadcast::Receiver<BackendEvent>,
) -> watch::Receiver<MainCaptureState> {
    let (state_tx, state) = watch::channel(MainCaptureState::Unknown);
    #[cfg(debug_assertions)]
    {
        *smoke_capture_slot()
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(SmokeCaptureControl {
            tx: state_tx.clone(),
            override_state: None,
            local: MainCaptureState::Unknown,
            room: None,
            seeded_room: false,
        });
    }
    runtime.spawn(async move {
        let mut local = MainCaptureState::Unknown;
        let mut room: Option<CloudRoomActivity> = None;
        loop {
            match events.recv().await {
                Ok(BackendEvent::RecordingStatus(status)) => {
                    local = MainCaptureState::from_status(&status);
                }
                Ok(BackendEvent::Untyped { event, payload }) if event == "cloud.state" => {
                    room = CloudRoomActivity::from_cloud_status(&payload);
                }
                Ok(BackendEvent::ConnectionClosed { .. }) => {
                    local = MainCaptureState::Unknown;
                    room = None;
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
            publish(&state_tx, local, room);
        }
    });
    state
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use videorc_protocol::{RecordingState, RecordingStatus};

    fn idle_status() -> RecordingStatus {
        RecordingStatus {
            state: RecordingState::Idle,
            session_id: None,
            output_path: None,
            stream_url: None,
            started_at: None,
            audio_tracks: Vec::new(),
            pipeline: None,
            duration_ms: None,
            message: None,
            replay_only: false,
            accepts_live_scene_edits: None,
        }
    }

    #[test]
    fn cloud_room_activity_guards_idle_local_capture() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (tx, rx) = broadcast::channel(16);
        let mut watch = follow(rt.handle(), rx);

        rt.block_on(async {
            tx.send(BackendEvent::RecordingStatus(Box::new(idle_status())))
                .unwrap();
            watch.changed().await.unwrap();
            assert_eq!(*watch.borrow(), MainCaptureState::Idle);

            tx.send(BackendEvent::Untyped {
                event: "cloud.state".into(),
                payload: json!({
                    "room": { "phase": "open", "live": true },
                    "onAir": { "thisDevice": true, "waiting": false }
                }),
            })
            .unwrap();
            watch.changed().await.unwrap();
            assert_eq!(*watch.borrow(), MainCaptureState::Streaming);

            tx.send(BackendEvent::Untyped {
                event: "cloud.state".into(),
                payload: json!({
                    "room": { "phase": "open", "live": false },
                    "recording": { "active": true }
                }),
            })
            .unwrap();
            watch.changed().await.unwrap();
            assert_eq!(*watch.borrow(), MainCaptureState::Recording);

            tx.send(BackendEvent::Untyped {
                event: "cloud.state".into(),
                payload: json!({ "room": { "phase": "closed" } }),
            })
            .unwrap();
            watch.changed().await.unwrap();
            assert_eq!(*watch.borrow(), MainCaptureState::Idle);
        });
    }
}
