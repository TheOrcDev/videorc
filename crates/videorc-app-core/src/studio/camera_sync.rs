//! Camera sync in the Studio (plan 279 M8): the check's requests and what is
//! saved of it. The rules and the words are [`crate::cameras::sync`]'s.

use serde_json::{Value, json};
use videorc_protocol::cameras::CameraSyncCheckParams;
use videorc_protocol::{Device, DeviceKind, DeviceStatus};

use super::cameras::{list_to_send, saved_ready};
use super::settings::StudioSettings;
use super::{Connection, Studio, StudioBackend, StudioSnapshot};
use crate::cameras::sync::{
    self, CHECK_CANCEL_METHOD, CHECK_START_METHOD, CameraSyncCheckStatus, CameraSyncResult,
    CameraSyncs, CheckMicrophone, CheckNeeds,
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

impl<B: StudioBackend> Studio<B> {
    /// [`check_needs`] now.
    pub fn sync_check_needs(&self) -> CheckNeeds {
        check_needs(&self.snapshot(), self.talk_show_room_open())
    }

    pub async fn start_sync_check(
        &self,
        microphone_id: &str,
    ) -> Result<CameraSyncCheckStatus, RpcError> {
        let params = CameraSyncCheckParams {
            microphone_id: microphone_id.to_string(),
        };
        let answer = self
            .backend()
            .scene_request(CHECK_START_METHOD, json!(params))
            .await?;
        serde_json::from_value(answer).map_err(|error| {
            RpcError::new(CHECK_START_METHOD, "invalid-response", error.to_string())
        })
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
