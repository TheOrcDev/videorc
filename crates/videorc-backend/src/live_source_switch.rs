//! Session-owned source transactions. Selection revisions are independent of
//! scene revisions and native device generations; delayed work must hold both
//! the session and operation identity before publishing a result.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::protocol::SourceSelection;
use crate::state::AppState;

pub const SOURCE_SWITCH_EXECUTION_TIMEOUT: Duration = Duration::from_secs(65);
const RESULT_CACHE_CAPACITY: usize = 32;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SourceKind {
    Capture,
    Camera,
    Microphone,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceSwitchParams {
    pub session_id: String,
    pub request_id: String,
    pub expected_source_revision: u64,
    pub kind: SourceKind,
    #[serde(deserialize_with = "required_device_id")]
    pub device_id: Option<String>,
    #[serde(default)]
    pub protected_overlay_window_ids: Vec<u32>,
    /// Kind `camera`: what the app knows of the camera it picks (plan 279). A
    /// word about the camera and no part of the request's identity: [`switch`]
    /// takes it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<PickedCamera>,
}

/// The picked camera as the ready list names one: `background` absent is no
/// saved choice, and no effect unless this very camera has one under another id.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PickedCamera {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<crate::protocol::CameraBackground>,
}

fn required_device_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SwitchStage {
    Admitted,
    Preparing,
    Restoring,
    Committing,
    Applied,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SourcePreservation {
    Preserved,
    Restored,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SourceSwitchOperation {
    pub request_id: String,
    pub kind: SourceKind,
    pub device_id: Option<String>,
    pub stage: SwitchStage,
    pub reason: Option<String>,
    pub previous_source: SourcePreservation,
    /// A selection commit is not proof that every output has consumed it.
    pub output_observed: bool,
    #[serde(default)]
    pub output_superseded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SourceSwitchCapability {
    pub kind: SourceKind,
    pub supported: bool,
    pub allows_none: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SourceHealth {
    None,
    Starting,
    Ready,
    Unavailable,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionSourceHealth {
    pub kind: SourceKind,
    pub device_id: Option<String>,
    pub health: SourceHealth,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionSources {
    pub session_id: String,
    pub source_revision: u64,
    pub output_process_id: Option<u32>,
    pub audio: Option<crate::session_audio::AudioBusStatus>,
    pub confirmed: SourceSelection,
    pub health: Vec<SessionSourceHealth>,
    pub pending: Option<SourceSwitchOperation>,
    pub last_operation: Option<SourceSwitchOperation>,
    pub capabilities: Vec<SourceSwitchCapability>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionSourcesParams {
    pub session_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchError {
    InactiveSession,
    Stopping,
    StaleRevision,
    Busy,
    InvalidRequest,
    RequestIdReused,
    Unsupported,
    Superseded,
}

impl SwitchError {
    pub fn message(self) -> &'static str {
        match self {
            Self::InactiveSession => {
                "This source change belongs to a session that is no longer running."
            }
            Self::Stopping => "Source changes are unavailable while the session is stopping.",
            Self::StaleRevision => {
                "The selected sources changed. Refresh session sources before retrying."
            }
            Self::Busy => "Another source change is still in progress.",
            Self::InvalidRequest => {
                "A source change needs a nonempty request ID of at most 128 bytes."
            }
            Self::RequestIdReused => {
                "This request ID was already used for a different source change."
            }
            Self::Unsupported => {
                "The running capture adapter does not support session source transactions."
            }
            Self::Superseded => {
                "This source change was cancelled or superseded before it could commit."
            }
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::InactiveSession => "source-switch-inactive-session",
            Self::Stopping => "source-switch-stopping",
            Self::StaleRevision => "source-switch-stale-revision",
            Self::Busy => "source-switch-busy",
            Self::InvalidRequest => "source-switch-invalid-request",
            Self::RequestIdReused => "source-switch-request-id-reused",
            Self::Unsupported => "source-switch-unsupported",
            Self::Superseded => "source-switch-superseded",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    New(SessionSources),
    Existing(SessionSources),
}

impl Admission {
    #[cfg(test)]
    pub fn snapshot(self) -> SessionSources {
        match self {
            Self::New(snapshot) | Self::Existing(snapshot) => snapshot,
        }
    }
}

#[derive(Debug, Default)]
pub struct SourceSwitchCoordinator {
    snapshot: Option<SessionSources>,
    /// Last backend enumeration; native exact-ID open/readiness still proves
    /// presence. devices.list replaces this before replying, including newly
    /// attached sources, without spawning uncancellable per-switch enumerators.
    inventory: Vec<crate::protocol::Device>,
    pending_request: Option<SourceSwitchParams>,
    completed: VecDeque<(SourceSwitchParams, SourceSwitchOperation)>,
    stopping: bool,
    camera_removed_at: Option<Instant>,
    capture_removed_at: Option<Instant>,
    deadline: Option<Instant>,
    cancellation: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// `(live producer ID, confirmed ID)` when session start opened the picked
    /// microphone through a fallback path (for example the AVFoundation UID of
    /// a CoreAudio input that missed warm-up). The renderer persists the
    /// confirmed ID, so it must stay the one the user picked from devices.list.
    microphone_alias: Option<(String, String)>,
}

impl SourceSwitchCoordinator {
    pub fn start(&mut self, session_id: String, confirmed: SourceSelection) {
        if let Some(cancelled) = self.cancellation.take() {
            cancelled.store(true, std::sync::atomic::Ordering::Release);
        }
        let inventory = std::mem::take(&mut self.inventory);
        *self = Self {
            inventory,
            snapshot: Some(SessionSources {
                session_id,
                source_revision: 0,
                output_process_id: None,
                audio: None,
                health: [
                    (
                        SourceKind::Capture,
                        confirmed.window_id.clone().or(confirmed.screen_id.clone()),
                    ),
                    (SourceKind::Camera, confirmed.camera_id.clone()),
                    (SourceKind::Microphone, confirmed.microphone_id.clone()),
                ]
                .into_iter()
                .map(|(kind, device_id)| SessionSourceHealth {
                    kind,
                    health: if device_id.is_some() {
                        SourceHealth::Unknown
                    } else {
                        SourceHealth::None
                    },
                    device_id,
                })
                .collect(),
                confirmed,
                pending: None,
                last_operation: None,
                capabilities: [
                    SourceKind::Capture,
                    SourceKind::Camera,
                    SourceKind::Microphone,
                ]
                .into_iter()
                .map(|kind| SourceSwitchCapability {
                    kind,
                    supported: false,
                    allows_none: kind != SourceKind::Capture,
                    reason: Some(
                        "The running capture adapter does not support session source transactions."
                            .into(),
                    ),
                })
                .collect(),
            }),
            ..Self::default()
        };
    }

    pub fn observe_devices(&mut self, devices: &[crate::protocol::Device]) {
        self.inventory = devices.to_vec();
    }

    pub fn validate_video_target(&self, request: &SourceSwitchParams) -> Result<(), String> {
        use crate::protocol::{DeviceKind, DeviceStatus};
        let Some(id) = request.device_id.as_deref() else {
            return Ok(());
        };
        let mut matches = self.inventory.iter().filter(|device| device.id == id);
        let Some(device) = matches.next() else {
            return Err("The selected source is no longer in the device list. Refresh devices and choose an available source.".into());
        };
        let kind_matches = match request.kind {
            SourceKind::Camera => device.kind == DeviceKind::Camera,
            SourceKind::Capture => matches!(device.kind, DeviceKind::Screen | DeviceKind::Window),
            SourceKind::Microphone => false,
        };
        if matches.next().is_some() || !kind_matches || device.status != DeviceStatus::Available {
            return Err("The selected source is unavailable or its identity is ambiguous. Refresh devices and choose an available source.".into());
        }
        Ok(())
    }

    pub fn set_output_process_id(&mut self, pid: u32) {
        if let Some(snapshot) = self.snapshot.as_mut() {
            snapshot.output_process_id = Some(pid);
        }
    }

    /// Record that the confirmed microphone is being captured under a
    /// different live producer identity. A no-op when the IDs already agree.
    pub fn alias_microphone(&mut self, live_id: String) {
        let Some(confirmed) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.confirmed.microphone_id.clone())
        else {
            return;
        };
        if confirmed != live_id {
            self.microphone_alias = Some((live_id, confirmed));
        }
    }

    /// True when `live_id` is the producer currently standing in for the
    /// confirmed microphone `requested_id`.
    pub fn microphone_is_aliased(&self, live_id: Option<&str>, requested_id: Option<&str>) -> bool {
        match (live_id, requested_id, self.microphone_alias.as_ref()) {
            (Some(live), Some(requested), Some((alias_live, alias_confirmed))) => {
                live == alias_live && requested == alias_confirmed
            }
            _ => false,
        }
    }

    pub fn microphone_unavailable(&mut self, reason: &str) {
        self.kind_unavailable(SourceKind::Microphone, reason);
    }

    /// Why one kind cannot change during this session, in user words.
    pub fn kind_unavailable(&mut self, kind: SourceKind, reason: &str) {
        if let Some(snapshot) = self.snapshot.as_mut()
            && let Some(capability) = snapshot
                .capabilities
                .iter_mut()
                .find(|capability| capability.kind == kind)
        {
            capability.supported = false;
            capability.reason = Some(reason.into());
        }
    }

    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn running_snapshot(&self, session_id: &str) -> Result<SessionSources, SwitchError> {
        if self.stopping {
            return Err(SwitchError::InactiveSession);
        }
        self.snapshot(session_id)
    }

    pub fn enable_video(&mut self) {
        if let Some(snapshot) = self.snapshot.as_mut() {
            for capability in &mut snapshot.capabilities {
                if capability.kind != SourceKind::Microphone {
                    capability.supported = true;
                    capability.reason = None;
                }
            }
        }
    }
    pub fn supersede_with_video_health(
        &mut self,
        camera: &crate::protocol::PreviewCameraStatus,
        capture: &crate::protocol::PreviewScreenStatus,
    ) -> Option<SourceSelection> {
        let request = self.pending_request.clone()?;
        let confirmed = self.snapshot.as_ref()?.confirmed.clone();
        let available = match request.kind {
            SourceKind::Camera => {
                confirmed.camera_id.is_none()
                    || (camera.camera_id == confirmed.camera_id
                        && camera.state == crate::protocol::PreviewCameraState::Live
                        && camera.frame_age_ms.is_some_and(|age| age <= 1500))
            }
            SourceKind::Capture => {
                let id = confirmed
                    .window_id
                    .as_deref()
                    .or(confirmed.screen_id.as_deref());
                id.is_none() || screen_health(capture, id) == SourceHealth::Ready
            }
            SourceKind::Microphone => true,
        };
        if !available {
            self.previous_unavailable(&request);
        }
        self.supersede_for_layout();
        (request.kind != SourceKind::Microphone).then_some(confirmed)
    }

    pub fn supersede_for_layout(&mut self) {
        if let Some(request) = self.pending_request.clone() {
            let _ = self.finish(
                &request,
                SwitchStage::Cancelled,
                Some("A newer scene intent superseded this source change.".into()),
            );
        }
    }
    pub fn commit_video(
        &mut self,
        request: &SourceSwitchParams,
    ) -> Result<SessionSources, SwitchError> {
        self.validate_commit(request)?;
        let snapshot = self.snapshot.as_mut().expect("validated session");
        match request.kind {
            SourceKind::Camera => snapshot.confirmed.camera_id = request.device_id.clone(),
            SourceKind::Capture => {
                snapshot.confirmed.window_id = request
                    .device_id
                    .clone()
                    .filter(|id| id.starts_with("window:"));
                snapshot.confirmed.screen_id = request
                    .device_id
                    .clone()
                    .filter(|id| id.starts_with("screen:"));
                snapshot.confirmed.test_pattern = false;
            }
            SourceKind::Microphone => return Err(SwitchError::InvalidRequest),
        }
        if request.device_id.is_none() {
            match request.kind {
                SourceKind::Camera => {
                    self.camera_removed_at.get_or_insert_with(Instant::now);
                }
                SourceKind::Capture => {
                    self.capture_removed_at.get_or_insert_with(Instant::now);
                }
                SourceKind::Microphone => {}
            }
        }
        snapshot.source_revision = snapshot.source_revision.saturating_add(1);
        self.finish(request, SwitchStage::Applied, None)
    }
    /// A hot cut changed the session's camera (plan 279 M3). A camera change
    /// still being prepared is over: the creator chose another camera. `None`
    /// without a session.
    pub fn camera_cut(&mut self, camera_id: &str) -> Option<SessionSources> {
        if self
            .pending_request
            .as_ref()
            .is_some_and(|request| request.kind == SourceKind::Camera)
        {
            self.supersede_for_layout();
        }
        let snapshot = self.snapshot.as_mut()?;
        snapshot.confirmed.camera_id = Some(camera_id.to_string());
        if let Some(health) = snapshot
            .health
            .iter_mut()
            .find(|health| health.kind == SourceKind::Camera)
        {
            health.device_id = Some(camera_id.to_string());
            health.health = SourceHealth::Ready;
        }
        snapshot.source_revision = snapshot.source_revision.saturating_add(1);
        self.camera_removed_at = None;
        self.snapshot.clone()
    }
    pub fn previous_restored(&mut self, request: &SourceSwitchParams) {
        if self.pending_request.as_ref() == Some(request)
            && let Some(operation) = self
                .snapshot
                .as_mut()
                .and_then(|snapshot| snapshot.pending.as_mut())
        {
            operation.previous_source = SourcePreservation::Restored;
        }
    }

    pub fn enable_microphone(&mut self) {
        if let Some(snapshot) = self.snapshot.as_mut() {
            for capability in &mut snapshot.capabilities {
                if capability.kind == SourceKind::Microphone {
                    capability.supported = true;
                    capability.reason = None;
                }
            }
        }
    }

    pub fn snapshot(&self, session_id: &str) -> Result<SessionSources, SwitchError> {
        self.snapshot
            .as_ref()
            .filter(|snapshot| snapshot.session_id == session_id)
            .cloned()
            .ok_or(SwitchError::InactiveSession)
    }

    /// Only a successful primary config transaction owns visual selection.
    /// Scene visibility and producer retirement do not express Off/None. The
    /// microphone has its own session transaction and may be newer than this
    /// config's copy of the picked microphone.
    pub fn commit_visual_selection(
        &mut self,
        session_id: &str,
        selected: &SourceSelection,
    ) -> Option<SessionSources> {
        if self.stopping {
            return None;
        }
        let snapshot = self
            .snapshot
            .as_mut()
            .filter(|snapshot| snapshot.session_id == session_id)?;
        let mut confirmed = snapshot.confirmed.clone();
        confirmed.camera_id = selected.camera_id.clone();
        confirmed.screen_id = selected.screen_id.clone();
        confirmed.window_id = selected.window_id.clone();
        confirmed.test_pattern = selected.test_pattern;
        if snapshot.confirmed == confirmed {
            return None;
        }
        if snapshot.confirmed.camera_id.is_some() && confirmed.camera_id.is_none() {
            self.camera_removed_at.get_or_insert_with(Instant::now);
        }
        if (snapshot.confirmed.screen_id.is_some() || snapshot.confirmed.window_id.is_some())
            && confirmed.screen_id.is_none()
            && confirmed.window_id.is_none()
        {
            self.capture_removed_at.get_or_insert_with(Instant::now);
        }
        snapshot.confirmed = confirmed;
        snapshot.source_revision = snapshot.source_revision.saturating_add(1);
        Some(snapshot.clone())
    }

    /// Sticky for this session: re-adding a source cannot append to an ended ISO.
    pub(crate) fn source_removed_at(&self, session_id: &str, camera: bool) -> Option<Instant> {
        self.snapshot
            .as_ref()
            .filter(|snapshot| snapshot.session_id == session_id)?;
        if camera {
            self.camera_removed_at
        } else {
            self.capture_removed_at
        }
    }

    pub fn stop(&mut self, session_id: &str) {
        if self.snapshot(session_id).is_err() {
            return;
        }
        self.stopping = true;
        if let Some(request) = self.pending_request.clone() {
            // Stop retires the entire capture session; its cancellation must not
            // promise that the previous source remains available on air.
            self.previous_unavailable(&request);
            let _ = self.finish(
                &request,
                SwitchStage::Cancelled,
                Some("Session stopping".into()),
            );
        }
    }

    /// Admission is synchronous under the session coordinator mutex. Duplicate
    /// requests return the existing operation, including after response loss.
    #[cfg(test)]
    pub fn admit(&mut self, request: &SourceSwitchParams) -> Result<Admission, SwitchError> {
        self.admit_with(request, false)
    }

    /// `same_microphone_reopen`: the backend reopening the confirmed
    /// microphone after its capture stopped (retest 151). That is not a user
    /// source change, so it is admitted where live microphone changes are not
    /// offered (Linux); any other device is still refused.
    fn admit_with(
        &mut self,
        request: &SourceSwitchParams,
        same_microphone_reopen: bool,
    ) -> Result<Admission, SwitchError> {
        let snapshot = self.snapshot(&request.session_id)?;
        if request.request_id.is_empty() || request.request_id.len() > 128 {
            return Err(SwitchError::InvalidRequest);
        }
        if let Some(previous) = self.pending_request.as_ref()
            && previous.request_id == request.request_id
        {
            return if previous == request {
                Ok(Admission::Existing(snapshot))
            } else {
                Err(SwitchError::RequestIdReused)
            };
        }
        if let Some((previous, operation)) = self
            .completed
            .iter()
            .find(|(previous, _)| previous.request_id == request.request_id)
        {
            if previous != request {
                return Err(SwitchError::RequestIdReused);
            }
            let mut result = snapshot;
            result.last_operation = Some(operation.clone());
            return Ok(Admission::Existing(result));
        }
        if self.stopping {
            return Err(SwitchError::Stopping);
        }
        if snapshot.source_revision != request.expected_source_revision {
            return Err(SwitchError::StaleRevision);
        }
        if self.pending_request.is_some() {
            return Err(SwitchError::Busy);
        }
        let reopens_confirmed_microphone = same_microphone_reopen
            && request.kind == SourceKind::Microphone
            && request.device_id.is_some()
            && request.device_id == snapshot.confirmed.microphone_id;
        if !reopens_confirmed_microphone
            && !snapshot
                .capabilities
                .iter()
                .any(|capability| capability.kind == request.kind && capability.supported)
        {
            return Err(SwitchError::Unsupported);
        }
        let operation = SourceSwitchOperation {
            request_id: request.request_id.clone(),
            kind: request.kind,
            device_id: request.device_id.clone(),
            stage: SwitchStage::Admitted,
            reason: None,
            previous_source: SourcePreservation::Preserved,
            output_observed: false,
            output_superseded: false,
        };
        self.cancellation = Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            false,
        )));
        self.deadline = Some(Instant::now() + SOURCE_SWITCH_EXECUTION_TIMEOUT);
        self.pending_request = Some(request.clone());
        self.snapshot.as_mut().expect("validated session").pending = Some(operation);
        self.snapshot(&request.session_id).map(Admission::New)
    }

    pub fn cancellation(
        &self,
        request: &SourceSwitchParams,
    ) -> Result<std::sync::Arc<std::sync::atomic::AtomicBool>, SwitchError> {
        self.validate_commit(request)?;
        self.cancellation.clone().ok_or(SwitchError::Superseded)
    }

    pub fn validate_commit(&self, request: &SourceSwitchParams) -> Result<(), SwitchError> {
        let snapshot = self.snapshot(&request.session_id)?;
        if self.stopping {
            return Err(SwitchError::Stopping);
        }
        if self.pending_request.as_ref() != Some(request)
            || self
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
            || snapshot.source_revision != request.expected_source_revision
            || self
                .cancellation
                .as_ref()
                .is_none_or(|cancelled| cancelled.load(std::sync::atomic::Ordering::Acquire))
        {
            return Err(SwitchError::Superseded);
        }
        Ok(())
    }

    pub fn previous_unavailable(&mut self, request: &SourceSwitchParams) {
        if self.pending_request.as_ref() == Some(request)
            && let Some(operation) = self
                .snapshot
                .as_mut()
                .and_then(|snapshot| snapshot.pending.as_mut())
        {
            operation.previous_source = SourcePreservation::Unavailable;
        }
    }

    pub fn set_stage(
        &mut self,
        request: &SourceSwitchParams,
        stage: SwitchStage,
    ) -> Result<SessionSources, SwitchError> {
        self.validate_commit(request)?;
        self.snapshot
            .as_mut()
            .expect("validated session")
            .pending
            .as_mut()
            .expect("admitted operation")
            .stage = stage;
        self.snapshot(&request.session_id)
    }

    /// Called under the same short mutex as the bus route installation. This
    /// receipt survives a lost RPC response and never waits for transport I/O.
    pub fn commit_microphone(
        &mut self,
        request: &SourceSwitchParams,
    ) -> Result<SessionSources, SwitchError> {
        self.validate_commit(request)?;
        let snapshot = self.snapshot.as_mut().expect("validated session");
        snapshot.confirmed.microphone_id = request.device_id.clone();
        snapshot.source_revision = snapshot.source_revision.saturating_add(1);
        // The committed producer opened the requested ID itself.
        self.microphone_alias = None;
        self.finish(request, SwitchStage::Applied, None)
    }

    pub fn validate_microphone_restoration(
        &self,
        request: &SourceSwitchParams,
        device_id: Option<&str>,
    ) -> Result<(), SwitchError> {
        self.validate_commit(request)?;
        let confirmed = self
            .snapshot
            .as_ref()
            .expect("validated session")
            .confirmed
            .microphone_id
            .as_deref();
        // Restoring reopens the previous producer, which may be the fallback
        // identity standing in for the confirmed microphone.
        if confirmed != device_id && !self.microphone_is_aliased(device_id, confirmed) {
            return Err(SwitchError::InvalidRequest);
        }
        Ok(())
    }

    pub fn restore_microphone(
        &mut self,
        request: &SourceSwitchParams,
        device_id: Option<&str>,
        failure: String,
    ) -> Result<SessionSources, SwitchError> {
        self.validate_microphone_restoration(request, device_id)?;
        let snapshot = self.snapshot.as_mut().expect("validated session");
        snapshot
            .pending
            .as_mut()
            .expect("pending restore")
            .previous_source = SourcePreservation::Restored;
        self.finish(request, SwitchStage::Failed, Some(failure))
    }

    pub fn supersede_output(&mut self, session_id: &str, request_id: &str) {
        if self.snapshot(session_id).is_err() {
            return;
        }
        for (request, operation) in &mut self.completed {
            if request.request_id == request_id && !operation.output_observed {
                operation.output_superseded = true;
            }
        }
        if let Some(operation) = self
            .snapshot
            .as_mut()
            .and_then(|snapshot| snapshot.last_operation.as_mut())
            && operation.request_id == request_id
            && !operation.output_observed
        {
            operation.output_superseded = true;
        }
    }

    pub fn observe_output(&mut self, session_id: &str, request_id: &str) {
        if self.snapshot(session_id).is_err() {
            return;
        }
        for (request, operation) in &mut self.completed {
            if request.request_id == request_id && !operation.output_superseded {
                operation.output_observed = true;
            }
        }
        if let Some(operation) = self
            .snapshot
            .as_mut()
            .and_then(|snapshot| snapshot.last_operation.as_mut())
            && operation.request_id == request_id
            && !operation.output_superseded
        {
            operation.output_observed = true;
        }
    }

    pub fn expire_at(&mut self, now: Instant) {
        if self.deadline.is_some_and(|deadline| now >= deadline)
            && let Some(request) = self.pending_request.clone()
        {
            let _ = self.finish(
                &request,
                SwitchStage::Failed,
                Some("Source preparation timed out".into()),
            );
        }
    }

    pub fn finish(
        &mut self,
        request: &SourceSwitchParams,
        stage: SwitchStage,
        reason: Option<String>,
    ) -> Result<SessionSources, SwitchError> {
        self.snapshot(&request.session_id)?;
        if self.pending_request.as_ref() != Some(request) {
            return Err(SwitchError::Superseded);
        }
        let snapshot = self.snapshot.as_mut().expect("validated session");
        let mut operation = snapshot.pending.take().expect("admitted operation");
        operation.stage = stage;
        operation.reason = reason;
        snapshot.last_operation = Some(operation.clone());
        self.pending_request = None;
        self.deadline = None;
        if let Some(cancelled) = self.cancellation.take() {
            cancelled.store(true, std::sync::atomic::Ordering::Release);
        }
        self.completed.push_back((request.clone(), operation));
        while self.completed.len() > RESULT_CACHE_CAPACITY {
            self.completed.pop_front();
        }
        self.snapshot(&request.session_id)
    }
}

fn screen_health(
    status: &crate::protocol::PreviewScreenStatus,
    selected_id: Option<&str>,
) -> SourceHealth {
    if status.source_id.as_deref() != selected_id {
        return SourceHealth::Unavailable;
    }
    match status.state {
        // ScreenCaptureKit is change-driven. A retained static frame remains
        // valid while its exact source owner reports Live; camera cadence
        // thresholds must never classify a static desktop as an input loss.
        crate::protocol::PreviewScreenState::Live if status.frames_captured > 0 => {
            SourceHealth::Ready
        }
        crate::protocol::PreviewScreenState::Starting => SourceHealth::Starting,
        _ => SourceHealth::Unavailable,
    }
}

pub async fn get(state: &AppState, session_id: &str) -> Result<SessionSources, SwitchError> {
    // Preview reads do not hold the recording mutex or block Stop behind native
    // work: copy what is needed and release it before waiting on preview or
    // compositor locks, which a layout commit or source prepare can hold.
    let (stopping, audio_handle) = {
        let recording = state.recording.lock().await;
        recording
            .as_ref()
            .filter(|active| active.session_id == session_id)
            .map(|active| {
                (
                    active.stop_requested,
                    active
                        .native_audio
                        .as_ref()
                        .map(|audio| audio.switch_handle()),
                )
            })
            .ok_or(SwitchError::InactiveSession)?
    };
    let camera_slot = state.cameras.lock_main().await;
    let capture_slot = state.preview_screen.lock().await;
    let compositor = state.compositor.lock().await;
    let camera = &camera_slot.status;
    let capture = &capture_slot.status;
    let allows_capture_none = compositor.source_edit_snapshot().is_some_and(|edit| {
        edit.scenes()
            .all(|scene| !crate::live_layout::required_scene_sources(scene).screen)
    });
    let mut coordinator = state
        .live_source_switch
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    coordinator.expire_at(Instant::now());
    if stopping {
        coordinator.stop(session_id);
    }
    let mut snapshot = coordinator.snapshot(session_id)?;
    for capability in &mut snapshot.capabilities {
        if capability.kind == SourceKind::Capture {
            capability.allows_none = allows_capture_none;
        }
    }
    snapshot.audio = audio_handle.as_ref().map(|audio| audio.status());
    let audio_health = audio_handle.as_ref().map(|audio| audio.input_state());
    for health in &mut snapshot.health {
        health.device_id = match health.kind {
            SourceKind::Camera => snapshot.confirmed.camera_id.clone(),
            SourceKind::Capture => snapshot
                .confirmed
                .window_id
                .clone()
                .or(snapshot.confirmed.screen_id.clone()),
            SourceKind::Microphone => snapshot.confirmed.microphone_id.clone(),
        };
        health.health = if health.device_id.is_none() {
            SourceHealth::None
        } else {
            match health.kind {
                SourceKind::Camera if camera.camera_id == health.device_id => match camera.state {
                    crate::protocol::PreviewCameraState::Live
                        if camera.frame_age_ms.is_some_and(|age| age <= 1500) =>
                    {
                        SourceHealth::Ready
                    }
                    crate::protocol::PreviewCameraState::Starting => SourceHealth::Starting,
                    _ => SourceHealth::Unavailable,
                },
                SourceKind::Capture => screen_health(capture, health.device_id.as_deref()),
                SourceKind::Microphone => match audio_health {
                    Some(crate::audio::NativeAudioInputState::Live) => SourceHealth::Ready,
                    Some(crate::audio::NativeAudioInputState::Starting) => SourceHealth::Starting,
                    Some(_) => SourceHealth::Unavailable,
                    None => SourceHealth::Unknown,
                },
                _ => SourceHealth::Unavailable,
            }
        };
    }
    Ok(snapshot)
}

pub async fn switch(
    state: &AppState,
    mut request: SourceSwitchParams,
) -> Result<SessionSources, SwitchError> {
    let picked = request.camera.take();
    if request.kind == SourceKind::Camera
        && let Some(camera_id) = request.device_id.as_deref()
    {
        state.cameras.note_picked(camera_id, picked.as_ref());
        if state.cameras.wants_effect(camera_id) {
            let layout = crate::protocol::default_layout_settings();
            crate::preview_camera::renew_camera_background(state, camera_id, &layout).await;
        }
    }
    switch_with(state, request, false).await
}

/// Opens the session's confirmed microphone again after its capture stopped
/// (retest 151), through the same bus replacement a microphone change uses.
pub async fn reopen_microphone(
    state: &AppState,
    request: SourceSwitchParams,
) -> Result<SessionSources, SwitchError> {
    if request.kind != SourceKind::Microphone {
        return Err(SwitchError::InvalidRequest);
    }
    switch_with(state, request, true).await
}

async fn switch_with(
    state: &AppState,
    request: SourceSwitchParams,
    same_microphone_reopen: bool,
) -> Result<SessionSources, SwitchError> {
    let (handle, existing, ffmpeg_path) = {
        let recording = state.recording.lock().await;
        let active = recording
            .as_ref()
            .filter(|active| active.session_id == request.session_id)
            .ok_or(SwitchError::InactiveSession)?;
        let mut coordinator = state
            .live_source_switch
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        coordinator.expire_at(Instant::now());
        if active.stop_requested {
            coordinator.stop(&request.session_id);
        }
        let existing = match coordinator.admit_with(&request, same_microphone_reopen)? {
            Admission::Existing(snapshot) => Some(snapshot),
            Admission::New(_) => {
                if request.kind == SourceKind::Microphone
                    && let Some(audio) = active.native_audio.as_ref()
                {
                    let status = audio.status();
                    if (status.device_id == request.device_id
                        || coordinator.microphone_is_aliased(
                            status.device_id.as_deref(),
                            request.device_id.as_deref(),
                        ))
                        && (request.device_id.is_none()
                            || audio.input_state() == crate::audio::NativeAudioInputState::Live)
                    {
                        coordinator.finish(&request, SwitchStage::Applied, None)?;
                        if status.sample_cursor > 0 {
                            coordinator.observe_output(&request.session_id, &request.request_id);
                        }
                        Some(coordinator.snapshot(&request.session_id)?)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
        };
        (
            active
                .native_audio
                .as_ref()
                .map(|audio| audio.switch_handle()),
            existing,
            active.ffmpeg_path.clone(),
        )
    };
    if let Some(existing) = existing {
        let mut snapshot = get(state, &request.session_id).await?;
        // Current selection/health stays authoritative, while the cached
        // terminal outcome still belongs to the retried operation.
        snapshot.last_operation = existing.last_operation;
        return Ok(snapshot);
    }
    let cancelled = {
        let mut coordinator = state
            .live_source_switch
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let cancelled = coordinator.cancellation(&request)?;
        let snapshot = coordinator.set_stage(&request, SwitchStage::Preparing)?;
        state.emit_event("session.sources.changed", snapshot);
        cancelled
    };
    let result = async {
        if request.kind != SourceKind::Microphone {
            return crate::live_layout::switch_session_video_source(state, &request).await;
        }
        let handle = handle
            .clone()
            .ok_or_else(|| anyhow::anyhow!("This session has no replaceable audio bus."))?;
        handle
            .replace(
                request.clone(),
                ffmpeg_path,
                state.live_source_switch.clone(),
                cancelled,
            )
            .await
            .map(|_| ())
    }
    .await;
    let snapshot = {
        let mut coordinator = state
            .live_source_switch
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if request.kind == SourceKind::Microphone
            && result.is_err()
            && handle.as_ref().is_some_and(|audio| {
                matches!(
                    audio.input_state(),
                    crate::audio::NativeAudioInputState::SourceLost
                        | crate::audio::NativeAudioInputState::DownstreamClosed
                )
            })
        {
            coordinator.previous_unavailable(&request);
        }
        match result {
            Ok(_) => coordinator.snapshot(&request.session_id)?,
            Err(error) => {
                match coordinator.finish(&request, SwitchStage::Failed, Some(error.to_string())) {
                    Ok(snapshot) => snapshot,
                    // Stop or an authoritative bus commit may have won already.
                    Err(SwitchError::Superseded | SwitchError::Stopping) => {
                        coordinator.snapshot(&request.session_id)?
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    };
    state.emit_event("session.sources.changed", &snapshot);
    get(state, &request.session_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_cut_is_the_sessions_camera_and_ends_a_camera_change_in_flight() {
        let mut coordinator = SourceSwitchCoordinator::default();
        assert!(coordinator.camera_cut("camera:B").is_none(), "no session");
        coordinator.start(
            "session".into(),
            SourceSelection {
                cameras: Vec::new(),
                screen_id: Some("screen:1".into()),
                window_id: None,
                camera_id: Some("camera:A".into()),
                microphone_id: Some("microphone:1".into()),
                test_pattern: false,
            },
        );
        coordinator.enable_video();
        let change = SourceSwitchParams {
            session_id: "session".into(),
            request_id: "change".into(),
            expected_source_revision: 0,
            kind: SourceKind::Camera,
            device_id: Some("camera:C".into()),
            protected_overlay_window_ids: Vec::new(),
            camera: Some(Default::default()),
        };
        coordinator.admit(&change).unwrap();
        let sources = coordinator.camera_cut("camera:B").unwrap();
        assert_eq!(sources.confirmed.camera_id.as_deref(), Some("camera:B"));
        assert_eq!(sources.confirmed.screen_id.as_deref(), Some("screen:1"));
        assert_eq!(sources.source_revision, 1);
        assert!(sources.pending.is_none());
        assert!(
            coordinator.validate_commit(&change).is_err(),
            "the change can't come back over the cut"
        );
    }

    fn coordinator() -> SourceSwitchCoordinator {
        let mut coordinator = SourceSwitchCoordinator::default();
        coordinator.start(
            "session".into(),
            SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: None,
                microphone_id: None,
                test_pattern: false,
            },
        );
        for capability in &mut coordinator.snapshot.as_mut().unwrap().capabilities {
            capability.supported = true;
            capability.reason = None;
        }
        coordinator
    }

    #[test]
    fn a_refused_kind_carries_its_own_user_reason() {
        // Linux plan 0024: the screen and camera say why they can't change
        // mid-session instead of the internal adapter text.
        let mut coordinator = coordinator();
        coordinator.kind_unavailable(SourceKind::Capture, "Stop, change it, then start again.");
        let capabilities = &coordinator.snapshot.as_ref().unwrap().capabilities;
        let capture = capabilities
            .iter()
            .find(|capability| capability.kind == SourceKind::Capture)
            .unwrap();
        assert!(!capture.supported);
        assert_eq!(
            capture.reason.as_deref(),
            Some("Stop, change it, then start again.")
        );
        let camera = capabilities
            .iter()
            .find(|capability| capability.kind == SourceKind::Camera)
            .unwrap();
        assert!(camera.supported, "other kinds keep their capability");
    }

    fn request(id: &str) -> SourceSwitchParams {
        SourceSwitchParams {
            session_id: "session".into(),
            request_id: id.into(),
            expected_source_revision: 0,
            kind: SourceKind::Microphone,
            device_id: Some("microphone:coreaudio:7".into()),
            protected_overlay_window_ids: vec![],
            camera: None,
        }
    }

    #[test]
    fn only_the_confirmed_microphone_reopens_where_changes_are_not_offered() {
        // Retest 151: Linux offers no live microphone change, yet a stopped
        // capture must be able to reopen the same microphone.
        let mut owner = SourceSwitchCoordinator::default();
        owner.start(
            "session".into(),
            SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: None,
                microphone_id: Some("microphone:coreaudio:7".into()),
                test_pattern: false,
            },
        );
        let same = request("reopen-1");
        assert_eq!(owner.admit(&same).err(), Some(SwitchError::Unsupported));
        let other = SourceSwitchParams {
            device_id: Some("microphone:coreaudio:8".into()),
            ..request("reopen-2")
        };
        assert_eq!(
            owner.admit_with(&other, true).err(),
            Some(SwitchError::Unsupported)
        );
        let none = SourceSwitchParams {
            device_id: None,
            ..request("reopen-3")
        };
        assert_eq!(
            owner.admit_with(&none, true).err(),
            Some(SwitchError::Unsupported)
        );
        assert!(matches!(
            owner.admit_with(&same, true),
            Ok(Admission::New(_))
        ));
    }

    #[test]
    fn source_iso_removal_is_sticky_across_reselection_but_not_visibility() {
        let mut owner = coordinator();
        let mut selected = owner.snapshot("session").unwrap().confirmed;
        selected.camera_id = Some("camera:iso".into());
        owner.commit_visual_selection("session", &selected);
        assert!(owner.source_removed_at("session", true).is_none());
        // Recommitting a hidden-but-still-selected source is not removal.
        owner.commit_visual_selection("session", &selected);
        assert!(owner.source_removed_at("session", true).is_none());
        selected.camera_id = None;
        owner.commit_visual_selection("session", &selected);
        let removed = owner.source_removed_at("session", true).unwrap();
        selected.camera_id = Some("camera:iso".into());
        owner.commit_visual_selection("session", &selected);
        assert_eq!(owner.source_removed_at("session", true), Some(removed));
        assert!(owner.source_removed_at("different-session", true).is_none());
    }

    #[test]
    fn visual_intent_commits_capture_tuple_and_off_without_reverting_newer_microphone() {
        let mut owner = coordinator();
        let picked = SourceSelection {
            cameras: Vec::new(),
            camera_id: Some("camera:A".into()),
            screen_id: Some("screen:A".into()),
            window_id: None,
            microphone_id: None,
            test_pattern: false,
        };
        owner.commit_visual_selection("session", &picked).unwrap();
        let mut mic = request("mic-newer");
        mic.expected_source_revision = 1;
        owner.admit(&mic).unwrap();
        owner.commit_microphone(&mic).unwrap();
        assert!(owner.commit_visual_selection("session", &picked).is_none());
        for (camera, screen, window, test_pattern) in [
            (None, Some("screen:A"), None, false),
            (Some("camera:B"), None, Some("window:B"), false),
            (Some("camera:B"), None, None, true),
            (None, None, None, false),
        ] {
            let selected = SourceSelection {
                cameras: Vec::new(),
                camera_id: camera.map(str::to_owned),
                screen_id: screen.map(str::to_owned),
                window_id: window.map(str::to_owned),
                microphone_id: None, // a stale config cannot undo the mic receipt
                test_pattern,
            };
            let before = owner.snapshot("session").unwrap().source_revision;
            let committed = owner.commit_visual_selection("session", &selected).unwrap();
            assert_eq!(committed.source_revision, before + 1);
            assert_eq!(committed.confirmed.camera_id, selected.camera_id);
            assert_eq!(committed.confirmed.screen_id, selected.screen_id);
            assert_eq!(committed.confirmed.window_id, selected.window_id);
            assert_eq!(committed.confirmed.test_pattern, test_pattern);
            assert_eq!(committed.confirmed.microphone_id, mic.device_id);
            assert!(
                owner
                    .commit_visual_selection("session", &selected)
                    .is_none()
            );
        }
        let final_snapshot = owner.snapshot("session").unwrap();
        assert!(
            owner
                .commit_visual_selection("stale-session", &picked)
                .is_none()
        );
        owner.stop("session");
        assert!(owner.commit_visual_selection("session", &picked).is_none());
        assert_eq!(
            owner.snapshot("session").unwrap().confirmed,
            final_snapshot.confirmed
        );
    }

    #[test]
    fn video_preflight_requires_unique_available_inventory_and_survives_session_reset() {
        use crate::protocol::{Device, DeviceKind, DeviceStatus};
        let mut coordinator = coordinator();
        let mut request = request("video");
        request.kind = SourceKind::Camera;
        request.device_id = Some("camera:stable".into());
        let device = Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: "camera:stable".into(),
            name: "Camera".into(),
            kind: DeviceKind::Camera,
            status: DeviceStatus::Available,
            detail: None,
            width: None,
            height: None,
        };
        assert!(coordinator.validate_video_target(&request).is_err());
        coordinator.observe_devices(std::slice::from_ref(&device));
        assert!(coordinator.validate_video_target(&request).is_ok());
        let sources = coordinator.snapshot("session").unwrap().confirmed;
        coordinator.start("next-session".into(), sources);
        assert!(coordinator.validate_video_target(&request).is_ok());
        coordinator.observe_devices(&[device.clone(), device.clone()]);
        assert!(coordinator.validate_video_target(&request).is_err());
        coordinator.observe_devices(&[Device {
            status: DeviceStatus::PermissionRequired,
            ..device.clone()
        }]);
        assert!(coordinator.validate_video_target(&request).is_err());
        coordinator.observe_devices(&[Device {
            kind: DeviceKind::Screen,
            ..device.clone()
        }]);
        assert!(coordinator.validate_video_target(&request).is_err());
        coordinator.observe_devices(&[]);
        assert!(coordinator.validate_video_target(&request).is_err());
        coordinator.observe_devices(&[device]);
        assert!(
            coordinator.validate_video_target(&request).is_ok(),
            "refresh admits reattached source"
        );
        request.device_id = None;
        assert!(coordinator.validate_video_target(&request).is_ok());
    }

    #[test]
    fn fallback_microphone_keeps_the_picked_identity_and_still_restores() {
        let picked = "microphone:coreaudio:7";
        let fallback = "microphone:avfoundation-uid:6d6963";
        let mut coordinator = coordinator();
        let mut sources = coordinator.snapshot("session").unwrap().confirmed;
        sources.microphone_id = Some(picked.into());
        coordinator.start("session".into(), sources);
        coordinator.enable_microphone();
        coordinator.alias_microphone(fallback.into());
        assert_eq!(
            coordinator
                .snapshot("session")
                .unwrap()
                .confirmed
                .microphone_id
                .as_deref(),
            Some(picked),
            "the renderer persists only the ID picked from devices.list"
        );
        assert!(coordinator.microphone_is_aliased(Some(fallback), Some(picked)));
        assert!(!coordinator.microphone_is_aliased(Some(fallback), Some("microphone:coreaudio:8")));

        let mut switch = request("switch");
        switch.device_id = Some("microphone:coreaudio:8".into());
        coordinator.admit(&switch).unwrap();
        coordinator.cancellation(&switch).unwrap();
        // A failed switch reopens the fallback producer that stood in for the pick.
        assert!(
            coordinator
                .validate_microphone_restoration(&switch, Some(fallback))
                .is_ok()
        );
        assert!(
            coordinator
                .validate_microphone_restoration(&switch, Some("microphone:coreaudio:9"))
                .is_err()
        );
        coordinator.commit_microphone(&switch).unwrap();
        assert!(
            !coordinator.microphone_is_aliased(Some(fallback), Some(picked)),
            "a committed producer opened its own ID"
        );

        // Matching IDs never alias.
        let mut direct = self::coordinator();
        let mut sources = direct.snapshot("session").unwrap().confirmed;
        sources.microphone_id = Some(picked.into());
        direct.start("session".into(), sources);
        direct.alias_microphone(picked.into());
        assert!(!direct.microphone_is_aliased(Some(picked), Some(picked)));
    }

    #[test]
    fn duplicate_admission_and_lost_response_are_idempotent() {
        let mut coordinator = coordinator();
        let request = request("one");
        let first = coordinator.admit(&request).unwrap().snapshot();
        assert_eq!(
            coordinator.admit(&request).unwrap(),
            Admission::Existing(first)
        );
        let terminal = coordinator
            .finish(&request, SwitchStage::Failed, Some("unavailable".into()))
            .unwrap();
        assert_eq!(
            coordinator.admit(&request).unwrap(),
            Admission::Existing(terminal.clone())
        );
        assert_eq!(coordinator.snapshot("session").unwrap(), terminal);
    }

    #[test]
    fn busy_stale_session_revision_and_identity_are_fenced() {
        let mut coordinator = coordinator();
        let mut invalid = request("invalid");
        invalid.session_id = "previous".into();
        assert_eq!(
            coordinator.admit(&invalid),
            Err(SwitchError::InactiveSession)
        );
        invalid = request("invalid");
        invalid.expected_source_revision = 4;
        assert_eq!(coordinator.admit(&invalid), Err(SwitchError::StaleRevision));
        coordinator.admit(&request("one")).unwrap();
        assert_eq!(coordinator.admit(&request("two")), Err(SwitchError::Busy));
        invalid = request("one");
        invalid.device_id = None;
        assert_eq!(
            coordinator.admit(&invalid),
            Err(SwitchError::RequestIdReused)
        );
    }

    #[test]
    fn stop_cancels_pending_and_rejects_late_completion_or_new_admission() {
        let mut coordinator = coordinator();
        let request = request("one");
        coordinator.admit(&request).unwrap();
        coordinator.stop("session");
        assert_eq!(
            coordinator
                .snapshot("session")
                .unwrap()
                .last_operation
                .unwrap()
                .previous_source,
            SourcePreservation::Unavailable
        );
        assert_eq!(
            coordinator
                .snapshot("session")
                .unwrap()
                .last_operation
                .unwrap()
                .stage,
            SwitchStage::Cancelled
        );
        assert_eq!(
            coordinator.finish(&request, SwitchStage::Applied, None),
            Err(SwitchError::Superseded)
        );
        let mut next = request.clone();
        next.request_id = "two".into();
        assert_eq!(coordinator.admit(&next), Err(SwitchError::Stopping));
        let confirmed = coordinator.snapshot("session").unwrap().confirmed;
        coordinator.start("next".into(), confirmed);
        assert_eq!(
            coordinator.finish(&request, SwitchStage::Applied, None),
            Err(SwitchError::InactiveSession)
        );
    }

    #[test]
    fn terminal_cache_is_bounded_and_contains_no_source_snapshots() {
        let mut coordinator = coordinator();
        for index in 0..100 {
            let request = request(&index.to_string());
            coordinator.admit(&request).unwrap();
            coordinator
                .finish(&request, SwitchStage::Failed, Some("timeout".into()))
                .unwrap();
        }
        assert_eq!(coordinator.completed.len(), RESULT_CACHE_CAPACITY);
    }

    #[test]
    fn timeout_is_terminal_and_late_completion_cannot_publish() {
        let mut coordinator = coordinator();
        let request = request("deadline");
        coordinator.admit(&request).unwrap();
        coordinator.expire_at(Instant::now() + SOURCE_SWITCH_EXECUTION_TIMEOUT);
        let status = coordinator.snapshot("session").unwrap();
        assert!(status.pending.is_none());
        assert_eq!(status.source_revision, 0);
        assert_eq!(status.last_operation.unwrap().stage, SwitchStage::Failed);
        assert_eq!(
            coordinator.finish(&request, SwitchStage::Applied, None),
            Err(SwitchError::Superseded)
        );
    }

    #[test]
    fn unsupported_transport_has_concrete_reason_and_never_admits() {
        let mut coordinator = coordinator();
        let confirmed = coordinator.snapshot("session").unwrap().confirmed;
        coordinator.start("session".into(), confirmed);
        assert_eq!(
            coordinator.admit(&request("unsupported")),
            Err(SwitchError::Unsupported)
        );
        let snapshot = coordinator.snapshot("session").unwrap();
        assert!(snapshot.pending.is_none());
        assert!(
            snapshot
                .capabilities
                .iter()
                .all(|capability| !capability.supported && capability.reason.is_some())
        );
    }

    #[tokio::test]
    async fn static_screen_is_healthy_but_wrong_identity_is_not() {
        let (events, _) = tokio::sync::broadcast::channel(8);
        let state = AppState::new(
            "test".into(),
            0,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        );
        let mut status = crate::preview_screen::preview_screen_status(&state).await;
        status.state = crate::protocol::PreviewScreenState::Live;
        status.source_id = Some("screen:test".into());
        status.frames_captured = 1;
        status.frame_age_ms = Some(6200);
        assert_eq!(
            screen_health(&status, Some("screen:test")),
            SourceHealth::Ready
        );
        assert_eq!(
            screen_health(&status, Some("screen:other")),
            SourceHealth::Unavailable
        );
    }

    #[test]
    fn protocol_is_renderer_only_and_reconciliation_never_waits_for_mutation() {
        use crate::backend_authority::{BackendRole, authorize_backend_method};
        for method in ["session.source.switch", "session.sources.get"] {
            assert!(authorize_backend_method(BackendRole::Renderer, method, false).is_ok());
            assert!(authorize_backend_method(BackendRole::Remote, method, true).is_err());
        }
        assert_eq!(
            crate::websocket_method_execution_policy("session.sources.get"),
            Some(crate::WebSocketMethodExecutionPolicy::Observation)
        );
        assert_eq!(
            crate::websocket_method_execution_policy("session.source.switch"),
            Some(crate::WebSocketMethodExecutionPolicy::Mutation {
                max_execution_age: SOURCE_SWITCH_EXECUTION_TIMEOUT
            })
        );
    }

    #[test]
    fn wire_rejects_whole_config_and_keeps_overlay_exclusions() {
        let mut value = serde_json::to_value(request("one")).unwrap();
        value["protectedOverlayWindowIds"] = serde_json::json!([12, 13]);
        let decoded: SourceSwitchParams = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(decoded.protected_overlay_window_ids, vec![12, 13]);
        value.as_object_mut().unwrap().remove("deviceId");
        assert!(serde_json::from_value::<SourceSwitchParams>(value.clone()).is_err());
        value["deviceId"] = serde_json::Value::Null;
        assert!(
            serde_json::from_value::<SourceSwitchParams>(value.clone())
                .unwrap()
                .device_id
                .is_none()
        );
        value["video"] = serde_json::json!({});
        assert!(serde_json::from_value::<SourceSwitchParams>(value).is_err());
    }
}
