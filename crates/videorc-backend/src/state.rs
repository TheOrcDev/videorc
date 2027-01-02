use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};

use chrono::Utc;
use tokio::sync::{Notify, broadcast, watch};

use crate::camera_pool::CameraPool;
use crate::capture_health::{CaptureHealthStageLatchesSlot, new_capture_health_stage_latches_slot};
use crate::capture_interruption::CaptureInterruptionCoordinator;
use crate::capture_recovery::{
    CaptureRecoveryCompositorEvidenceSlot, CaptureRecoverySlot,
    INITIAL_CAPTURE_RECOVERY_CAMERA_MUTATION_EPOCH, new_capture_recovery_compositor_evidence_slot,
    new_capture_recovery_slot,
};
#[cfg(debug_assertions)]
use crate::capture_recovery::{
    CaptureRecoverySmokeFaultSlot, new_capture_recovery_smoke_fault_slot,
};
use crate::compositor::{CompositorSlot, initial_compositor_state};
use crate::diagnostics::idle_diagnostics;
use crate::ffmpeg_work::FfmpegWorkCoordinator;
use crate::live_chat::{LiveChatCoordinator, LiveChatSlot};
use crate::live_chat_persistence::LiveChatPersistence;
use crate::oauth::OAuthSessions;
use crate::preview_screen::{PreviewScreenSlot, initial_preview_screen_state};
use crate::preview_surface::{PreviewSurfaceSlot, initial_preview_surface_state};
use crate::protocol::{
    AudioMeterSampleSnapshot, BackendLogEvent, DiagnosticStats, Scene, ServerEvent,
    VideorcAccountSnapshot, WebSocketCommandLaneDiagnosticStats, WebSocketQueueDiagnosticStats,
    WebSocketTransportDiagnosticStats,
};
use crate::recording::{LivePreviewSlot, RecordingSlot, initial_live_preview_state};
use crate::resource_authority::ResourceAuthority;
use crate::scene::default_scene;
use crate::source_registry::SourceRegistry;
use crate::storage::Database;
use crate::windows_d3d11_device::{
    DxgiAdapterLuid, WindowsD3d11CoordinatorReleaseAction, WindowsD3d11Error,
    WindowsD3d11MediaCoordinatorState,
};
#[cfg(target_os = "windows")]
use crate::windows_d3d11_device::{
    WindowsD3d11MediaClient, WindowsD3d11MediaHold, WindowsD3d11MediaRole, WindowsD3d11MediaThread,
    WindowsD3d11RoleLease, WindowsD3d11TexturePoolConfig, WindowsDxgiOutputSelection,
};

const PREVIEW_FRAME_CHANNEL_CAPACITY: usize = 256;
const LOG_HISTORY_LIMIT: usize = 200;

#[derive(Debug)]
struct CaptureRecoveryAdmissionState {
    camera_mutation_epoch: u64,
    admission_epoch: u64,
    next_explicit_camera_mutation_lease_id: u64,
    active_explicit_camera_mutation_leases: BTreeSet<u64>,
}

impl CaptureRecoveryAdmissionState {
    fn advance_camera_mutation_epoch_and_revoke_admission(&mut self) -> u64 {
        self.camera_mutation_epoch = self
            .camera_mutation_epoch
            .checked_add(1)
            .expect("capture recovery camera mutation epoch exhausted");
        self.admission_epoch = 0;
        self.camera_mutation_epoch
    }
}

/// Transaction-scoped explicit camera mutation boundary. Each unique lease is
/// nesting-safe. Dropping it on success, error, cancellation, or panic revokes
/// recovery admission again and advances the sampling epoch, making every
/// health window collected inside the transaction stale.
#[must_use = "the explicit camera mutation lease must live for the whole transaction"]
pub(crate) struct CaptureRecoveryExplicitCameraMutationLease {
    state: AppState,
    lease_id: Option<u64>,
}

impl CaptureRecoveryExplicitCameraMutationLease {
    pub(crate) fn finish(mut self) {
        self.release();
    }

    fn release(&mut self) {
        let Some(lease_id) = self.lease_id.take() else {
            return;
        };
        let mut admission = self
            .state
            .capture_recovery_admission
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let released = admission
            .active_explicit_camera_mutation_leases
            .remove(&lease_id);
        if released {
            admission.advance_camera_mutation_epoch_and_revoke_admission();
        }
        drop(admission);
        if released {
            self.state
                .schedule_capture_recovery_explicit_mutation_reconciliation();
        }
    }
}

impl Drop for CaptureRecoveryExplicitCameraMutationLease {
    fn drop(&mut self) {
        self.release();
    }
}

pub(crate) struct CaptureRecoveryAdmissionGuard<'a> {
    state: std::sync::MutexGuard<'a, CaptureRecoveryAdmissionState>,
}

impl CaptureRecoveryAdmissionGuard<'_> {
    pub(crate) fn camera_mutation_epoch(&self) -> u64 {
        self.state.camera_mutation_epoch
    }

    pub(crate) fn camera_mutation_epoch_is_current(&self, epoch: u64) -> bool {
        self.state.camera_mutation_epoch == epoch
    }

    pub(crate) fn explicit_camera_mutation_is_active(&self) -> bool {
        !self.state.active_explicit_camera_mutation_leases.is_empty()
    }

    pub(crate) fn admission_epoch_is_current(&self, epoch: u64) -> bool {
        epoch > 0 && self.state.admission_epoch == epoch
    }

    pub(crate) fn set_admission_epoch(&mut self, epoch: u64) {
        assert!(
            epoch > 0,
            "capture recovery admission epoch must be positive"
        );
        self.state.admission_epoch = epoch;
    }

    pub(crate) fn revoke_admission(&mut self) {
        self.state.admission_epoch = 0;
    }
}

pub(crate) type WindowsD3d11MediaCoordinatorSlot = Arc<StdMutex<WindowsD3d11MediaCoordinator>>;

/// The output a D3D11 media thread was opened for, and the display topology
/// it saw. Its DXGI adapter lists the outputs of that moment.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MediaThreadDisplay {
    output_index: u32,
    topology: u64,
}

#[cfg(any(target_os = "windows", test))]
impl MediaThreadDisplay {
    /// Why a thread kept from the last session can't serve the next one: an
    /// unplugged monitor gives the chosen one another output number.
    fn unfit_for(self, output_index: u32, topology: u64) -> Option<&'static str> {
        if self.output_index != output_index {
            Some("another display output")
        } else if self.topology != topology {
            Some("the displays as they are now")
        } else {
            None
        }
    }
}

/// Process-local owner for the one Windows D3D11 media authority.
///
/// The state machine is compiled and tested on every platform. The COM/D3D
/// thread and its client exist only on Windows, never cross this mutex, and
/// are drained before a retired generation can be reused.
#[derive(Debug)]
pub(crate) struct WindowsD3d11MediaCoordinator {
    state: WindowsD3d11MediaCoordinatorState,
    active_adapter_luid: Option<DxgiAdapterLuid>,
    /// The texture pool the running thread was built with. A held thread
    /// (#1330) serves only an acquire that asks for the same pool.
    #[cfg(target_os = "windows")]
    active_pool_config: Option<WindowsD3d11TexturePoolConfig>,
    #[cfg(target_os = "windows")]
    active_display: Option<MediaThreadDisplay>,
    #[cfg(target_os = "windows")]
    media_thread: Option<WindowsD3d11MediaThread>,
    #[cfg(target_os = "windows")]
    client: Option<WindowsD3d11MediaClient>,
}

impl WindowsD3d11MediaCoordinator {
    fn new() -> Self {
        Self {
            state: WindowsD3d11MediaCoordinatorState::new(1)
                .expect("the initial Windows D3D11 generation is valid"),
            active_adapter_luid: None,
            #[cfg(target_os = "windows")]
            active_pool_config: None,
            #[cfg(target_os = "windows")]
            active_display: None,
            #[cfg(target_os = "windows")]
            media_thread: None,
            #[cfg(target_os = "windows")]
            client: None,
        }
    }

    fn finish_release_action(
        &mut self,
        action: WindowsD3d11CoordinatorReleaseAction,
    ) -> Result<(), WindowsD3d11Error> {
        match action {
            WindowsD3d11CoordinatorReleaseAction::KeepMediaThread => Ok(()),
            WindowsD3d11CoordinatorReleaseAction::DrainAndJoin {
                retired_generation, ..
            } => {
                #[cfg(target_os = "windows")]
                let shutdown_result = {
                    self.client.take();
                    if let Some(media_thread) = self.media_thread.take() {
                        let started = Instant::now();
                        let result = media_thread.shutdown();
                        tracing::info!(
                            retired_generation,
                            elapsed_ms = started.elapsed().as_millis() as u64,
                            ok = result.is_ok(),
                            "D3D11 media thread retired"
                        );
                        result
                    } else {
                        Ok(())
                    }
                };
                self.active_adapter_luid = None;
                #[cfg(target_os = "windows")]
                {
                    self.active_pool_config = None;
                    self.active_display = None;
                }
                let finish_result = self.state.finish_shutdown(retired_generation);
                #[cfg(target_os = "windows")]
                {
                    shutdown_result.and(finish_result)
                }
                #[cfg(not(target_os = "windows"))]
                {
                    finish_result
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn release_role(&mut self, lease: WindowsD3d11RoleLease) -> Result<(), WindowsD3d11Error> {
        let action = self.state.release(lease)?;
        self.finish_release_action(action)
    }

    #[cfg(target_os = "windows")]
    fn release_hold(&mut self, hold: WindowsD3d11MediaHold) -> Result<(), WindowsD3d11Error> {
        let action = self.state.release_hold(hold)?;
        self.finish_release_action(action)
    }

    /// A thread that only a hold keeps (#1330) is reused when it can serve
    /// this acquire unchanged. Otherwise it retires here and the acquire
    /// starts a fresh one, as it would have without the hold.
    #[cfg(target_os = "windows")]
    fn retire_held_thread_unless_reusable(
        &mut self,
        selection: WindowsDxgiOutputSelection,
        pool_config: WindowsD3d11TexturePoolConfig,
    ) -> Result<(), WindowsD3d11Error> {
        if !self.state.only_held() {
            return Ok(());
        }
        let reason = if self.active_adapter_luid != Some(selection.adapter_luid) {
            "another adapter"
        } else if let Some(reason) = self.active_display.and_then(|display| {
            display.unfit_for(
                selection.output_index,
                crate::device_watch::topology_generation(),
            )
        }) {
            reason
        } else if self.active_pool_config != Some(pool_config) {
            "another texture pool"
        } else if self
            .client
            .as_ref()
            .is_none_or(WindowsD3d11MediaClient::owns_encoders)
        {
            "an encoder the last session left on it"
        } else {
            tracing::info!(
                generation = self.state.generation(),
                "Reusing the held D3D11 media thread for the next session"
            );
            return Ok(());
        };
        tracing::info!(
            generation = self.state.generation(),
            "Retiring the held D3D11 media thread: the next session needs {reason}"
        );
        match self.state.retire_held()? {
            Some(action) => self.finish_release_action(action),
            None => Ok(()),
        }
    }

    pub(crate) fn shutdown(&mut self) -> Result<(), WindowsD3d11Error> {
        let Some(action) = self.state.retire_for_shutdown()? else {
            return Ok(());
        };
        self.finish_release_action(action)
    }

    #[cfg(target_os = "windows")]
    fn retire_device_loss_once(&mut self, generation: u64) -> Result<bool, WindowsD3d11Error> {
        let Some(action) = self.state.retire_for_device_loss_once(generation)? else {
            return Ok(false);
        };
        self.finish_release_action(action)?;
        Ok(true)
    }
}

/// #3117 review: a media coordinator of its own, for the performance
/// check's D3D11 rung. Its media thread, encoders and role leases never
/// share the Studio's ([`AppState::windows_d3d11_media`]): a Record pressed
/// while the rung winds down acquires the Studio's coordinator and creates
/// its own encoder, whatever the rung's thread is doing. Dropping the last
/// role handle retires the rung's thread; dropping the slot shuts down
/// anything left. Only the Windows rung calls it outside tests.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn private_windows_d3d11_media_coordinator() -> WindowsD3d11MediaCoordinatorSlot {
    Arc::new(StdMutex::new(WindowsD3d11MediaCoordinator::new()))
}

impl Drop for WindowsD3d11MediaCoordinator {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(target_os = "windows")]
#[derive(Debug)]
pub(crate) struct WindowsD3d11MediaRoleHandle {
    lease: Option<WindowsD3d11RoleLease>,
    client: WindowsD3d11MediaClient,
    coordinator: std::sync::Weak<StdMutex<WindowsD3d11MediaCoordinator>>,
}

#[cfg(target_os = "windows")]
impl WindowsD3d11MediaRoleHandle {
    pub(crate) fn client(&self) -> WindowsD3d11MediaClient {
        self.client.clone()
    }

    pub(crate) fn role(&self) -> WindowsD3d11MediaRole {
        self.lease
            .as_ref()
            .map_or(WindowsD3d11MediaRole::Preview, |lease| lease.role)
    }
}

#[cfg(target_os = "windows")]
impl Drop for WindowsD3d11MediaRoleHandle {
    fn drop(&mut self) {
        let Some(lease) = self.lease.take() else {
            return;
        };
        let Some(coordinator) = self.coordinator.upgrade() else {
            return;
        };
        let mut coordinator = coordinator
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = coordinator.release_role(lease);
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn acquire_windows_d3d11_media(
    coordinator: &WindowsD3d11MediaCoordinatorSlot,
    selection: WindowsDxgiOutputSelection,
    role: WindowsD3d11MediaRole,
    pool_config: WindowsD3d11TexturePoolConfig,
) -> Result<WindowsD3d11MediaRoleHandle, WindowsD3d11Error> {
    let mut owner = coordinator
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    owner.retire_held_thread_unless_reusable(selection, pool_config)?;
    let (lease, action) = owner.state.acquire(selection.adapter_luid, role)?;
    match action {
        crate::windows_d3d11_device::WindowsD3d11CoordinatorAcquireAction::StartMediaThread => {
            let started = Instant::now();
            let display = MediaThreadDisplay {
                output_index: selection.output_index,
                topology: crate::device_watch::topology_generation(),
            };
            let spawned = WindowsD3d11MediaThread::spawn(selection, lease.generation, pool_config);
            tracing::info!(
                generation = lease.generation,
                elapsed_ms = started.elapsed().as_millis() as u64,
                ok = spawned.is_ok(),
                "D3D11 media thread started"
            );
            match spawned {
                Ok(media_thread) => {
                    owner.client = Some(media_thread.client());
                    owner.media_thread = Some(media_thread);
                    owner.active_adapter_luid = Some(selection.adapter_luid);
                    owner.active_pool_config = Some(pool_config);
                    owner.active_display = Some(display);
                }
                Err(error) => {
                    let rollback = owner.state.release(lease)?;
                    owner.finish_release_action(rollback)?;
                    return Err(error);
                }
            }
        }
        crate::windows_d3d11_device::WindowsD3d11CoordinatorAcquireAction::ReuseMediaThread => {
            if owner.active_adapter_luid != Some(selection.adapter_luid)
                || owner.client.is_none()
                || owner.media_thread.is_none()
            {
                let rollback = owner.state.release(lease)?;
                owner.finish_release_action(rollback)?;
                return Err(WindowsD3d11Error::new(
                    crate::windows_d3d11_device::WindowsD3d11ErrorCode::AdapterMismatch,
                    "D3D11 coordinator state has no matching live media thread",
                ));
            }
        }
    }
    let client = owner.client.clone().ok_or_else(|| {
        WindowsD3d11Error::new(
            crate::windows_d3d11_device::WindowsD3d11ErrorCode::CommandChannelClosed,
            "D3D11 coordinator did not publish its media client",
        )
    })?;
    drop(owner);
    Ok(WindowsD3d11MediaRoleHandle {
        lease: Some(lease),
        client,
        coordinator: Arc::downgrade(coordinator),
    })
}

/// Keeps the running D3D11 media thread alive until dropped (#1330), so a
/// Record that hands over from the Clips session can reuse it.
#[cfg(target_os = "windows")]
#[derive(Debug)]
pub(crate) struct WindowsD3d11MediaHoldHandle {
    hold: WindowsD3d11MediaHold,
    coordinator: std::sync::Weak<StdMutex<WindowsD3d11MediaCoordinator>>,
}

#[cfg(target_os = "windows")]
impl Drop for WindowsD3d11MediaHoldHandle {
    fn drop(&mut self) {
        let Some(coordinator) = self.coordinator.upgrade() else {
            return;
        };
        let mut coordinator = coordinator
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = coordinator.release_hold(self.hold);
    }
}

/// Holds the running D3D11 media thread, if one runs (#1330).
#[cfg(target_os = "windows")]
pub(crate) fn hold_windows_d3d11_media(
    coordinator: &WindowsD3d11MediaCoordinatorSlot,
) -> Option<WindowsD3d11MediaHoldHandle> {
    let hold = coordinator
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .state
        .hold()
        .ok()
        .flatten()?;
    Some(WindowsD3d11MediaHoldHandle {
        hold,
        coordinator: Arc::downgrade(coordinator),
    })
}

#[cfg(target_os = "windows")]
pub(crate) fn retire_windows_d3d11_media_for_device_loss(
    coordinator: &WindowsD3d11MediaCoordinatorSlot,
    generation: u64,
) -> Result<bool, WindowsD3d11Error> {
    coordinator
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retire_device_loss_once(generation)
}

#[derive(Clone)]
pub struct PreviewFrame {
    pub sequence: u64,
    pub bytes: Vec<u8>,
    pub published_at: Instant,
}

#[derive(Debug, Default)]
pub struct PreviewMetricsState {
    pub next_sequence: u64,
    pub last_presented_at: Option<Instant>,
    pub last_presented_sequence: Option<u64>,
    pub present_fps: Option<f64>,
    pub repeated_frames: u64,
    pub surface_resize_count: u64,
    /// When a present report last broadcast `diagnostics.stats` (see
    /// `preview_surface::present_diagnostics_broadcast_due`).
    pub last_present_diagnostics_broadcast_at: Option<Instant>,
}

#[derive(Debug, Default)]
pub struct LayoutIntentState {
    pub latest_intent_id: u64,
    pub latest_needs_camera: bool,
    pub latest_needs_screen: bool,
    pub latest_sources: Option<crate::protocol::SourceSelection>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebSocketQueueTicket {
    enqueued_at: Instant,
    sequence: u64,
}

impl WebSocketQueueTicket {
    /// How long the command has waited in its lane (plan 195 S1: the expiry
    /// log names the queue age).
    pub fn queued_for(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.enqueued_at)
    }
}

#[derive(Debug, Default)]
struct WebSocketQueueTotals {
    current_depth: AtomicU64,
    max_depth: AtomicU64,
    coalesced_count: AtomicU64,
    evicted_or_dropped_count: AtomicU64,
}

#[derive(Debug)]
struct WebSocketQueueMetricsInner {
    pending: StdMutex<BTreeMap<(Instant, u64), ()>>,
    next_sequence: AtomicU64,
    totals: Arc<WebSocketQueueTotals>,
    changed: Notify,
}

impl Drop for WebSocketQueueMetricsInner {
    // Rust 1.99 renames fetch_update to try_update; release builds still use 1.98.
    #[allow(deprecated)]
    fn drop(&mut self) {
        let remaining = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len() as u64;
        if remaining == 0 {
            return;
        }
        let _ = self.totals.current_depth.fetch_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |current| Some(current.saturating_sub(remaining)),
        );
        self.totals
            .evicted_or_dropped_count
            .fetch_add(remaining, Ordering::AcqRel);
    }
}

#[derive(Debug, Clone)]
pub struct TrackedWebSocketQueueMetrics(Arc<WebSocketQueueMetricsInner>);

impl TrackedWebSocketQueueMetrics {
    fn new(totals: Arc<WebSocketQueueTotals>) -> Self {
        Self(Arc::new(WebSocketQueueMetricsInner {
            pending: StdMutex::new(BTreeMap::new()),
            next_sequence: AtomicU64::new(0),
            totals,
            changed: Notify::new(),
        }))
    }

    pub fn record_enqueue(&self) -> WebSocketQueueTicket {
        self.record_enqueue_at(Instant::now())
    }

    fn record_enqueue_at(&self, enqueued_at: Instant) -> WebSocketQueueTicket {
        let sequence = self.0.next_sequence.fetch_add(1, Ordering::AcqRel);
        let ticket = WebSocketQueueTicket {
            enqueued_at,
            sequence,
        };
        self.0
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert((ticket.enqueued_at, ticket.sequence), ());
        let current = self.0.totals.current_depth.fetch_add(1, Ordering::AcqRel) + 1;
        self.0.totals.max_depth.fetch_max(current, Ordering::AcqRel);
        self.0.changed.notify_one();
        ticket
    }

    pub fn record_dequeue_oldest(&self) {
        let removed = self
            .0
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop_first()
            .is_some();
        if removed {
            self.0.totals.current_depth.fetch_sub(1, Ordering::AcqRel);
            self.0.changed.notify_one();
        }
    }

    pub fn record_dequeue(&self, ticket: WebSocketQueueTicket) {
        self.finish(ticket, false);
    }

    pub fn record_evicted_or_dropped(&self, ticket: WebSocketQueueTicket) {
        self.finish(ticket, true);
    }

    pub fn record_rejected_or_dropped(&self) {
        self.0
            .totals
            .evicted_or_dropped_count
            .fetch_add(1, Ordering::AcqRel);
    }

    pub fn record_coalesced_replacement(
        &self,
        replaced: WebSocketQueueTicket,
    ) -> WebSocketQueueTicket {
        let replacement = WebSocketQueueTicket {
            enqueued_at: Instant::now(),
            sequence: self.0.next_sequence.fetch_add(1, Ordering::AcqRel),
        };
        let mut pending = self
            .0
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if pending
            .remove(&(replaced.enqueued_at, replaced.sequence))
            .is_some()
        {
            pending.insert((replacement.enqueued_at, replacement.sequence), ());
            self.0.totals.coalesced_count.fetch_add(1, Ordering::AcqRel);
            drop(pending);
            self.0.changed.notify_one();
            replacement
        } else {
            drop(pending);
            self.record_enqueue()
        }
    }

    fn finish(&self, ticket: WebSocketQueueTicket, dropped: bool) {
        let removed = self
            .0
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&(ticket.enqueued_at, ticket.sequence))
            .is_some();
        if !removed {
            return;
        }
        self.0.totals.current_depth.fetch_sub(1, Ordering::AcqRel);
        self.0.changed.notify_one();
        if dropped {
            self.0
                .totals
                .evicted_or_dropped_count
                .fetch_add(1, Ordering::AcqRel);
        }
    }

    fn oldest_age_ms(&self, now: Instant) -> Option<u64> {
        self.0
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .first_key_value()
            .map(|((enqueued_at, _), _)| {
                now.saturating_duration_since(*enqueued_at).as_millis() as u64
            })
    }

    fn remaining_until_oldest_age_at(
        &self,
        now: Instant,
        oldest_age_limit: Duration,
    ) -> Option<Duration> {
        self.0
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .first_key_value()
            .map(|((enqueued_at, _), _)| {
                oldest_age_limit.saturating_sub(now.saturating_duration_since(*enqueued_at))
            })
    }

    pub fn remaining_until_oldest_age(&self, oldest_age_limit: Duration) -> Option<Duration> {
        self.remaining_until_oldest_age_at(Instant::now(), oldest_age_limit)
    }

    pub async fn wait_until_oldest_age_reaches(&self, oldest_age_limit: Duration) {
        loop {
            // `notify_one` stores a permit when this future has not been polled yet,
            // so a queue change between this line and the age read cannot be lost.
            let changed = self.0.changed.notified();
            match self.remaining_until_oldest_age(oldest_age_limit) {
                Some(remaining) if remaining.is_zero() => return,
                Some(remaining) => {
                    tokio::select! {
                        _ = tokio::time::sleep(remaining) => {}
                        _ = changed => {}
                    }
                }
                None => changed.await,
            }
        }
    }
}

#[derive(Debug, Default)]
struct WebSocketQueueRegistry {
    totals: Arc<WebSocketQueueTotals>,
    connections: StdMutex<Vec<Weak<WebSocketQueueMetricsInner>>>,
}

impl WebSocketQueueRegistry {
    fn register(&self) -> TrackedWebSocketQueueMetrics {
        let metrics = TrackedWebSocketQueueMetrics::new(self.totals.clone());
        let mut connections = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        connections.retain(|connection| connection.strong_count() > 0);
        connections.push(Arc::downgrade(&metrics.0));
        metrics
    }

    fn snapshot(&self, now: Instant) -> WebSocketQueueDiagnosticStats {
        let mut connections = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut oldest_age_ms = None;
        connections.retain(|connection| {
            let Some(connection) = connection.upgrade() else {
                return false;
            };
            let metrics = TrackedWebSocketQueueMetrics(connection);
            if let Some(age_ms) = metrics.oldest_age_ms(now) {
                oldest_age_ms =
                    Some(oldest_age_ms.map_or(age_ms, |oldest: u64| oldest.max(age_ms)));
            }
            true
        });
        WebSocketQueueDiagnosticStats {
            current_depth: self.totals.current_depth.load(Ordering::Acquire),
            max_depth: self.totals.max_depth.load(Ordering::Acquire),
            oldest_age_ms,
            coalesced_count: self.totals.coalesced_count.load(Ordering::Acquire),
            evicted_or_dropped_count: self.totals.evicted_or_dropped_count.load(Ordering::Acquire),
        }
    }
}

#[derive(Debug, Default)]
struct WebSocketCommandLaneRegistry {
    queue: WebSocketQueueRegistry,
    expired_before_dispatch_count: AtomicU64,
    rejected_before_dispatch_count: AtomicU64,
}

impl WebSocketCommandLaneRegistry {
    fn snapshot(&self, now: Instant) -> WebSocketCommandLaneDiagnosticStats {
        WebSocketCommandLaneDiagnosticStats {
            queue: self.queue.snapshot(now),
            expired_before_dispatch_count: self
                .expired_before_dispatch_count
                .load(Ordering::Acquire),
            rejected_before_dispatch_count: self
                .rejected_before_dispatch_count
                .load(Ordering::Acquire),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TrackedWebSocketCommandLaneMetrics {
    queue: TrackedWebSocketQueueMetrics,
    registry: Arc<WebSocketCommandLaneRegistry>,
}

impl TrackedWebSocketCommandLaneMetrics {
    pub fn record_enqueue(&self) -> WebSocketQueueTicket {
        self.queue.record_enqueue()
    }

    pub fn record_dispatch(&self, ticket: WebSocketQueueTicket) {
        self.queue.record_dequeue(ticket);
    }

    pub fn record_expired_before_dispatch(&self) {
        self.registry
            .expired_before_dispatch_count
            .fetch_add(1, Ordering::AcqRel);
    }

    pub fn record_rejected_before_dispatch(&self) {
        self.registry
            .rejected_before_dispatch_count
            .fetch_add(1, Ordering::AcqRel);
    }
}

#[derive(Debug)]
pub struct WebSocketConnectionTransportMetrics {
    pub reliable_response_queue: TrackedWebSocketQueueMetrics,
    pub incoming_command_queue: TrackedWebSocketQueueMetrics,
    pub coalesced_telemetry_queue: TrackedWebSocketQueueMetrics,
}

#[derive(Debug, Default)]
pub struct WebSocketTransportMetrics {
    reliable_response_queue: WebSocketQueueRegistry,
    incoming_command_queue: WebSocketQueueRegistry,
    coalesced_telemetry_queue: WebSocketQueueRegistry,
    command_lanes: StdMutex<BTreeMap<String, Arc<WebSocketCommandLaneRegistry>>>,
    slow_pressure_disconnect_count: AtomicU64,
}

impl WebSocketTransportMetrics {
    pub fn register_connection(&self) -> WebSocketConnectionTransportMetrics {
        WebSocketConnectionTransportMetrics {
            reliable_response_queue: self.reliable_response_queue.register(),
            incoming_command_queue: self.incoming_command_queue.register(),
            coalesced_telemetry_queue: self.coalesced_telemetry_queue.register(),
        }
    }

    pub fn record_slow_pressure_disconnect(&self) {
        self.slow_pressure_disconnect_count
            .fetch_add(1, Ordering::AcqRel);
    }

    pub fn register_command_lane(&self, name: &str) -> TrackedWebSocketCommandLaneMetrics {
        let registry = {
            let mut command_lanes = self
                .command_lanes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            command_lanes
                .entry(name.to_string())
                .or_insert_with(|| Arc::new(WebSocketCommandLaneRegistry::default()))
                .clone()
        };
        TrackedWebSocketCommandLaneMetrics {
            queue: registry.queue.register(),
            registry,
        }
    }

    pub fn snapshot(&self) -> WebSocketTransportDiagnosticStats {
        self.snapshot_at(Instant::now())
    }

    fn snapshot_at(&self, now: Instant) -> WebSocketTransportDiagnosticStats {
        let command_lanes = self
            .command_lanes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(name, lane)| (name.clone(), lane.snapshot(now)))
            .collect();
        WebSocketTransportDiagnosticStats {
            reliable_response_queue: self.reliable_response_queue.snapshot(now),
            incoming_command_queue: self.incoming_command_queue.snapshot(now),
            coalesced_telemetry_queue: self.coalesced_telemetry_queue.snapshot(now),
            command_lanes,
            slow_pressure_disconnect_count: self
                .slow_pressure_disconnect_count
                .load(Ordering::Acquire),
        }
    }
}

/// Debug-only synchronization seam for the maintained command-lane smoke.
///
/// The smoke holds one AccountMaintenance command inside the real WebSocket
/// dispatcher, observes this generation through a separate status request,
/// then proves the operator lanes still reply. The RPCs which reach this
/// object remain protected by the normal admin + explicit smoke admission
/// policy; release builds do not carry the state at all.
#[cfg(debug_assertions)]
#[derive(Debug, Default)]
pub struct CommandLaneSmokeBlocker {
    next_generation: AtomicU64,
    active_generation: AtomicU64,
    released: Notify,
}

#[cfg(debug_assertions)]
impl CommandLaneSmokeBlocker {
    pub async fn block(&self) -> Result<u64, u64> {
        let generation = self
            .next_generation
            .load(Ordering::Acquire)
            .saturating_add(1);
        self.active_generation.compare_exchange(
            0,
            generation,
            Ordering::AcqRel,
            Ordering::Acquire,
        )?;
        self.next_generation.store(generation, Ordering::Release);

        loop {
            // Register the waiter before checking the state so a release which
            // races this edge cannot be lost between the load and await.
            let released = self.released.notified();
            if self.active_generation.load(Ordering::Acquire) != generation {
                return Ok(generation);
            }
            released.await;
        }
    }

    pub fn release(&self) -> Option<u64> {
        let generation = self.active_generation.swap(0, Ordering::AcqRel);
        if generation == 0 {
            return None;
        }
        self.released.notify_waiters();
        Some(generation)
    }

    pub fn status(&self) -> (bool, u64, Option<u64>) {
        let generation = self.next_generation.load(Ordering::Acquire);
        let active_generation = self.active_generation.load(Ordering::Acquire);
        (
            active_generation != 0,
            generation,
            (active_generation != 0).then_some(active_generation),
        )
    }
}

/// Process-global receipt/completion fence shared by every WebSocket
/// dispatcher. A disconnected socket deliberately drains accepted work, so a
/// per-connection fence cannot make a new socket's reconciliation or Stop
/// authoritative.
#[derive(Default)]
pub struct CommandCompletionFence {
    state: StdMutex<CommandCompletionFenceState>,
    changed: Notify,
}

#[derive(Default)]
struct CommandCompletionFenceState {
    next_sequence: u64,
    pending: std::collections::BTreeSet<u64>,
}

impl CommandCompletionFence {
    pub fn begin(self: &Arc<Self>) -> CommandCompletionGuard {
        // Allocation and insertion are one lock edge. Observation can never
        // snapshot a generation whose pending guard is not visible yet.
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let sequence = state
            .next_sequence
            .checked_add(1)
            .expect("command completion fence sequence exhausted");
        state.next_sequence = sequence;
        state.pending.insert(sequence);
        drop(state);
        CommandCompletionGuard {
            fence: self.clone(),
            sequence,
        }
    }

    pub fn observe(self: &Arc<Self>) -> CommandCompletionSnapshot {
        let through_sequence = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .next_sequence;
        CommandCompletionSnapshot {
            fence: self.clone(),
            through_sequence,
        }
    }

    #[cfg(test)]
    pub fn accepted_sequence(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .next_sequence
    }

    async fn wait_through(&self, through_sequence: u64) {
        loop {
            // Enable registration before inspecting pending so
            // `notify_waiters` cannot land between the check and await.
            let changed = self.changed.notified();
            tokio::pin!(changed);
            let _ = changed.as_mut().enable();
            let prior_pending = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .pending
                .range(..=through_sequence)
                .next()
                .is_some();
            if !prior_pending {
                return;
            }
            changed.await;
        }
    }
}

pub struct CommandCompletionGuard {
    fence: Arc<CommandCompletionFence>,
    sequence: u64,
}

impl CommandCompletionGuard {
    /// Global FIFO admission for commands that lack intent IDs. Layout
    /// mutations intentionally do not call this: their established path is
    /// concurrent/latest-wins.
    pub async fn wait_for_turn(&self) {
        loop {
            let changed = self.fence.changed.notified();
            tokio::pin!(changed);
            let _ = changed.as_mut().enable();
            let prior_pending = self
                .fence
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .pending
                .range(..self.sequence)
                .next()
                .is_some();
            if !prior_pending {
                return;
            }
            changed.await;
        }
    }
}

impl Drop for CommandCompletionGuard {
    fn drop(&mut self) {
        self.fence
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pending
            .remove(&self.sequence);
        self.fence.changed.notify_waiters();
    }
}

pub struct CommandCompletionSnapshot {
    fence: Arc<CommandCompletionFence>,
    through_sequence: u64,
}

impl CommandCompletionSnapshot {
    pub async fn wait(&self) {
        self.fence.wait_through(self.through_sequence).await;
    }
}

#[derive(Clone)]
pub struct AppState {
    /// Plan 260 S1.5a: chat avatars, emotes and GIFs, fetched, cached and
    /// served on `/chat-images/` with this run's key.
    pub(crate) chat_images: Arc<crate::chat_images::ChatImages>,
    /// Plan 260 S1.5a: the History view's transcripts.
    pub(crate) comments_history: Arc<crate::comments_history::CommentsHistoryCache>,
    /// Handle for the process-lifetime Tokio runtime captured before any
    /// compositor-owned current-thread runtime is entered. Detached capture
    /// and preview supervisors must use this authority so retiring a
    /// compositor run cannot cancel native teardown or recovery ownership.
    process_runtime: Option<tokio::runtime::Handle>,
    /// Process-wide intake fence set before graceful capture cleanup begins.
    /// Capture/preview admissions read this atomically and fail closed so an
    /// HTTP/WebSocket request cannot create new native ownership during drain.
    process_shutdown_requested: Arc<AtomicBool>,
    /// Wakes the graceful server shutdown task for an authenticated main-
    /// process preparation request. This avoids `SIGTERM`, which Electron
    /// implements as an immediate TerminateProcess on Windows.
    process_shutdown_requested_notify: Arc<Notify>,
    /// Shared terminal result produced only by the process-owned graceful
    /// shutdown future. HTTP request cancellation can therefore never cancel
    /// the recording finalizer that authorizes Electron's shutdown receipt.
    process_shutdown_preparation: Arc<watch::Sender<Option<Result<(), String>>>>,
    /// Linearizes session-start source snapshots with automatic recovery and
    /// idle geometry resync admission. A recovery owns this only until its
    /// persistent source-transition guard is registered; native completion is
    /// deliberately outside this mutex.
    pub(crate) session_start_source_transition_fence: Arc<tokio::sync::Mutex<()>>,
    /// Linearizes only observable recording publication with process cleanup.
    /// Recovery/native source waits never own this fence, so shutdown cannot
    /// be stranded behind AVCaptureSession::stopRunning.
    pub(crate) session_start_publication_fence: Arc<tokio::sync::Mutex<()>>,
    /// Least-privilege renderer transport credential.
    pub token: String,
    /// Electron-main/admin transport credential. Never serialize this through
    /// `BackendConnection` or renderer-facing events.
    pub admin_token: String,
    /// Test RPCs require both a debug build and this explicit runtime switch.
    pub smoke_rpc_enabled: bool,
    pub port: u16,
    /// Fixed-port loopback listener for OAuth callbacks. Providers like X match
    /// redirect URIs EXACTLY (port included), so callbacks cannot ride the
    /// randomly-bound main port; None means the candidate ports were all busy
    /// and redirects fall back to the main port.
    pub oauth_callback_port: Option<u16>,
    pub events: broadcast::Sender<ServerEvent>,
    pub recording: RecordingSlot,
    pub live_source_switch:
        Arc<std::sync::Mutex<crate::live_source_switch::SourceSwitchCoordinator>>,
    /// Serializes user Stop/Force-stop with the shutdown-only idempotent stop
    /// join so process shutdown can never reinterpret an in-flight graceful
    /// stop as a second force request.
    pub(crate) recording_stop_fence: Arc<tokio::sync::Mutex<()>>,
    /// Atomic admission edge shared by session startup and privileged process
    /// interruptions. Main-process status events are UX hints, not authority.
    pub capture_interruption: Arc<CaptureInterruptionCoordinator>,
    pub live_preview: LivePreviewSlot,
    pub preview_frames: broadcast::Sender<Vec<u8>>,
    pub preview_latest_frame: Arc<tokio::sync::RwLock<Option<PreviewFrame>>>,
    pub preview_metrics: Arc<tokio::sync::Mutex<PreviewMetricsState>>,
    pub cameras: CameraPool,
    pub camera_sync_check: Arc<StdMutex<crate::camera_sync_check::SyncCheck>>,
    /// Plan 279 M4: cached per-camera USB bus topology (populated off the open
    /// path; per-AppState overrides take precedence over the process cache in
    /// tests).
    pub camera_topology: Arc<crate::camera_topology::TopologyCache>,
    /// Plan 279 M4: per-slot USB bandwidth reservations and monotonic revision
    /// for shared-bus planning and `UsbFull` keeper pause.
    pub camera_reservations: Arc<crate::camera_topology::BucketReservationTable>,
    pub preview_screen: PreviewScreenSlot,
    /// Hide screen (plan 210 S7): the gate every screen capture publishes
    /// through. In memory only; a launch starts visible.
    pub screen_privacy: Arc<crate::screen_privacy::ScreenPrivacyGate>,
    /// The windows Videorc's own screen capture must leave out (Notes).
    pub protected_windows: Arc<crate::protected_windows::ProtectedWindows>,
    /// Blind spots (plan 283): whether a client wants them, and what it last
    /// heard. In memory only; a launch starts off.
    pub blind_spots: Arc<crate::compositor::blind_spots::BlindSpotsControl>,
    /// Videorc Camera (plan 214): the saved switch, the output and the weak
    /// lease over the preview run.
    pub virtual_camera: Arc<crate::virtual_camera_service::VirtualCameraService>,
    pub preview_surface: PreviewSurfaceSlot,
    /// Serializes preview-surface create/update/destroy transactions. The
    /// compositor lifecycle lock only protects worker ownership; it does not
    /// make the surface status, native-host commands, and owned run id one
    /// atomic transition.
    pub preview_surface_lifecycle: Arc<tokio::sync::Mutex<()>>,
    /// One generation-scoped D3D11 device/media-thread authority shared by
    /// preview, recording, and streaming roles. This slot contains no
    /// renderer-serializable resource handle.
    pub(crate) windows_d3d11_media: WindowsD3d11MediaCoordinatorSlot,
    pub compositor: CompositorSlot,
    /// Plan 260 S1.7: the CPU preview ring (route (d)) the backend writes.
    pub preview_cpu_ring: Arc<crate::preview_cpu_ring::PreviewCpuRingService>,
    /// Plan 260 (L5): the playback's CPU ring (Windows and Linux) and the
    /// decoder's frame store it reads (`playback_cpu_ring.rs`).
    pub playback_cpu_ring: Arc<crate::preview_cpu_ring::PreviewCpuRingService>,
    pub playback_frames: Arc<crate::playback_cpu_ring::PlaybackFrames>,
    /// Plan 260 (L2): the Library's playback on Windows and Linux: the
    /// decoder, the sound and the controls (`playback.rs`).
    pub playback: Arc<crate::playback::PlaybackService>,
    /// Serializes compositor worker stop/start handoffs so concurrent preview and
    /// recording ownership changes cannot orphan a `spawn_blocking` render worker.
    pub compositor_lifecycle: Arc<tokio::sync::Mutex<()>>,
    pub scene: Arc<tokio::sync::Mutex<Scene>>,
    /// Serializes scene storage, revision allocation, compositor publication,
    /// and the scene-changed event as one commit edge.
    pub scene_commit: Arc<tokio::sync::Mutex<()>>,
    /// Serializes takeover output publication with the persisted active-screen
    /// pointer so authoritative `screens.active` reads cannot observe a
    /// different takeover than the recording/compositor output.
    pub active_screen_transition: Arc<tokio::sync::Mutex<()>>,
    /// Serializes the commit edge of layout transactions while allowing source
    /// warm-up to run concurrently. A newer registered intent supersedes older
    /// waiters before they can replace the last good scene.
    pub layout_intents: Arc<tokio::sync::Mutex<LayoutIntentState>>,
    /// Lock-free mirror of `layout_intents.latest_intent_id`. Registration
    /// publishes this while holding the intent mutex, so detached camera and
    /// screen workers can reject stale admission without introducing a
    /// layout-intent/preview-runtime lock-order cycle.
    latest_layout_intent_id: Arc<AtomicU64>,
    /// Synchronous linearization gate shared by layout registration and the
    /// final, non-awaiting mutation edge of camera/screen admission.
    layout_source_admission: Arc<StdMutex<()>>,
    /// Plan 220 S1.4a: one UI settings batch at a time, held across the
    /// transaction and the `ui.settings.changed` emit, so the events every
    /// window hears carry revisions in order.
    pub(crate) ui_settings_write: Arc<StdMutex<()>>,
    pub source_registry: Arc<tokio::sync::Mutex<SourceRegistry>>,
    pub diagnostics: Arc<tokio::sync::Mutex<DiagnosticStats>>,
    /// Shared camera/render health authority latches. Every diagnostics writer
    /// derives the published stage from this camera-first aggregate so the
    /// independent render supervisor cannot transiently erase camera decay.
    pub(crate) capture_health_stage_latches: CaptureHealthStageLatchesSlot,
    /// Single mutation authority for capture auto-heal and operator retry.
    /// Source restart work is generation-scoped inside the coordinator so a
    /// stale completion cannot overwrite a newer capture configuration.
    pub capture_recovery: CaptureRecoverySlot,
    /// One synchronous gate linearizes an explicit camera mutation's
    /// `{mutation epoch + 1, admission = 0}` with a health handler's
    /// `{sampled mutation epoch matches, admission = ticket}`. Preview camera
    /// checks the same gate while holding native mutation authority.
    capture_recovery_admission: Arc<StdMutex<CaptureRecoveryAdmissionState>>,
    /// Exact compositor-consumer delivery evidence for recovery verification.
    /// This is a synchronous slot because the render loop updates it on every
    /// tick; identity changes reset the generation-bound baseline.
    pub capture_recovery_compositor_evidence: CaptureRecoveryCompositorEvidenceSlot,
    /// Serializes the ancillary diagnostics mirror and remembers the newest
    /// recovery revision mirrored there. Renderer events are committed
    /// synchronously under the coordinator lock and never await this lane.
    pub capture_recovery_published_revision: Arc<tokio::sync::Mutex<u64>>,
    /// Debug+smoke-only generation-bound producer-stall injection. Production
    /// builds contain neither this state nor the arming RPC.
    #[cfg(debug_assertions)]
    pub capture_recovery_smoke_fault: CaptureRecoverySmokeFaultSlot,
    pub websocket_transport_metrics: Arc<WebSocketTransportMetrics>,
    /// Defines one process-wide intake order while global fence/order metadata
    /// is attached to a command before it enters a per-socket queue.
    pub websocket_command_admission: Arc<StdMutex<()>>,
    /// One import across all renderer connections, including queued work.
    pub screen_import_capacity: Arc<tokio::sync::Semaphore>,
    /// Serialize list snapshots with their events, never image preparation.
    pub screen_list_publication: Arc<StdMutex<()>>,
    /// The same for banners (plan 186): `banners.changed` snapshots leave in
    /// order, never behind an import's decode.
    pub banner_list_publication: Arc<StdMutex<()>>,
    /// Wakes the banner timer task (plan 186 S10) after any banner change.
    pub banner_timer_wake: Arc<tokio::sync::Notify>,
    /// The same for sounds (plan 189): `sounds.changed` snapshots leave in
    /// order, never behind an import's decode.
    pub sound_list_publication: Arc<StdMutex<()>>,
    /// The soundboard player (plan 189): the decoded library, the playing
    /// voices and the session bus they go into.
    pub soundboard: Arc<crate::sound_player::SoundPlayer>,
    /// Plan 268: the video takeover playing; its frames land in the
    /// compositor runtime's takeover slot.
    pub video_takeover: Arc<crate::video_takeover_player::VideoTakeoverPlayer>,
    /// Plan 268 C1: the "Starting soon" countdown running, if any.
    pub countdown: Arc<crate::countdown::CountdownService>,
    /// Plan 268: the compositor's takeover slot (video frames and the
    /// countdown's clock land here).
    pub takeover_frames: Arc<crate::video_takeover_player::TakeoverFrames>,
    /// Chat commands (plan 226): the saved list chat delivery matches against
    /// in memory, and its publication order.
    pub chat_commands: Arc<crate::chat_commands::ChatCommandsRuntime>,
    /// Completion truth for layout/live-control mutations across reconnects.
    pub operator_command_fence: Arc<CommandCompletionFence>,
    /// Physical camera/screen transition completion, independent from the
    /// bounded command response that admitted the transition. Session startup
    /// snapshots this fence after command ordering so it cannot publish while
    /// an older native source supervisor is still changing device ownership.
    pub source_transition_fence: Arc<CommandCompletionFence>,
    /// FIFO receipt order for non-idempotent live controls across reconnects.
    pub live_control_command_order: Arc<CommandCompletionFence>,
    /// Start completion truth used by Stop across reconnects/admin sockets.
    pub session_start_command_fence: Arc<CommandCompletionFence>,
    #[cfg(debug_assertions)]
    pub command_lane_smoke_blocker: Arc<CommandLaneSmokeBlocker>,
    pub last_audio_meter: Arc<tokio::sync::Mutex<Option<AudioMeterSampleSnapshot>>>,
    pub logs: Arc<StdMutex<Vec<BackendLogEvent>>>,
    pub database: Database,
    /// Remote-control surface (Stream Deck et al): enabled flag, rotatable
    /// token, renderer-published describe/state snapshots, intent debounce.
    pub remote_control: crate::remote_control::RemoteControlSlot,
    /// Bumped on remote token regenerate/disable: live remote sockets watch
    /// it and close, so a rotated token cuts existing clients immediately.
    pub remote_generation: tokio::sync::watch::Sender<u64>,
    /// Phone remote (LAN, protocol 2): paired devices, pairing ticket, the
    /// listener's shutdown handle, and the client count that gates chat
    /// projection in `emit_event`.
    pub remote_lan: crate::remote_lan::RemoteLanSlot,
    /// Plan 209: the agents a streamer connected (tokens hashed), the Agents
    /// switch and the persisted port.
    pub agent_registry: Arc<StdMutex<crate::agent_registry::AgentRegistry>>,
    /// Plan 209: the Agents listener's bound port, rate limiter, pending
    /// Studio intents, the Studio's projection and the renderer socket count.
    pub agents: crate::agent_mcp::AgentMcpSlot,
    /// Videorc Cloud (plan 184): the settings, the account's `cloud` block,
    /// and the show this computer feeds or may resume. Key material lives
    /// only inside it, never in anything it serializes.
    pub cloud_show: crate::cloud_show::CloudShowSlot,
    pub resource_authority: ResourceAuthority,
    pub oauth: Arc<OAuthSessions>,
    /// Pending 3-legged OAuth 1.0a authorizations for X Live (keyed by
    /// request token — OAuth 1.0a callbacks carry no `state` param).
    pub x_oauth1: Arc<crate::x_oauth1::XOauth1Sessions>,
    pub ffmpeg_work: Arc<FfmpegWorkCoordinator>,
    pub cloud_live_hold: Arc<StdMutex<Option<crate::ffmpeg_work::LiveHold>>>,
    pub noise_cleanup: Arc<crate::noise_cleanup::NoiseCleanupRegistry>,
    /// Live Clean cut workers by job id (plan 119): cancel and shutdown
    /// interrupt reach the running worker through it.
    pub clean_cut: Arc<crate::clean_cut::CleanCutRegistry>,
    /// Set once the first session start is admitted in this process; the
    /// start latency timeline reports that first start as `cold`.
    pub recording_started_once: Arc<AtomicBool>,
    /// Stop latency timeline handed from the stop request to `monitor_session`,
    /// which publishes it with the terminal status.
    pub recording_stop_timeline:
        Arc<StdMutex<Option<crate::recording_timeline::RecordingStopTimeline>>>,
    /// Background MP4 finalization jobs (instant-record P2). Consulted by the
    /// Library, the quit path and the updater gate.
    pub recording_finalization: Arc<crate::recording_finalization::RecordingFinalizationRegistry>,
    pub performance_check: Arc<crate::performance_check::PerformanceCheckRuntime>,
    /// Anonymous usage stats (Settings → General → Privacy): the switch and
    /// the delivery queue's lock. Off until boot reads the setting.
    pub usage_stats: Arc<crate::usage_stats::UsageStatsRuntime>,
    /// Plan 237: the stream report email's sender (wake-up, the run's env
    /// switch, and the one-send-at-a-time lock).
    pub stream_report: Arc<crate::stream_report_email::StreamReportRuntime>,
    /// Plan 187: the Discord go-live announcer's fact channel and settings lock.
    pub discord_announce: Arc<crate::discord_announce::DiscordAnnounceRuntime>,
    /// A person's own AI keys (plan 285). Empty while the hidden switch is off.
    pub ai_keys: Arc<crate::ai_keys::AiKeyRing>,
    /// Microphone kept open while Studio is visible (instant-record P5);
    /// `session.start` takes it instead of opening the device.
    pub warm_microphone: Arc<crate::warm_microphone::WarmMicrophoneSlot>,
    /// #1068: the Clips session's live microphone, carried to the Record or
    /// Go Live session that replaces it.
    pub microphone_handover: Arc<crate::session_audio::MicrophoneHandover>,
    pub live_chat: LiveChatSlot,
    /// Chat moderation (plan 140 S4): pending removals, their timers and the
    /// rate limiter. The durable rows live in SQLite.
    pub live_chat_moderation: crate::live_chat_moderation::ModerationSlot,
    pub live_chat_persistence: LiveChatPersistence,
    /// One viewer total per session across every sampler (plan 055, B1).
    pub viewer_aggregator: Arc<std::sync::Mutex<crate::viewer_stats::ViewerAggregator>>,
    /// Follower and subscriber counts per platform for the session (plan 055, S3).
    pub audience: Arc<std::sync::Mutex<crate::audience::AudienceHub>>,
    /// The shared YouTube Data API quota breaker and usage counter (plan 094).
    pub youtube_quota: crate::youtube_quota::YouTubeQuotaSlot,
    /// Serializes mid-session OAuth refreshes (plan 055, B2).
    pub platform_token_refresh: Arc<tokio::sync::Mutex<()>>,
    /// In-memory product-account session override (deep-link sign-in / Sign out).
    /// None falls back to the dev env mock; persistent token storage replaces it.
    pub account_session: Arc<tokio::sync::Mutex<Option<VideorcAccountSnapshot>>>,
    /// Serializes product-account intent generation, remote code exchange,
    /// refresh, and sign-out so a stale completion cannot publish after a newer
    /// sign-in intent or explicit sign-out.
    pub account_auth_transition: Arc<tokio::sync::Mutex<()>>,
    /// Latest accepted product-account refresh. This is separate from sign-in
    /// intent generation so overlapping refreshes for the same account remain
    /// latest-request-wins across WebSocket reconnects.
    pub account_refresh_generation: Arc<AtomicU64>,
    /// Latest accepted entitlement refresh. This is separate from sign-in
    /// intent generation so overlapping refreshes for the same account are
    /// still latest-request-wins.
    pub account_entitlement_refresh_generation: Arc<AtomicU64>,
    pub captions: crate::captions::CaptionsSlot,
    /// Per-output burn-in caption bars (std mutex: read from the synchronous
    /// compositor render thread). Primary and auxiliary may use different
    /// raster dimensions for split 4K-record/1080p-stream sessions.
    pub caption_overlay: crate::captions::CaptionOverlaySlots,
    /// Comment-highlight overlay (Comments upgrade S2): independent from the
    /// captions bar — highlight top, captions bottom, coexisting.
    pub highlight_overlay: crate::captions::CaptionOverlaySlot,
    /// The same card rasterized for the vertical simulcast leg's portrait
    /// canvas. Installed and cleared together with `highlight_overlay`.
    pub simulcast_highlight_overlay: crate::captions::CaptionOverlaySlot,
    /// The chat box (plan 215 G): the last few chat messages, painted by the
    /// renderer and pushed through `chat.overlay.set`, like the highlight.
    pub chat_overlay: crate::captions::CaptionOverlaySlot,
    pub chat_overlay_generation: Arc<StdMutex<u64>>,
    /// The chat box rasterized for the vertical simulcast leg's portrait
    /// canvas. Installed and cleared together with `chat_overlay`.
    pub simulcast_chat_overlay: crate::captions::CaptionOverlaySlot,
    /// The Buddy avatar overlay (plan 164 Phase C): one raster per output
    /// target, pushed by the renderer through `buddy.overlay.set`.
    pub buddy_overlay: crate::captions::CaptionOverlaySlots,
    /// Which avatar state shows and the bubble that is up (`cohost.buddy.state`).
    pub buddy_overlay_state: crate::buddy_overlay::BuddyOverlayStateSlot,
    /// The Buddy's pet on stream (plan 168 Phase B): pre-scaled atlases per
    /// leg and the per-frame draw (std mutex: read from the render threads).
    pub buddy_sprite: crate::buddy_sprite::BuddySpriteSlot,
    /// Prepared banner bitmaps and their off-lock worker (plan 186 S3; std
    /// mutexes, read from the render threads).
    pub banner_prepare: crate::banner_prepare::BannerPrepareService,
    /// Plan 232: the latest frame of every showing HTML overlay, the targets
    /// main renders and what main reports about its pages.
    pub html_overlays: crate::html_overlay::HtmlOverlayService,
    /// Plan 278 F3b: the on-device models downloaded on first use.
    pub models: crate::model_store::ModelStore,
    /// PERF-02: finished image-banner assets for the cloud room's static
    /// graphics, reused while the banner file and size are unchanged.
    pub cloud_graphics_rasters: crate::cloud_graphics::BannerRasterCache,
    /// Backend-owned acknowledgement/lifetime for the viewer-facing comment
    /// card. The image slot above and this state are mutated under this
    /// state-machine lock so stale expiry tasks cannot clear newer cards.
    pub comment_highlight: crate::comment_highlight::CommentHighlightSlot,
    /// Linearizes the bounded comment-card commit edge with authoritative
    /// message tombstones and compositor Live -> non-Live invalidation. Image
    /// decode and chat persistence must stay outside this fence.
    pub(crate) comment_highlight_commit: Arc<tokio::sync::Mutex<()>>,
    /// Live Co-host engine: per-session open questions, flags, mood, and the
    /// tick scheduler. Settings are loaded from `app_settings` at startup.
    pub cohost: crate::cohost::CohostSlot,
    /// Know your viewers (plan 225): the per-session arrival set, the
    /// pending `!link` words and the detached store writes.
    pub community: crate::community_service::CommunitySlot,
    /// The stream watchdog (plan 223): the alerts, the checks' clocks and
    /// the settings. A std mutex: the audio-levels task and every health
    /// event touch it and return.
    pub watchdog: crate::watchdog::WatchdogSlot,
    /// The last seconds of live-caption finals for the co-host spotlight lane
    /// (plan 060 S3). A std mutex on purpose: the caption coordinator appends
    /// without ever waiting on the engine's async lock.
    pub cohost_transcript: crate::cohost::CohostTranscriptSlot,
    /// The last five minutes of transcript finals from either caption intent
    /// (plan 068 S3). Std mutex: the caption task appends and returns.
    pub cohost_recent_speech: crate::cohost::CohostRecentSpeechSlot,
    /// Voice activity the caption task computed from the frames it received
    /// (plan 068 D9). Never touched by the audio thread.
    pub cohost_voice: crate::cohost::CohostVoiceSlot,
    /// Clip-that phrase matcher state (plan 068 D6). Std mutex: the caption
    /// task matches and returns.
    pub clip_marks: crate::clip_marks::ClipMarkDetectorSlot,
    /// The replay buffer (plan 181): the ring of the session that owns it.
    pub replay: crate::replay_buffer::ReplaySlot,
    /// Buddy voice-command detector and the engine session it serves (plan
    /// 140 S2). Std mutex: the caption task observes a final and returns.
    pub cohost_commands: crate::cohost_command::CommandDetectorSlot,
    /// Plan 170 D12: the account Buddy library (its cache, job queue, sync
    /// clock and pending edits).
    pub buddy_library: Arc<crate::cohost_library::LibraryShared>,
}

/// The path of a stream address as it may be shown: the application's name
/// (`/app`, `/live2`) when it is a known one, and nothing of what follows.
pub(crate) fn short_stream_path(path: &str) -> String {
    const APPLICATIONS: [&str; 5] = ["app", "live", "live2", "rtmp", "x"];
    const PLACEHOLDER: &str = "<stream-key>";
    let inner = path.trim_matches('/');
    if path.is_empty() {
        return String::new();
    }
    match inner.split_once('/') {
        Some((first, more)) if APPLICATIONS.contains(&first) => {
            let more = if more == PLACEHOLDER {
                more
            } else {
                "••••"
            };
            format!("/{first}/{more}")
        }
        None if inner == PLACEHOLDER => format!("/{inner}"),
        _ => "/••••".to_string(),
    }
}

/// Masks the path and the options of every `rtmp://`, `rtmps://` and `srt://`
/// URL in a text. FFmpeg
/// reports output failures with the full destination URL, and for RTMP
/// destinations the path IS the stream key (seen live on 2026-09-26: a Kick
/// key landed in `backend.log` and the in-app log). Host and port stay so the
/// destination is still recognisable.
pub(crate) fn redact_stream_urls(message: &str) -> String {
    const SCHEMES: [&str; 3] = ["rtmps://", "rtmp://", "srt://"];
    let lower = message.to_ascii_lowercase();
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while !rest.is_empty() {
        let Some((idx, scheme)) = SCHEMES
            .into_iter()
            .filter_map(|scheme| {
                let here = message.len() - rest.len();
                lower[here..].find(scheme).map(|idx| (idx, scheme))
            })
            .min_by_key(|(idx, _)| *idx)
        else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..idx]);
        let after_scheme = &rest[idx + scheme.len()..];
        let host_end = after_scheme
            .find(|c: char| matches!(c, '/' | '?' | '#' | '|' | '"' | '\'') || c.is_whitespace())
            .unwrap_or(after_scheme.len());
        let host = &after_scheme[..host_end];
        out.push_str(scheme);
        // Custom RTMP servers can carry `user:password@` in the authority.
        match host.rsplit_once('@') {
            Some((_, host)) => {
                out.push_str("••••@");
                out.push_str(host);
            }
            None => out.push_str(host),
        }
        let tail = &after_scheme[host_end..];
        if tail.starts_with(['/', '?', '#']) {
            let path_end = tail
                .find(|c: char| c == '|' || c.is_whitespace() || c == '"' || c == '\'')
                .unwrap_or(tail.len());
            // FFmpeg writes `Error opening <url>: <reason>`; the colon is
            // punctuation, not part of the key.
            let path_end = tail[..path_end].trim_end_matches([':', ',', ')']).len();
            let (path, options) = match tail[..path_end].split_once(['?', '#']) {
                Some((path, options)) => (path, Some(options)),
                None => (&tail[..path_end], None),
            };
            out.push_str(&short_stream_path(path));
            if options.is_some() {
                out.push_str("?••••");
            }
            rest = &tail[path_end..];
        } else {
            rest = tail;
        }
    }
    out
}

impl AppState {
    pub fn new(
        token: String,
        port: u16,
        events: broadcast::Sender<ServerEvent>,
        database: Database,
    ) -> Self {
        let chat_image_dir = database.chat_image_cache_dir();
        let models = {
            let events = events.clone();
            crate::model_store::ModelStore::beside(database.path(), move |models| {
                let _ = events.send(ServerEvent::new(
                    crate::model_store::MODELS_CHANGED_EVENT,
                    models,
                ));
            })
        };
        let oauth_store_path = (database.path().to_string_lossy() != ":memory:")
            .then(|| database.path().with_extension("oauth-pending.json"));
        // Plan 223: the watchdog's settings and the active takeover, read
        // once at startup; the Screens transition keeps the takeover current.
        let watchdog_settings = crate::watchdog::load_settings(&database);
        let watchdog_takeover = crate::watchdog::load_takeover(&database);
        // Plan 172 D5: the default Buddy wears its bundled pack when it ships.
        // Plan 236 D3: the persona named "Buddy" is renamed once first.
        let cohost_settings = crate::cohost_library::alive::default_buddy_alive(
            &database,
            crate::cohost::migrate_cohost_settings(
                &database,
                crate::cohost::load_cohost_settings(&database),
            ),
            crate::resource_authority::configured_managed_buddy_roots()
                .get(1)
                .map(std::path::PathBuf::as_path),
        );
        let compositor_runtime = initial_compositor_state();
        let takeover_frames = compositor_runtime.takeover_frames();
        let buddy_sprite = crate::buddy_sprite::BuddySpriteSlot::new(
            &cohost_settings.persona,
            crate::overlay_layout::load_overlay_layout(&database).buddy,
            Some(events.clone()),
        );
        // Plan 168 Phase C: the animator draws the pet (gaze, talk, blink,
        // sleep, reactions, motion) instead of Phase B's static cell.
        buddy_sprite.set_source(Box::new(
            crate::buddy_animator::BuddyAnimatorSource::for_persona(&cohost_settings.persona),
        ));
        let ai_keys = Arc::new(
            crate::ai_keys::AiKeyRing::from_env()
                .with_choices(|| database.load_setting(crate::ai_keys::CHOICES_SETTING)),
        );
        Self {
            chat_images: Arc::new(crate::chat_images::ChatImages::for_run(chat_image_dir)),
            comments_history: Arc::new(crate::comments_history::CommentsHistoryCache::default()),
            process_runtime: tokio::runtime::Handle::try_current().ok(),
            process_shutdown_requested: Arc::new(AtomicBool::new(false)),
            process_shutdown_requested_notify: Arc::new(Notify::new()),
            process_shutdown_preparation: Arc::new(watch::channel(None).0),
            session_start_source_transition_fence: Arc::new(tokio::sync::Mutex::new(())),
            session_start_publication_fence: Arc::new(tokio::sync::Mutex::new(())),
            token,
            admin_token: uuid::Uuid::new_v4().to_string(),
            smoke_rpc_enabled: cfg!(debug_assertions)
                && std::env::var("VIDEORC_ENABLE_SMOKE_RPC").as_deref() == Ok("1"),
            port,
            oauth_callback_port: None,
            events,
            recording: Arc::new(tokio::sync::Mutex::new(None)),
            live_source_switch: Arc::new(std::sync::Mutex::new(
                crate::live_source_switch::SourceSwitchCoordinator::default(),
            )),
            recording_stop_fence: Arc::new(tokio::sync::Mutex::new(())),
            capture_interruption: Arc::new(CaptureInterruptionCoordinator::default()),
            live_preview: Arc::new(tokio::sync::Mutex::new(initial_live_preview_state())),
            preview_frames: broadcast::channel(PREVIEW_FRAME_CHANNEL_CAPACITY).0,
            preview_latest_frame: Arc::new(tokio::sync::RwLock::new(None)),
            preview_metrics: Arc::new(tokio::sync::Mutex::new(PreviewMetricsState::default())),
            cameras: CameraPool::default(),
            camera_sync_check: Arc::default(),
            camera_topology: Arc::new(crate::camera_topology::TopologyCache::new()),
            camera_reservations: Arc::new(crate::camera_topology::BucketReservationTable::new()),
            preview_screen: Arc::new(tokio::sync::Mutex::new(initial_preview_screen_state())),
            screen_privacy: Arc::new(crate::screen_privacy::ScreenPrivacyGate::default()),
            protected_windows: Arc::new(crate::protected_windows::ProtectedWindows::default()),
            blind_spots: Arc::default(),
            virtual_camera: Arc::new(
                crate::virtual_camera_service::VirtualCameraService::default(),
            ),
            preview_surface: Arc::new(tokio::sync::Mutex::new(initial_preview_surface_state())),
            preview_surface_lifecycle: Arc::new(tokio::sync::Mutex::new(())),
            windows_d3d11_media: Arc::new(StdMutex::new(WindowsD3d11MediaCoordinator::new())),
            compositor: Arc::new(tokio::sync::Mutex::new(compositor_runtime)),
            preview_cpu_ring: Arc::new(crate::preview_cpu_ring::PreviewCpuRingService::default()),
            playback_cpu_ring: Arc::new(crate::preview_cpu_ring::PreviewCpuRingService::default()),
            playback_frames: Arc::new(crate::playback_cpu_ring::PlaybackFrames::default()),
            playback: Arc::new(crate::playback::PlaybackService::default()),
            compositor_lifecycle: Arc::new(tokio::sync::Mutex::new(())),
            scene: Arc::new(tokio::sync::Mutex::new(default_scene())),
            scene_commit: Arc::new(tokio::sync::Mutex::new(())),
            active_screen_transition: Arc::new(tokio::sync::Mutex::new(())),
            layout_intents: Arc::new(tokio::sync::Mutex::new(LayoutIntentState::default())),
            latest_layout_intent_id: Arc::new(AtomicU64::new(0)),
            layout_source_admission: Arc::new(StdMutex::new(())),
            ui_settings_write: Arc::new(StdMutex::new(())),
            source_registry: Arc::new(tokio::sync::Mutex::new(SourceRegistry::new())),
            diagnostics: Arc::new(tokio::sync::Mutex::new(idle_diagnostics())),
            capture_health_stage_latches: new_capture_health_stage_latches_slot(),
            capture_recovery: new_capture_recovery_slot(),
            capture_recovery_admission: Arc::new(StdMutex::new(CaptureRecoveryAdmissionState {
                camera_mutation_epoch: INITIAL_CAPTURE_RECOVERY_CAMERA_MUTATION_EPOCH,
                admission_epoch: 0,
                next_explicit_camera_mutation_lease_id: 1,
                active_explicit_camera_mutation_leases: BTreeSet::new(),
            })),
            capture_recovery_compositor_evidence: new_capture_recovery_compositor_evidence_slot(),
            capture_recovery_published_revision: Arc::new(tokio::sync::Mutex::new(0)),
            #[cfg(debug_assertions)]
            capture_recovery_smoke_fault: new_capture_recovery_smoke_fault_slot(),
            websocket_transport_metrics: Arc::new(WebSocketTransportMetrics::default()),
            websocket_command_admission: Arc::new(StdMutex::new(())),
            screen_import_capacity: Arc::new(tokio::sync::Semaphore::new(1)),
            screen_list_publication: Arc::new(StdMutex::new(())),
            banner_list_publication: Arc::new(StdMutex::new(())),
            banner_timer_wake: Arc::new(tokio::sync::Notify::new()),
            sound_list_publication: Arc::new(StdMutex::new(())),
            soundboard: Arc::new(crate::sound_player::SoundPlayer::default()),
            video_takeover: Arc::new(
                crate::video_takeover_player::VideoTakeoverPlayer::with_frames(
                    takeover_frames.clone(),
                ),
            ),
            countdown: Arc::default(),
            takeover_frames,
            chat_commands: Arc::new(crate::chat_commands::ChatCommandsRuntime::load(&database)),
            operator_command_fence: Arc::new(CommandCompletionFence::default()),
            source_transition_fence: Arc::new(CommandCompletionFence::default()),
            live_control_command_order: Arc::new(CommandCompletionFence::default()),
            session_start_command_fence: Arc::new(CommandCompletionFence::default()),
            #[cfg(debug_assertions)]
            command_lane_smoke_blocker: Arc::new(CommandLaneSmokeBlocker::default()),
            last_audio_meter: Arc::new(tokio::sync::Mutex::new(None)),
            logs: Arc::new(StdMutex::new(Vec::new())),
            live_chat_persistence: LiveChatPersistence::new(database.clone()),
            viewer_aggregator: Arc::default(),
            audience: Arc::default(),
            youtube_quota: crate::youtube_quota::new_youtube_quota_slot(),
            platform_token_refresh: Arc::default(),
            cloud_show: {
                let slot = crate::cloud_show::new_cloud_show_slot_remembering(
                    crate::cloud_show::load_settings(&database),
                    crate::cloud_show::load_remembered_show(&database),
                );
                {
                    let mut runtime = crate::cloud_show::lock(&slot);
                    runtime.device = crate::cloud_show::load_device(&database);
                    runtime.device_name = Some(Arc::new(tokio::sync::OnceCell::new()));
                }
                slot
            },
            database,
            remote_control: std::sync::Arc::new(StdMutex::new(
                crate::remote_control::RemoteControlRuntime::load_from_secrets(),
            )),
            remote_generation: tokio::sync::watch::channel(0).0,
            remote_lan: crate::remote_lan::new_remote_lan_slot(
                crate::remote_lan::LanRuntime::load_from_secrets(),
            ),
            agent_registry: Arc::new(StdMutex::new(
                crate::agent_registry::AgentRegistry::load_from_secrets(),
            )),
            agents: crate::agent_mcp::new_agent_mcp_slot(),
            resource_authority: ResourceAuthority::default(),
            oauth: Arc::new(OAuthSessions::new_with_secret_store(
                oauth_store_path,
                crate::secrets::put_secret,
                crate::secrets::delete_secret,
            )),
            x_oauth1: Arc::new(crate::x_oauth1::XOauth1Sessions::default()),
            cloud_live_hold: Arc::new(StdMutex::new(None)),
            ffmpeg_work: Arc::new(FfmpegWorkCoordinator::new()),
            noise_cleanup: Arc::new(crate::noise_cleanup::NoiseCleanupRegistry::default()),
            clean_cut: Arc::new(crate::clean_cut::CleanCutRegistry::default()),
            recording_started_once: Arc::new(AtomicBool::new(false)),
            recording_stop_timeline: Arc::new(StdMutex::new(None)),
            recording_finalization: Arc::new(
                crate::recording_finalization::RecordingFinalizationRegistry::default(),
            ),
            performance_check: Arc::default(),
            usage_stats: Arc::default(),
            stream_report: Arc::default(),
            discord_announce: Arc::default(),
            ai_keys,
            warm_microphone: Arc::new(crate::warm_microphone::WarmMicrophoneSlot::default()),
            microphone_handover: Arc::default(),
            live_chat: Arc::new(tokio::sync::Mutex::new(LiveChatCoordinator::default())),
            community: crate::community_service::new_slot(),
            watchdog: crate::watchdog::new_slot(watchdog_settings, watchdog_takeover),
            live_chat_moderation: crate::live_chat_moderation::new_moderation_slot(),
            account_session: Arc::new(tokio::sync::Mutex::new(
                crate::account::restore_persisted_account(),
            )),
            account_auth_transition: Arc::new(tokio::sync::Mutex::new(())),
            account_refresh_generation: Arc::new(AtomicU64::new(0)),
            account_entitlement_refresh_generation: Arc::new(AtomicU64::new(0)),
            captions: crate::captions::new_captions_slot(),
            caption_overlay: crate::captions::new_caption_overlay_slots(),
            highlight_overlay: crate::captions::new_caption_overlay_slot(),
            simulcast_highlight_overlay: crate::captions::new_caption_overlay_slot(),
            chat_overlay: crate::captions::new_caption_overlay_slot(),
            chat_overlay_generation: Arc::new(StdMutex::new(0)),
            simulcast_chat_overlay: crate::captions::new_caption_overlay_slot(),
            buddy_overlay: crate::captions::new_caption_overlay_slots(),
            buddy_overlay_state: crate::buddy_overlay::new_buddy_overlay_state_slot(
                cohost_settings.persona.id.clone(),
            ),
            buddy_sprite,
            banner_prepare: crate::banner_prepare::BannerPrepareService::new(),
            html_overlays: crate::html_overlay::HtmlOverlayService::default(),
            models,
            cloud_graphics_rasters: crate::cloud_graphics::BannerRasterCache::default(),
            comment_highlight: crate::comment_highlight::new_comment_highlight_slot(),
            comment_highlight_commit: Arc::new(tokio::sync::Mutex::new(())),
            cohost: crate::cohost::new_cohost_slot(cohost_settings),
            cohost_transcript: crate::cohost::new_cohost_transcript_slot(),
            cohost_recent_speech: crate::cohost::new_cohost_recent_speech_slot(),
            cohost_voice: crate::cohost::new_cohost_voice_slot(),
            clip_marks: crate::clip_marks::new_clip_mark_detector_slot(),
            replay: crate::replay_buffer::new_replay_slot(),
            cohost_commands: crate::cohost_command::new_command_detector_slot(),
            buddy_library: Arc::new(crate::cohost_library::LibraryShared::new()),
        }
    }

    /// The port OAuth redirect URIs must use: the fixed callback listener when
    /// it bound, else the dynamic main port (still fine for providers that
    /// accept any loopback port, like Google).
    pub fn oauth_redirect_port(&self) -> u16 {
        self.oauth_callback_port.unwrap_or(self.port)
    }

    /// Non-blocking cached USB topology lookup for `camera_id` (plan 279 M4).
    /// Checks per-state test overrides first, then the process cache populated
    /// off the open path during device enumeration, falling back to `Unknown`.
    pub fn camera_topology_for(
        &self,
        camera_id: &str,
    ) -> crate::camera_topology::CameraBusTopology {
        // Per-state test overrides take precedence (even for fixture cameras
        // in M4 integration tests).
        if let Some(topo) = self.camera_topology.get(camera_id) {
            return topo;
        }
        let alt = crate::camera_capture::camera_alternate_id_for(camera_id);
        if let Some(alt_id) = alt.as_deref()
            && let Some(topo) = self.camera_topology.get(alt_id)
        {
            return topo;
        }
        if crate::camera_topology::is_non_usb_virtual_camera_id(camera_id) {
            return crate::camera_topology::CameraBusTopology::NonUsb;
        }
        let global = crate::camera_topology::global_topology_cache();
        if let Some(topo) = global.get(camera_id) {
            return topo;
        }
        if let Some(alt_id) = alt.as_deref()
            && let Some(topo) = global.get(alt_id)
        {
            return topo;
        }
        crate::camera_topology::CameraBusTopology::Unknown
    }

    pub(crate) fn publish_latest_layout_intent_id(&self, intent_id: u64) {
        self.latest_layout_intent_id
            .store(intent_id, Ordering::Release);
    }

    pub(crate) fn invalidate_layout_source_work(&self) {
        let _admission = self.lock_layout_source_admission();
        self.latest_layout_intent_id.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn latest_layout_intent_id(&self) -> u64 {
        self.latest_layout_intent_id.load(Ordering::Acquire)
    }

    pub(crate) fn lock_layout_source_admission(&self) -> std::sync::MutexGuard<'_, ()> {
        self.layout_source_admission
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn emit_event<T: serde::Serialize>(&self, event: impl Into<String>, payload: T) {
        let mut event = ServerEvent::new(event, payload);
        crate::resource_authority::redact_managed_background_paths(&mut event.payload);
        if event.event == "diagnostics.stats"
            && let Some(payload) = event.payload.as_object_mut()
        {
            payload.insert(
                "websocketTransport".to_string(),
                serde_json::to_value(self.websocket_transport_metrics.snapshot())
                    .expect("serializable WebSocket transport diagnostics"),
            );
        }
        // Phone remote: chat and highlight reach LAN sockets only as a
        // whitelisted projection, and only while a phone is connected.
        let projected =
            crate::remote_lan::project_event(&self.remote_lan, &event.event, &event.payload);
        let _ = self.events.send(event);
        if let Some((name, payload)) = projected {
            let _ = self.events.send(ServerEvent::new(name, payload));
        }
    }

    /// Spawn process-owned work independently of the caller's Tokio runtime.
    ///
    /// Production constructs `AppState` inside the process runtime. Tests
    /// which exercise detached ownership must do the same; deliberately panic
    /// instead of falling back to a disposable caller runtime when the handle
    /// was not captured.
    pub(crate) fn spawn_process_task<F>(&self, future: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.process_runtime
            .as_ref()
            .expect("AppState process runtime was not captured")
            .spawn(future)
    }

    /// The same for work that may be left out: nothing without a runtime.
    #[cfg(target_os = "linux")]
    pub(crate) fn try_spawn_process_task(
        &self,
        future: impl std::future::Future<Output = ()> + Send + 'static,
    ) {
        if let Some(runtime) = &self.process_runtime {
            runtime.spawn(future);
        }
    }

    /// Drop paths cannot await, but cancellation/error must still reconcile a
    /// terminal recovery incident against the lease's final epoch. A missing
    /// process runtime is possible only in narrow construction tests; Drop
    /// remains non-panicking there and the next health edge still adopts the
    /// published epoch synchronously.
    fn schedule_capture_recovery_explicit_mutation_reconciliation(&self) {
        if self.process_shutdown_requested() {
            return;
        }
        let Some(process_runtime) = self.process_runtime.clone() else {
            return;
        };
        let state = self.clone();
        process_runtime.spawn(async move {
            crate::capture_recovery::note_explicit_camera_configuration_changed(&state).await;
        });
    }

    pub(crate) fn request_process_shutdown(&self) -> bool {
        let first_request = !self.process_shutdown_requested.swap(true, Ordering::AcqRel);
        if first_request {
            self.process_shutdown_requested_notify.notify_waiters();
        }
        first_request
    }

    pub(crate) fn process_shutdown_requested(&self) -> bool {
        self.process_shutdown_requested.load(Ordering::Acquire)
    }

    pub(crate) async fn wait_for_process_shutdown_request(&self) {
        loop {
            let notified = self.process_shutdown_requested_notify.notified();
            tokio::pin!(notified);
            let _ = notified.as_mut().enable();
            if self.process_shutdown_requested() {
                return;
            }
            notified.await;
        }
    }

    pub(crate) fn publish_process_shutdown_preparation(&self, result: Result<(), String>) {
        debug_assert!(
            self.process_shutdown_preparation.borrow().is_none(),
            "process shutdown preparation may be published only once"
        );
        self.process_shutdown_preparation.send_replace(Some(result));
    }

    pub(crate) async fn wait_for_process_shutdown_preparation(&self) -> Result<(), String> {
        let mut receiver = self.process_shutdown_preparation.subscribe();
        loop {
            if let Some(result) = receiver.borrow().clone() {
                return result;
            }
            receiver
                .changed()
                .await
                .expect("AppState owns the process shutdown preparation sender");
        }
    }

    #[cfg(test)]
    pub(crate) fn set_capture_recovery_admission_epoch(&self, epoch: u64) {
        self.lock_capture_recovery_admission_gate()
            .set_admission_epoch(epoch);
    }

    pub(crate) fn capture_recovery_camera_mutation_epoch(&self) -> u64 {
        self.capture_recovery_admission
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .camera_mutation_epoch
    }

    /// Begin while holding the preview-camera mutation authority, then retain
    /// the returned lease across the entire explicit operator/configuration
    /// transaction. Begin and Drop/finish are both epoch boundaries.
    pub(crate) fn begin_capture_recovery_explicit_camera_mutation(
        &self,
    ) -> CaptureRecoveryExplicitCameraMutationLease {
        let mut admission = self
            .capture_recovery_admission
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let lease_id = admission.next_explicit_camera_mutation_lease_id;
        admission.next_explicit_camera_mutation_lease_id = admission
            .next_explicit_camera_mutation_lease_id
            .checked_add(1)
            .expect("capture recovery explicit mutation lease id exhausted");
        assert!(
            admission
                .active_explicit_camera_mutation_leases
                .insert(lease_id),
            "capture recovery explicit mutation lease id reused"
        );
        admission.advance_camera_mutation_epoch_and_revoke_admission();
        drop(admission);
        CaptureRecoveryExplicitCameraMutationLease {
            state: self.clone(),
            lease_id: Some(lease_id),
        }
    }

    pub(crate) fn lock_capture_recovery_admission_gate(&self) -> CaptureRecoveryAdmissionGuard<'_> {
        CaptureRecoveryAdmissionGuard {
            state: self
                .capture_recovery_admission
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        }
    }

    pub(crate) fn invalidate_capture_recovery_admission(&self) {
        self.capture_recovery_admission
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .admission_epoch = 0;
    }

    pub(crate) fn capture_recovery_admission_is_current(&self, epoch: u64) -> bool {
        epoch > 0
            && self
                .capture_recovery_admission
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .admission_epoch
                == epoch
    }

    pub(crate) fn clear_capture_recovery_admission_if(&self, epoch: u64) {
        let mut admission = self
            .capture_recovery_admission
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if admission.admission_epoch == epoch {
            admission.admission_epoch = 0;
        }
    }

    pub fn emit_log(&self, level: impl Into<String>, message: impl Into<String>) {
        let payload = BackendLogEvent {
            level: level.into(),
            message: redact_stream_urls(&message.into()),
            timestamp: Utc::now().to_rfc3339(),
        };
        let level = payload.level.clone();
        let message = payload.message.clone();
        match level.as_str() {
            "error" => tracing::error!("{message}"),
            "warn" => tracing::warn!("{message}"),
            _ => tracing::info!("{message}"),
        }
        self.remember_log(payload.clone());
        self.emit_event("log", payload);
    }

    pub fn recent_logs(&self, limit: usize) -> Vec<BackendLogEvent> {
        self.logs
            .lock()
            .map(|logs| {
                let start = logs.len().saturating_sub(limit);
                logs[start..].to_vec()
            })
            .unwrap_or_default()
    }

    fn remember_log(&self, event: BackendLogEvent) {
        if let Ok(mut logs) = self.logs.lock() {
            logs.push(event);
            let overflow = logs.len().saturating_sub(LOG_HISTORY_LIMIT);
            if overflow > 0 {
                logs.drain(0..overflow);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #3117 review: the check's D3D11 rung shared the Studio's coordinator.
    /// Winding down, its last role release closes that coordinator's
    /// generation while the media thread drains and its encoder shuts down,
    /// so a Record pressed then was refused (and, while the rung still held
    /// its roles, a Record joined its thread beside the rung's Record
    /// encoder). On a coordinator of its own, the Studio's stays idle and the
    /// take starts its own media thread.
    #[test]
    fn a_kept_media_thread_serves_only_the_same_output_and_displays() {
        let opened = MediaThreadDisplay {
            output_index: 1,
            topology: 4,
        };
        assert_eq!(opened.unfit_for(1, 4), None);
        // Another monitor's unplug moved the chosen one to output 0.
        assert!(opened.unfit_for(0, 5).is_some());
        assert!(opened.unfit_for(1, 5).is_some());
    }

    #[test]
    fn a_record_starts_while_the_checks_d3d11_rung_winds_down() {
        use crate::windows_d3d11_device::{
            DxgiAdapterLuid, WindowsD3d11CoordinatorAcquireAction,
            WindowsD3d11CoordinatorReleaseAction, WindowsD3d11MediaRole,
        };
        let adapter = DxgiAdapterLuid::from_u64(0x1234);
        let record = WindowsD3d11MediaRole::Record;

        // Shared, as before: the rung's release leaves the generation closing.
        let mut shared = WindowsD3d11MediaCoordinator::new();
        let (rung_lease, _) = shared.state.acquire(adapter, record).expect("rung");
        assert!(matches!(
            shared.state.release(rung_lease).expect("release"),
            WindowsD3d11CoordinatorReleaseAction::DrainAndJoin { .. }
        ));
        assert!(
            shared.state.acquire(adapter, record).is_err(),
            "the take was refused"
        );

        // Private: the rung winds down on its own coordinator.
        let rung = private_windows_d3d11_media_coordinator();
        {
            let mut rung = rung.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let (rung_lease, _) = rung.state.acquire(adapter, record).expect("rung");
            assert!(matches!(
                rung.state.release(rung_lease).expect("release"),
                WindowsD3d11CoordinatorReleaseAction::DrainAndJoin { .. }
            ));
        }
        let mut studio = WindowsD3d11MediaCoordinator::new();
        let (_take, action) = studio
            .state
            .acquire(adapter, record)
            .expect("the take starts");
        assert!(matches!(
            action,
            WindowsD3d11CoordinatorAcquireAction::StartMediaThread
        ));
        assert!(!Arc::ptr_eq(
            &rung,
            &private_windows_d3d11_media_coordinator()
        ));
    }

    #[tokio::test]
    async fn command_completion_fence_snapshots_pending_work_and_orders_turns() {
        let fence = Arc::new(CommandCompletionFence::default());
        let first = fence.begin();
        let second = fence.begin();
        let snapshot = fence.observe();
        assert_eq!(fence.accepted_sequence(), 2);

        let second_turn = tokio::spawn(async move {
            second.wait_for_turn().await;
            drop(second);
        });
        let snapshot_complete = tokio::spawn(async move { snapshot.wait().await });
        tokio::task::yield_now().await;
        assert!(!second_turn.is_finished());
        assert!(!snapshot_complete.is_finished());

        drop(first);
        second_turn.await.unwrap();
        snapshot_complete.await.unwrap();
    }

    #[test]
    fn websocket_queue_metrics_track_depth_oldest_age_and_lifetime_counters() {
        let now = Instant::now();
        let transport = WebSocketTransportMetrics::default();
        let connection = transport.register_connection();
        let reliable = &connection.reliable_response_queue;

        let oldest = reliable.record_enqueue_at(now - Duration::from_millis(120));
        let newest = reliable.record_enqueue_at(now - Duration::from_millis(25));
        let snapshot = transport.snapshot_at(now);
        assert_eq!(snapshot.reliable_response_queue.current_depth, 2);
        assert_eq!(snapshot.reliable_response_queue.max_depth, 2);
        assert_eq!(snapshot.reliable_response_queue.oldest_age_ms, Some(120));
        assert_eq!(snapshot.reliable_response_queue.evicted_or_dropped_count, 0);

        reliable.record_dequeue(oldest);
        let snapshot = transport.snapshot_at(now);
        assert_eq!(snapshot.reliable_response_queue.current_depth, 1);
        assert_eq!(snapshot.reliable_response_queue.oldest_age_ms, Some(25));

        reliable.record_evicted_or_dropped(newest);
        let snapshot = transport.snapshot_at(now);
        assert_eq!(snapshot.reliable_response_queue.current_depth, 0);
        assert_eq!(snapshot.reliable_response_queue.oldest_age_ms, None);
        assert_eq!(snapshot.reliable_response_queue.evicted_or_dropped_count, 1);
    }

    #[test]
    fn websocket_queue_metrics_expose_exact_remaining_oldest_age_budget() {
        let now = Instant::now();
        let transport = WebSocketTransportMetrics::default();
        let connection = transport.register_connection();
        let reliable = &connection.reliable_response_queue;

        assert_eq!(
            reliable.remaining_until_oldest_age_at(now, Duration::from_secs(5)),
            None
        );
        reliable.record_enqueue_at(now - Duration::from_secs(3));
        assert_eq!(
            reliable.remaining_until_oldest_age_at(now, Duration::from_secs(5)),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            reliable.remaining_until_oldest_age_at(
                now + Duration::from_secs(3),
                Duration::from_secs(5),
            ),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn websocket_transport_metrics_keep_lanes_separate_and_count_coalescing_pressure() {
        let now = Instant::now();
        let transport = WebSocketTransportMetrics::default();
        let connection = transport.register_connection();
        let command = connection
            .incoming_command_queue
            .record_enqueue_at(now - Duration::from_millis(40));
        let telemetry = connection
            .coalesced_telemetry_queue
            .record_enqueue_at(now - Duration::from_millis(70));
        let replacement = connection
            .coalesced_telemetry_queue
            .record_coalesced_replacement(telemetry);
        connection
            .coalesced_telemetry_queue
            .record_evicted_or_dropped(replacement);
        transport.record_slow_pressure_disconnect();

        let snapshot = transport.snapshot_at(now);
        assert_eq!(snapshot.incoming_command_queue.current_depth, 1);
        assert_eq!(snapshot.incoming_command_queue.oldest_age_ms, Some(40));
        assert_eq!(snapshot.coalesced_telemetry_queue.current_depth, 0);
        assert_eq!(snapshot.coalesced_telemetry_queue.max_depth, 1);
        assert_eq!(snapshot.coalesced_telemetry_queue.coalesced_count, 1);
        assert_eq!(
            snapshot.coalesced_telemetry_queue.evicted_or_dropped_count,
            1
        );
        assert_eq!(snapshot.slow_pressure_disconnect_count, 1);

        connection.incoming_command_queue.record_dequeue(command);
        assert_eq!(
            transport
                .snapshot_at(now)
                .incoming_command_queue
                .current_depth,
            0
        );
    }
}

#[cfg(test)]
mod redact_stream_urls_tests {
    use super::redact_stream_urls;

    #[test]
    fn masks_rtmp_paths_but_keeps_hosts() {
        let line = "[fifo @ 0x1] Error opening rtmps://fa72.global-contribute.live-video.net/sk_us-west-2_abc_def: Input/output error";
        assert_eq!(
            redact_stream_urls(line),
            "[fifo @ 0x1] Error opening rtmps://fa72.global-contribute.live-video.net/••••: Input/output error"
        );
        assert_eq!(
            redact_stream_urls(
                "tee rtmps://host:443/app/sk_live_1|rtmp://b.example/live/key2 'rtmps://c.example/app/k3'"
            ),
            "tee rtmps://host:443/app/••••|rtmp://b.example/live/•••• 'rtmps://c.example/app/••••'"
        );
        assert_eq!(
            redact_stream_urls("Error opening rtmp://bob:hunter2@ingest.example:1935/live/k1: x"),
            "Error opening rtmp://••••@ingest.example:1935/live/••••: x"
        );
        // A trailing slash never exposes the key as "the application path".
        assert_eq!(
            redact_stream_urls("rtmp://host/live/key/ x"),
            "rtmp://host/live/•••• x"
        );
        assert_eq!(
            redact_stream_urls("push rtmp://a.rtmp.youtube.com/live2/abcd-efgh done"),
            "push rtmp://a.rtmp.youtube.com/live2/•••• done"
        );
    }

    #[test]
    fn leaves_redacted_and_plain_text_alone() {
        assert_eq!(
            redact_stream_urls("Kick rtmps://host:443/app/<stream-key> ready"),
            "Kick rtmps://host:443/app/<stream-key> ready"
        );
        assert_eq!(redact_stream_urls("no urls here"), "no urls here");
        for (line, kept) in [
            (
                "to RTMP://h/live/k1?sign=a/b x",
                "to rtmp://h/live/••••?•••• x",
            ),
            ("to rtmp://h?k1", "to rtmp://h?••••"),
            ("to rtmp://h#k1", "to rtmp://h?••••"),
            (
                "to rtmp://h/<stream-key>, (rtmp://i/app/k1)",
                "to rtmp://h/<stream-key>, (rtmp://i/app/••••)",
            ),
            ("to rtmp://h/live/k1/more x", "to rtmp://h/live/•••• x"),
            ("to rtmp://h/k1/more: x", "to rtmp://h/••••: x"),
            (
                "to rtmp://h/live/k1?sign=a/••••",
                "to rtmp://h/live/••••?••••",
            ),
            ("to rtmp://h/live/k1/••••", "to rtmp://h/live/••••"),
            (
                "to rtmp://h/live/••••?•••• x",
                "to rtmp://h/live/••••?•••• x",
            ),
            (
                "to srt://h:9000?streamid=k1&passphrase=k2: x",
                "to srt://h:9000?••••: x",
            ),
            ("to srt://h:9000 x", "to srt://h:9000 x"),
        ] {
            assert_eq!(redact_stream_urls(line), kept);
        }
        assert_eq!(redact_stream_urls("rtmps://host.only"), "rtmps://host.only");
    }
}
