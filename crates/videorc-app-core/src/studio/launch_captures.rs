//! Electron's launch `refreshPreview` on every platform (W175, W62): the
//! scene load commits the scene but opens no capture, so without this the
//! saved scene's camera stayed dark until a scene switch or a camera pick,
//! and a camera scene's Record waited on a camera nobody opened.
//!
//! The scene's captures start once per backend connection (a restart or an
//! adopted backend holds none of the last one's captures), once the scene,
//! the device list and the workspace are ready, and again when the picked
//! camera comes back Available, as Electron's device-list effect does. A
//! pick starts its own capture, so a changed pick never starts them here.

use tokio::sync::watch;

use super::preview_scene::preview_scene_request;
use super::{Studio, StudioBackend, StudioSnapshot};

/// When the scene's captures are due.
#[derive(Debug, Default)]
pub struct LaunchCaptures {
    /// The connection they were last started on.
    started_on: Option<u64>,
    /// The scene's camera at the last ready look, and whether it was the
    /// working pick and Available then.
    camera: Option<(String, bool)>,
}

impl LaunchCaptures {
    /// Whether to start the scene's captures now. `workspace`: first-run
    /// setup is decided and closed (Electron never starts them under it).
    pub fn due(&mut self, snapshot: &StudioSnapshot, workspace: bool) -> bool {
        // CodeRabbit on #2734: a scene before `devices.list` answered
        // started the screen and skipped the camera for good.
        if !workspace
            || !snapshot.sources.devices_known
            || preview_scene_request(snapshot, false).is_none()
        {
            return false;
        }
        let camera = picked_camera(snapshot);
        let came_back = matches!(
            (&self.camera, &camera),
            (Some((before, false)), Some((now, true))) if before == now
        );
        self.camera = camera;
        let generation = snapshot.connection_generation;
        if self.started_on == Some(generation) && !came_back {
            return false;
        }
        self.started_on = Some(generation);
        true
    }
}

/// The scene's camera, and whether it is the working pick and Available.
/// The reconcile parks a pick that went away in `wantedCameraId` and puts it
/// back when it returns, starting nothing; that return is due here.
fn picked_camera(snapshot: &StudioSnapshot) -> Option<(String, bool)> {
    let sources = &snapshot.settings.capture_doc["sources"];
    let id = |key: &str| sources[key].as_str().filter(|id| !id.is_empty());
    if let Some(id) = id("cameraId") {
        let available = snapshot.sources.devices.devices.iter().any(|device| {
            device.id == id
                && device.kind == videorc_protocol::DeviceKind::Camera
                && device.status == videorc_protocol::DeviceStatus::Available
        });
        return Some((id.to_string(), available));
    }
    if sources["cameraOff"] == serde_json::Value::Bool(true) {
        return None;
    }
    id("wantedCameraId").map(|id| (id.to_string(), false))
}

impl<B: StudioBackend> Studio<B> {
    /// Starts the scene's captures whenever [`LaunchCaptures`] says they
    /// are due, for as long as the Studio and `surface` live. `workspace`
    /// reads the first-run surface.
    pub async fn follow_launch_captures<S: Send + Sync>(
        &self,
        mut surface: watch::Receiver<S>,
        workspace: impl Fn(&S) -> bool + Send,
    ) {
        let mut snapshots = self.watch();
        let mut launch = LaunchCaptures::default();
        loop {
            let due = {
                let snapshot = snapshots.borrow_and_update();
                let shown = workspace(&surface.borrow_and_update());
                launch.due(&snapshot, shown)
            };
            if due {
                self.start_scene_captures().await;
            }
            tokio::select! {
                changed = snapshots.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                changed = surface.changed() => {
                    if changed.is_err() {
                        // The window is gone: nothing to start for.
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LaunchCaptures;
    use crate::studio::test_support::ready_snapshot;

    #[test]
    fn the_launch_start_waits_for_the_scene_the_device_list_and_setup() {
        let mut snapshot = ready_snapshot();
        let mut launch = LaunchCaptures::default();
        // Tokio can receive the hydrated scene before GPUI decides about
        // setup, and before `devices.list` answered.
        assert!(!launch.due(&snapshot, false));
        assert!(!launch.due(&snapshot, true), "no device list yet");
        snapshot.sources.devices_known = true;
        snapshot.sources.working_sources_reconciled = false;
        assert!(!launch.due(&snapshot, true), "no scene yet");
        snapshot.sources.working_sources_reconciled = true;
        assert!(launch.due(&snapshot, true));
        assert!(!launch.due(&snapshot, true), "once per connection");
        snapshot.connection_generation += 1;
        assert!(launch.due(&snapshot, true), "a new backend");
    }
}
