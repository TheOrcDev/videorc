//! Camera sync in the Studio (plan 279 M8): the check's requests and what is
//! saved of it. The rules and the words are [`crate::cameras::sync`]'s.

use serde::Deserialize;
use serde_json::{Value, json};
use videorc_protocol::cameras::CameraSyncCheckParams;
use videorc_protocol::{Device, DeviceKind, DeviceStatus};

use super::cameras::{list_to_send, saved_ready};
use super::settings::{StudioSettings, keys};
use super::{Connection, Studio, StudioBackend, StudioSnapshot};
use crate::cameras::ids;
use crate::cameras::sync::{
    self, CHECK_CANCEL_METHOD, CHECK_GET_METHOD, CHECK_START_METHOD, CameraSyncCheckStatus,
    CameraSyncResult, CameraSyncs, CheckMicrophone, CheckNeeds,
};
use crate::client::RpcError;

fn text<'a>(sources: &'a Value, key: &str) -> Option<&'a str> {
    sources[key].as_str().filter(|text| !text.is_empty())
}

/// What Camera sync sets the microphone to with these settings; `None` while
/// Microphone sync is the streamer's own.
pub fn microphone_ms(studio: &StudioSettings, sources: &Value, devices: &[Device]) -> Option<i32> {
    let saved: Vec<_> = saved_ready(studio)
        .into_iter()
        .map(|camera| camera.id)
        .collect();
    let ready = list_to_send(&saved, text(sources, "cameraId"))?;
    sync::microphone_ms(&ready, &CameraSyncs::of(studio), devices)
}

/// What the check needs, as the Studio stands.
pub fn check_needs(snapshot: &StudioSnapshot, room_open: bool) -> CheckNeeds {
    let sources = &snapshot.settings.capture_doc["sources"];
    let devices = &snapshot.sources.devices.devices;
    let microphone = text(sources, "microphoneId").map(|id| {
        let device = devices
            .iter()
            .find(|device| device.kind == DeviceKind::Microphone && device.id == id);
        CheckMicrophone {
            id: id.to_string(),
            name: device
                .map(|device| device.name.as_str())
                .or_else(|| text(sources, "microphoneName"))
                .unwrap_or(crate::cameras::sync_copy::MICROPHONE)
                .to_string(),
            allowed: device.is_none_or(|it| it.status != DeviceStatus::PermissionRequired),
        }
    });
    CheckNeeds {
        connected: matches!(snapshot.connection, Connection::Connected { .. }),
        recording_or_live: snapshot.session.is_session_active(),
        room_open,
        microphone,
        muted: snapshot.settings.capture.audio.microphone_muted,
    }
}

/// Keeps Clips off while a check is asked for or runs. The answer and the
/// events come different ways, so an end can be heard before its start.
#[derive(Debug, Default)]
pub(super) struct SyncCheckHold {
    asked: u32,
    running: Option<u64>,
    /// The newest check that is over.
    ended: u64,
}

impl SyncCheckHold {
    pub(super) fn held(&self) -> bool {
        self.asked > 0 || self.running.is_some()
    }

    fn heard(&mut self, status: &CameraSyncCheckStatus) {
        if !status.phase.is_running() {
            self.ended = self.ended.max(status.check);
        } else if status.check > self.ended {
            self.running = self.running.max(Some(status.check));
        }
        self.running = self.running.filter(|check| *check > self.ended);
    }

    /// The backend went away; the next one counts its checks from the start.
    pub(super) fn forget_backend(&mut self) {
        self.running = None;
        self.ended = 0;
    }
}

/// A request for a check, until it is answered or dropped.
struct AskedForCheck<'a, B: StudioBackend>(&'a Studio<B>);

impl<'a, B: StudioBackend> AskedForCheck<'a, B> {
    fn new(studio: &'a Studio<B>) -> Self {
        studio.change_sync_check_hold(|hold| hold.asked += 1);
        Self(studio)
    }
}

impl<B: StudioBackend> Drop for AskedForCheck<'_, B> {
    fn drop(&mut self) {
        self.0.change_sync_check_hold(|hold| hold.asked -= 1);
    }
}

impl<B: StudioBackend> Studio<B> {
    /// [`check_needs`] now.
    pub fn sync_check_needs(&self) -> CheckNeeds {
        check_needs(&self.snapshot(), self.talk_show_room_open())
    }

    /// Clips step aside until the check is over: they have the microphone.
    pub async fn start_sync_check(
        &self,
        microphone_id: &str,
    ) -> Result<CameraSyncCheckStatus, RpcError> {
        let params = CameraSyncCheckParams {
            microphone_id: microphone_id.to_string(),
        };
        let _asked = AskedForCheck::new(self);
        self.clips_step_aside_for_sync_check().await;
        self.sync_check_request(CHECK_START_METHOD, json!(params))
            .await
    }

    /// The backend's newest check, whoever started it.
    pub async fn sync_check(&self) -> Result<CameraSyncCheckStatus, RpcError> {
        self.sync_check_request(CHECK_GET_METHOD, json!({})).await
    }

    async fn sync_check_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<CameraSyncCheckStatus, RpcError> {
        let answer = self.backend().scene_request(method, params).await?;
        let status = serde_json::from_value(answer)
            .map_err(|error| RpcError::new(method, "invalid-response", error.to_string()))?;
        self.change_sync_check_hold(|hold| hold.heard(&status));
        Ok(self.check_with_own_ids(status))
    }

    /// [`sync::CHECK_CHANGED_EVENT`], for the hold on Clips.
    pub(super) fn sync_check_changed(&self, payload: &Value) {
        if let Ok(status) = CameraSyncCheckStatus::deserialize(payload) {
            self.change_sync_check_hold(|hold| hold.heard(&status));
        }
    }

    /// A check as the backend tells it, in the app's own ids
    /// ([`Self::status_with_own_ids`]).
    pub fn check_with_own_ids(&self, mut status: CameraSyncCheckStatus) -> CameraSyncCheckStatus {
        let mut guard = self.lock();
        let inner = &mut *guard;
        inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
        ids::name_check(&mut status, inner.own_camera_id());
        status
    }

    pub async fn cancel_sync_check(&self) {
        if let Err(error) = self
            .backend()
            .scene_request(CHECK_CANCEL_METHOD, json!({}))
            .await
        {
            self.config.logger.warn(format!(
                "Studio: the Sync check wasn't cancelled: {} ({})",
                error.message, error.code
            ));
        }
    }

    /// Saves what a check found and lines the cameras up with it.
    pub async fn use_sync_results(&self, results: &[CameraSyncResult]) {
        let at = (self.config.clock)();
        self.change_syncs(|studio, devices| sync::save_results(studio, devices, results, &at))
            .await;
    }

    /// Shows a camera later (+) or earlier (−) by hand.
    pub async fn set_camera_trim(&self, camera_id: &str, trim_ms: i32) {
        self.change_syncs(|studio, devices| sync::save_trim(studio, devices, camera_id, trim_ms))
            .await;
    }

    /// The save comes first: a backend that is away hears it when it is back.
    async fn change_syncs(&self, change: impl FnOnce(&mut StudioSettings, &[Device])) {
        let devices = self.lock().sources.devices.devices.clone();
        let saved = self
            .update_studio_settings(|studio| change(studio, &devices))
            .await;
        if let Err(error) = saved
            && !super::settings_write_kept(&error)
        {
            self.config.logger.warn(format!(
                "Studio: the cameras' times weren't saved: {} ({})",
                error.message, error.code
            ));
            return;
        }
        if let Err(error) = self.send_ready_cameras().await {
            self.config.logger.warn(format!(
                "Studio: the cameras' times weren't sent: {} ({})",
                error.message, error.code
            ));
        }
    }
}
