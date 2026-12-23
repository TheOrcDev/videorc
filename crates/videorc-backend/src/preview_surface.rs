use crate::compositor::{
    CompositorFrameConsumer, CompositorStartParams,
    resize_preview_compositor_if_run_id_at_revision, start_synthetic_compositor_if_idle,
    stop_compositor_if_run_id,
};
#[cfg(test)]
use crate::compositor::{
    replace_current_compositor_worker_with_non_stopping_for_test,
    resize_preview_compositor_if_run_id, start_synthetic_compositor,
};
use crate::diagnostics::{apply_preview_surface_resize, apply_runtime_diagnostics_snapshot};
use crate::native_preview_host::{
    NativePreviewHostActivation, NativePreviewHostBounds, NativePreviewHostCommand,
    NativePreviewHostCommandKind, NativePreviewHostLifecycle, NativePreviewHostLifecycleUpdate,
};
use crate::protocol::{
    CompositorSceneSourceKind, CompositorSceneSourceStatus, CompositorState, DiagnosticBottleneck,
    MainOwnedPreviewSurfaceBounds, MainOwnedPreviewSurfaceBoundsParams, PreviewClientSurface,
    PreviewSurfaceBacking, PreviewSurfaceBoundsParams, PreviewSurfaceCreateParams,
    PreviewSurfacePresentParams, PreviewSurfaceSource, PreviewSurfaceState, PreviewSurfaceStatus,
    PreviewTransport, Scene, SceneOutputKind, SceneSourceKind,
};
use crate::state::AppState;
#[cfg(target_os = "windows")]
use crate::windows_d3d11_device::DxgiAdapterLuid;
#[cfg(target_os = "windows")]
use crate::windows_d3d11_preview::{WindowsD3d11PresenterStatus, WindowsD3d11PreviewPlacement};
use chrono::Utc;
use std::time::{Duration, Instant};

pub type PreviewSurfaceSlot = std::sync::Arc<tokio::sync::Mutex<PreviewSurfaceRuntime>>;

#[derive(Debug)]
pub struct PreviewSurfaceRuntime {
    pub status: PreviewSurfaceStatus,
    run_id: Option<String>,
    /// Monotonic ownership fence for create/update/destroy work that must
    /// release `preview_surface_lifecycle` before awaiting compositor work.
    lifecycle_revision: u64,
    /// Exact preview compositor runs retired by a superseded create/destroy.
    /// Reconciliation drains these outside the lifecycle mutex before it may
    /// adopt or start a run for the latest desired revision.
    retiring_run_ids: Vec<String>,
    /// Only one exact-run stop may be outstanding. The owned mutex guard is
    /// cancellation-safe: aborting a reconciler cannot leave a sticky boolean
    /// that blocks every future retirement attempt.
    retirement_stop_lane: std::sync::Arc<tokio::sync::Mutex<()>>,
    /// A bounded process-owned retry loop owns unresolved retirement debt.
    /// Foreground reconcilers leave the successor blocked until that loop
    /// either proves the old run absent or escalates.
    retirement_retry_scheduled: bool,
    #[cfg(any(target_os = "windows", test))]
    d3d11_compositor_suspension: Option<PreviewCompositorSuspensionReservation>,
    /// The D3D11 session that draws the Preview now, whatever happens to the
    /// surface meanwhile: a Preview opened, resized or opened again during it
    /// must not start the CPU compositor beside it. Its suspension clears it.
    #[cfg(any(target_os = "windows", test))]
    d3d11_preview_generation: Option<u64>,
    /// A live surface found a capture holding the compositor; one task waits
    /// for the capture to end and reconciles again.
    #[cfg(any(target_os = "windows", test))]
    reconcile_after_capture_scheduled: bool,
    /// Exact presenter identity authorized by the most recent backend
    /// configure attempt. Teardown clears it under the lifecycle lock so a
    /// delayed monitor refresh cannot resurrect a retired presenter status.
    #[cfg(any(target_os = "windows", test))]
    d3d11_presenter_configuration: Option<(u64, u64)>,
    native_host: NativePreviewHostLifecycle,
    pending_native_host_commands: Vec<NativePreviewHostCommand>,
    /// Privileged Electron-main identity for the backend-owned Windows
    /// presenter. It is deliberately separate from `status.bounds`.
    pub(crate) main_owned_bounds: Option<MainOwnedPreviewSurfaceBounds>,
    pub(crate) main_owned_host_bounds: Option<NativePreviewHostBounds>,
    pub(crate) main_owned_generation: Option<u64>,
    /// #3114: what the client draws the Preview on itself, from the latest
    /// `preview.surface.create`. `None`: the Electron proof surface.
    client_surface: Option<PreviewClientSurface>,
    /// Plan 272: when the compositor last held an unchanged picture instead
    /// of publishing one ([`HELD_PRESENT_RATE_SETTLE`]).
    pub(crate) unchanged_picture_held_at: Option<Instant>,
}

/// How long after a held picture the presenter's own rate still counts the
/// quiet: its window is its last 240 presents (`videorc-preview`'s
/// `COMMIT_WINDOW`), 8 s at 30 fps.
const HELD_PRESENT_RATE_SETTLE: Duration = Duration::from_secs(10);

impl PreviewSurfaceRuntime {
    /// Final synchronous fence used while the compositor ownership lock is
    /// held. `try_lock`ing this surface from the resize path makes a bounds
    /// commit and its matching pixel resize strictly ordered without awaiting
    /// compositor work under `preview_surface_lifecycle`.
    pub(crate) fn permits_compositor_resize(
        &self,
        lifecycle_revision: u64,
        run_id: &str,
        width: u32,
        height: u32,
    ) -> bool {
        self.lifecycle_revision == lifecycle_revision
            && self.status.state == PreviewSurfaceState::Live
            && self.status.width == width
            && self.status.height == height
            && self.run_id.as_deref() == Some(run_id)
            && self.retiring_run_ids.is_empty()
            && !preview_compositor_is_suspended(self)
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone)]
struct PreviewCompositorSuspensionReservation {
    media_generation: u64,
    surface_started_at: Option<String>,
    stop_pending_run_id: Option<String>,
}

/// Generation/run-scoped ownership token for a CPU preview compositor paused
/// while the Windows D3D11 presenter owns preview pixels. Dropping the token
/// schedules a best-effort restore, while `restore` provides an awaitable
/// normal-shutdown path.
#[cfg(any(target_os = "windows", test))]
pub(crate) struct PreviewCompositorSuspension {
    state: AppState,
    media_generation: u64,
    /// Whether a CPU run was suspended for this session. Without one (the
    /// Preview was closed, or had no run) there is only the claim to give
    /// back.
    reserved: bool,
    restored: bool,
}

#[cfg(any(target_os = "windows", test))]
impl std::fmt::Debug for PreviewCompositorSuspension {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreviewCompositorSuspension")
            .field("media_generation", &self.media_generation)
            .field("restored", &self.restored)
            .finish()
    }
}

#[cfg(any(target_os = "windows", test))]
impl PreviewCompositorSuspension {
    pub(crate) async fn restore(mut self) {
        restore_suspended_preview_compositor(
            self.state.clone(),
            self.media_generation,
            self.reserved,
        )
        .await;
        self.restored = true;
    }
}

#[cfg(any(target_os = "windows", test))]
impl Drop for PreviewCompositorSuspension {
    fn drop(&mut self) {
        if self.restored {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let state = self.state.clone();
        let media_generation = self.media_generation;
        let reserved = self.reserved;
        runtime.spawn(async move {
            restore_suspended_preview_compositor(state, media_generation, reserved).await;
        });
    }
}

#[cfg(any(target_os = "windows", test))]
pub(crate) async fn suspend_preview_compositor_for_d3d11(
    state: &AppState,
    media_generation: u64,
) -> Option<PreviewCompositorSuspension> {
    if media_generation == 0 {
        return None;
    }
    let suspension = |reserved| PreviewCompositorSuspension {
        state: state.clone(),
        media_generation,
        reserved,
        restored: false,
    };
    let run_id = {
        let _surface_lifecycle = state.preview_surface_lifecycle.lock().await;
        let mut surface = state.preview_surface.lock().await;
        let newest = surface
            .d3d11_compositor_suspension
            .as_ref()
            .map(|reservation| reservation.media_generation)
            .max(surface.d3d11_preview_generation);
        if newest.is_some_and(|newest| media_generation <= newest) {
            return None;
        }
        surface.d3d11_preview_generation = Some(media_generation);
        if surface.status.state != PreviewSurfaceState::Live {
            return Some(suspension(false));
        }
        if let Some(reservation) = surface.d3d11_compositor_suspension.as_mut() {
            reservation.media_generation = media_generation;
            match reservation.stop_pending_run_id.clone() {
                Some(run_id) => run_id,
                None => {
                    return Some(suspension(true));
                }
            }
        } else {
            let Some(run_id) = surface.run_id.clone() else {
                return Some(suspension(false));
            };
            let surface_started_at = surface.status.started_at.clone();
            surface.d3d11_compositor_suspension = Some(PreviewCompositorSuspensionReservation {
                media_generation,
                surface_started_at,
                stop_pending_run_id: Some(run_id.clone()),
            });
            run_id
        }
    };
    let _ = stop_compositor_if_run_id(state, &run_id).await;
    if crate::compositor::compositor_status(state)
        .await
        .run_id
        .as_deref()
        == Some(run_id.as_str())
    {
        let _surface_lifecycle = state.preview_surface_lifecycle.lock().await;
        let mut surface = state.preview_surface.lock().await;
        if surface
            .d3d11_compositor_suspension
            .as_ref()
            .is_some_and(|reservation| {
                reservation.media_generation == media_generation
                    && reservation.stop_pending_run_id.as_deref() == Some(run_id.as_str())
            })
        {
            surface.d3d11_compositor_suspension = None;
        }
        release_d3d11_preview(&mut surface, media_generation);
        return None;
    }
    let _surface_lifecycle = state.preview_surface_lifecycle.lock().await;
    let mut surface = state.preview_surface.lock().await;
    let Some(reservation) = surface.d3d11_compositor_suspension.as_ref() else {
        return Some(suspension(false));
    };
    if reservation.stop_pending_run_id.is_none() {
        if reservation.media_generation != media_generation {
            return None;
        }
        return Some(suspension(
            surface.status.state == PreviewSurfaceState::Live
                && surface.run_id.is_none()
                && reservation.surface_started_at == surface.status.started_at,
        ));
    }
    if surface.status.state != PreviewSurfaceState::Live
        || surface.run_id.as_deref() != Some(run_id.as_str())
        || reservation.surface_started_at != surface.status.started_at
        || reservation.stop_pending_run_id.as_deref() != Some(run_id.as_str())
    {
        let pending_matches = reservation.stop_pending_run_id.as_deref() == Some(run_id.as_str());
        if pending_matches {
            surface.d3d11_compositor_suspension = None;
        }
        drop(surface);
        drop(_surface_lifecycle);
        reconcile_live_preview_compositor(state).await;
        return Some(suspension(false));
    }
    surface.run_id = None;
    let reservation = surface
        .d3d11_compositor_suspension
        .as_mut()
        .expect("the pending D3D11 suspension reservation was just validated");
    reservation.stop_pending_run_id = None;
    if reservation.media_generation != media_generation {
        return None;
    }
    Some(suspension(true))
}

/// The session of `media_generation` no longer draws the Preview. A newer
/// session's claim stays.
#[cfg(any(target_os = "windows", test))]
fn release_d3d11_preview(surface: &mut PreviewSurfaceRuntime, media_generation: u64) {
    if surface.d3d11_preview_generation == Some(media_generation) {
        surface.d3d11_preview_generation = None;
    }
}

/// Drops the reservation of `media_generation`, never a newer session's.
#[cfg(any(target_os = "windows", test))]
fn release_d3d11_reservation(surface: &mut PreviewSurfaceRuntime, media_generation: u64) {
    if surface
        .d3d11_compositor_suspension
        .as_ref()
        .is_some_and(|reservation| reservation.media_generation == media_generation)
    {
        surface.d3d11_compositor_suspension = None;
    }
}

/// Why a suspended CPU preview compositor could not be restored on the exact
/// reservation it was suspended with. Every variant used to be a silent early
/// return; on the Windows tester's box the preview surface was left with no
/// producer after stop (frame age climbing to seconds). Each is now a WARN
/// health event with a stable code, and `restore_suspended_preview_compositor`
/// falls back to starting a compositor whenever the surface is live and has
/// none.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreviewCompositorRestoreSkip {
    /// No reservation exists any more (already restored, or cleared by a
    /// surface lifecycle change).
    NoReservation,
    /// A different (newer) D3D11 generation owns the reservation now.
    GenerationMismatch { reserved: u64 },
    /// The surface changed underneath the reservation (destroyed/recreated,
    /// or it already runs another compositor), so the reservation is stale.
    SurfaceChanged,
    /// Another compositor run was active, so the idle-only start declined.
    CompositorBusy,
    /// The compositor start returned no run id.
    NoRunId,
    /// The surface changed while the compositor was starting; the new run
    /// was stopped again rather than adopted.
    #[cfg_attr(not(test), allow(dead_code))] // only the restore-race tests construct it today
    SurfaceChangedDuringStart,
}

#[cfg(any(target_os = "windows", test))]
impl PreviewCompositorRestoreSkip {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::NoReservation => "preview-compositor-restore-no-reservation",
            Self::GenerationMismatch { .. } => "preview-compositor-restore-generation-mismatch",
            Self::SurfaceChanged => "preview-compositor-restore-surface-changed",
            Self::CompositorBusy => "preview-compositor-restore-compositor-busy",
            Self::NoRunId => "preview-compositor-restore-no-run-id",
            Self::SurfaceChangedDuringStart => {
                "preview-compositor-restore-surface-changed-during-start"
            }
        }
    }

    pub(crate) fn message(self, media_generation: u64) -> String {
        let reason = match self {
            Self::NoReservation => "no suspension reservation exists any more".to_string(),
            Self::GenerationMismatch { reserved } => {
                format!("D3D11 generation {reserved} owns the reservation now")
            }
            Self::SurfaceChanged => {
                "the preview surface changed underneath the reservation".to_string()
            }
            Self::CompositorBusy => "another compositor run is still active".to_string(),
            Self::NoRunId => "the compositor start returned no run id".to_string(),
            Self::SurfaceChangedDuringStart => {
                "the preview surface changed while the compositor was starting".to_string()
            }
        };
        format!(
            "Suspended CPU preview compositor was not restored on its reservation after Windows D3D11 generation {media_generation} ended: {reason}."
        )
    }
}

#[cfg(any(target_os = "windows", test))]
fn report_preview_compositor_restore_skip(
    state: &AppState,
    media_generation: u64,
    skip: PreviewCompositorRestoreSkip,
) {
    let message = skip.message(media_generation);
    state.emit_log("warn", message.clone());
    let _ = crate::recording::emit_health_event(
        state,
        None,
        crate::protocol::HealthLevel::Warn,
        skip.code(),
        &message,
    );
}

#[cfg(any(target_os = "windows", test))]
async fn restore_suspended_preview_compositor(
    state: AppState,
    media_generation: u64,
    reserved: bool,
) {
    if !reserved {
        {
            let mut surface = state.preview_surface.lock().await;
            release_d3d11_preview(&mut surface, media_generation);
            release_d3d11_reservation(&mut surface, media_generation);
        }
        reconcile_live_preview_compositor(&state).await;
        return;
    }
    if let Err(skip) =
        restore_suspended_preview_compositor_on_reservation(&state, media_generation).await
    {
        if matches!(
            skip,
            PreviewCompositorRestoreSkip::GenerationMismatch { .. }
        ) {
            // A handover, not a failure: the newer generation draws the
            // Preview, and its own restore runs when it ends.
            state.emit_log("info", skip.message(media_generation));
            return;
        }
        if capture_owns_compositor(&state) {
            // Nothing failed: the ending take, or the one that follows it,
            // holds the capture. The reconcile runs again when it ends.
            reconcile_live_preview_compositor(&state).await;
            return;
        }
        report_preview_compositor_restore_skip(&state, media_generation, skip);
        // Every skip left may leave the surface with no producer, so start
        // one whenever the surface is live and idle.
        ensure_live_preview_surface_has_compositor(&state, media_generation).await;
    }
}

/// The exact-reservation restore. It takes the reservation in a short surface
/// transaction, starts outside the lifecycle mutex, then generation-fences the
/// install (or stops that exact orphaned run).
#[cfg(any(target_os = "windows", test))]
async fn restore_suspended_preview_compositor_on_reservation(
    state: &AppState,
    media_generation: u64,
) -> Result<(), PreviewCompositorRestoreSkip> {
    restore_suspended_preview_compositor_on_reservation_with_hook(state, media_generation, |_| {})
        .await
}

#[cfg(any(target_os = "windows", test))]
async fn restore_suspended_preview_compositor_on_reservation_with_hook(
    state: &AppState,
    media_generation: u64,
    before_compositor_action: impl FnMut(PreviewCompositorReconcilePoint),
) -> Result<(), PreviewCompositorRestoreSkip> {
    let _reservation = {
        let _surface_lifecycle = state.preview_surface_lifecycle.lock().await;
        let mut surface = state.preview_surface.lock().await;
        release_d3d11_preview(&mut surface, media_generation);
        if let Some(reserved) = surface.d3d11_preview_generation {
            release_d3d11_reservation(&mut surface, media_generation);
            return Err(PreviewCompositorRestoreSkip::GenerationMismatch { reserved });
        }
        let Some(reservation) = surface.d3d11_compositor_suspension.as_ref() else {
            return Err(PreviewCompositorRestoreSkip::NoReservation);
        };
        if reservation.media_generation != media_generation {
            return Err(PreviewCompositorRestoreSkip::GenerationMismatch {
                reserved: reservation.media_generation,
            });
        }
        if surface.status.state != PreviewSurfaceState::Live
            || surface.status.started_at != reservation.surface_started_at
            || surface.run_id.is_some()
            || reservation.stop_pending_run_id.is_some()
        {
            surface.d3d11_compositor_suspension = None;
            return Err(PreviewCompositorRestoreSkip::SurfaceChanged);
        }
        surface
            .d3d11_compositor_suspension
            .take()
            .expect("the exact D3D11 suspension reservation was just validated")
    };
    // Restoration is only a desired-state transition. The shared reconciler
    // owns every external stop/start/adopt action, so a newer bounds/create
    // revision can safely adopt a run which this older D3D generation caused
    // to start. The old restore path must never stop such an adopted run.
    reconcile_live_preview_compositor_with_hook(state, before_compositor_action).await;

    let (surface_state, surface_run_id, suspended_generation) = {
        let surface = state.preview_surface.lock().await;
        (
            surface.status.state.clone(),
            surface.run_id.clone(),
            surface
                .d3d11_compositor_suspension
                .as_ref()
                .map(|reservation| reservation.media_generation)
                .max(surface.d3d11_preview_generation),
        )
    };
    if let Some(reserved) = suspended_generation {
        return Err(PreviewCompositorRestoreSkip::GenerationMismatch { reserved });
    }
    if surface_state != PreviewSurfaceState::Live {
        return Err(PreviewCompositorRestoreSkip::SurfaceChanged);
    }
    let compositor = crate::compositor::compositor_status(state).await;
    if surface_run_id.is_some()
        && surface_run_id == compositor.run_id
        && compositor.state == CompositorState::Live
        && compositor.frame_pipeline.consumer.as_deref() == Some("native-preview")
    {
        Ok(())
    } else if compositor.run_id.is_none() {
        Err(PreviewCompositorRestoreSkip::NoRunId)
    } else {
        Err(PreviewCompositorRestoreSkip::CompositorBusy)
    }
}

/// Fallback after a skipped restore: a live preview surface with no
/// compositor run and no outstanding reservation gets a compositor started
/// from its own status. Start/stop work remains outside the lifecycle mutex.
#[cfg(any(target_os = "windows", test))]
async fn ensure_live_preview_surface_has_compositor(state: &AppState, media_generation: u64) {
    reconcile_live_preview_compositor(state).await;
    let (surface_state, surface_run_id, suspended) = {
        let surface = state.preview_surface.lock().await;
        (
            surface.status.state.clone(),
            surface.run_id.clone(),
            preview_compositor_is_suspended(&surface),
        )
    };
    if suspended {
        // A newer D3D11 session draws the Preview; its own end restores it.
        return;
    }
    let compositor = crate::compositor::compositor_status(state).await;
    let restored = surface_state == PreviewSurfaceState::Live
        && surface_run_id.is_some()
        && surface_run_id == compositor.run_id
        && compositor.state == CompositorState::Live
        && compositor.frame_pipeline.consumer.as_deref() == Some("native-preview");
    if restored {
        state.emit_log(
            "info",
            format!(
                "Started a replacement CPU preview compositor for the live preview surface after Windows D3D11 generation {media_generation} ended."
            ),
        );
    } else {
        state.emit_log(
            "warn",
            format!(
                "Live preview surface has no proven live compositor after Windows D3D11 generation {media_generation} ended."
            ),
        );
    }
}

pub fn initial_preview_surface_state() -> PreviewSurfaceRuntime {
    PreviewSurfaceRuntime {
        status: unavailable_status(Some("Native preview surface is not running.".to_string())),
        run_id: None,
        lifecycle_revision: 0,
        retiring_run_ids: Vec::new(),
        retirement_stop_lane: std::sync::Arc::new(tokio::sync::Mutex::new(())),
        retirement_retry_scheduled: false,
        #[cfg(any(target_os = "windows", test))]
        d3d11_compositor_suspension: None,
        #[cfg(any(target_os = "windows", test))]
        d3d11_preview_generation: None,
        #[cfg(any(target_os = "windows", test))]
        reconcile_after_capture_scheduled: false,
        #[cfg(any(target_os = "windows", test))]
        d3d11_presenter_configuration: None,
        native_host: NativePreviewHostLifecycle::default(),
        pending_native_host_commands: Vec::new(),
        main_owned_bounds: None,
        main_owned_host_bounds: None,
        main_owned_generation: None,
        client_surface: None,
        unchanged_picture_held_at: None,
    }
}

pub async fn apply_main_owned_preview_surface_bounds(
    state: &AppState,
    params: MainOwnedPreviewSurfaceBoundsParams,
) -> Result<PreviewSurfaceStatus, String> {
    // HWND liveness/ownership checks cross into user32 on Windows. Do them
    // before taking the finalization-critical surface lifecycle mutex.
    validate_main_owned_preview_window(&params.bounds)?;
    {
        let _lifecycle = acquire_preview_surface_lifecycle(state)
            .await
            .map_err(|_| PreviewSurfaceBusy::MESSAGE.to_string())?;
        let mut slot = state.preview_surface.lock().await;
        let applied = apply_validated_main_owned_preview_surface_bounds(&mut slot, params)?;
        slot.lifecycle_revision = slot.lifecycle_revision.saturating_add(1);
        drop(slot);
        if matches!(
            applied.state,
            PreviewSurfaceState::Starting | PreviewSurfaceState::Live
        ) && applied.width > 0
            && applied.height > 0
        {
            state
                .preview_cpu_ring
                .set_target_size(applied.width, applied.height);
        }
    }

    reconcile_live_preview_compositor(state).await;
    let status = emit_current_preview_surface_status(state).await;
    Ok(status)
}

fn apply_validated_main_owned_preview_surface_bounds(
    slot: &mut PreviewSurfaceRuntime,
    params: MainOwnedPreviewSurfaceBoundsParams,
) -> Result<PreviewSurfaceStatus, String> {
    if !matches!(
        slot.status.state,
        PreviewSurfaceState::Starting | PreviewSurfaceState::Live
    ) {
        return Err("preview presenter bounds require an active preview surface".to_string());
    }
    if let Some(active_generation) = slot.main_owned_generation {
        if params.generation < active_generation {
            return Err(format!(
                "stale preview generation {} cannot replace active generation {active_generation}",
                params.generation
            ));
        }
        if params.generation > active_generation {
            slot.main_owned_bounds = None;
            slot.main_owned_host_bounds = None;
            #[cfg(any(target_os = "windows", test))]
            {
                slot.d3d11_presenter_configuration = None;
                if let Some(presenter) = slot.status.windows_d3d11_presenter.as_mut() {
                    let reason = "windows-d3d11-preview-generation-superseded";
                    presenter.source_live = false;
                    presenter.first_present_succeeded = false;
                    presenter.fallback_reason = Some(reason.to_string());
                    let client = slot.client_surface;
                    (slot.status.transport, slot.status.backing) = client_drawn_identity(client);
                    slot.status.frame_polling_suppressed = false;
                    slot.status.source_pixels_present = false;
                    slot.status.message = Some(format!(
                        "Windows native preview presenter stopped; {} fallback is active: {reason}.",
                        client_drawn_name(client)
                    ));
                }
            }
        }
    }

    let safe_bounds = params.bounds.bounds.clone();
    let host_bounds = NativePreviewHostBounds::from_main_owned(&params.bounds, params.generation);
    slot.main_owned_generation = Some(params.generation);
    slot.main_owned_bounds = Some(params.bounds);
    slot.main_owned_host_bounds = Some(host_bounds);
    slot.status.width = surface_render_dimension(safe_bounds.width, safe_bounds.scale_factor);
    slot.status.height = surface_render_dimension(safe_bounds.height, safe_bounds.scale_factor);
    slot.status.bounds = Some(safe_bounds);
    slot.status.updated_at = Utc::now().to_rfc3339();
    Ok(slot.status.clone())
}

#[cfg(not(target_os = "windows"))]
fn validate_main_owned_preview_window(
    bounds: &MainOwnedPreviewSurfaceBounds,
) -> Result<(), String> {
    if bounds.order_above_window_handle.is_some() {
        return Err("a Windows HWND is not accepted on this platform".to_string());
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn validate_main_owned_preview_window(
    bounds: &MainOwnedPreviewSurfaceBounds,
) -> Result<(), String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

    let handle = bounds
        .order_above_window_handle
        .as_ref()
        .ok_or_else(|| "the Windows preview presenter requires a main-owned HWND".to_string())?;
    let pointer = usize::try_from(handle.as_u64())
        .map_err(|_| "the preview HWND does not fit this process pointer width".to_string())?;
    let hwnd = HWND(pointer as *mut core::ffi::c_void);
    // SAFETY: these calls only inspect the opaque HWND. `IsWindow` is checked
    // before ownership is queried, and the handle is never dereferenced.
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return Err("the main-owned preview HWND is no longer a live window".to_string());
    }
    let expected_pid = std::env::var("VIDEORC_SUPERVISOR_PID")
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|pid| *pid != 0)
        .ok_or_else(|| "the authenticated Electron supervisor PID is unavailable".to_string())?;
    let mut owner_pid = 0_u32;
    // SAFETY: `owner_pid` is a live writable u32 for the duration of the call.
    let thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner_pid)) };
    if thread_id == 0 || owner_pid != expected_pid {
        return Err(format!(
            "the preview HWND belongs to process {owner_pid}, expected Electron supervisor {expected_pid}"
        ));
    }
    Ok(())
}

/// How long a surface RPC may wait for the lifecycle mutex before answering
/// `surface-busy`. 2026-08-27 live incident: a healing destroy/create cycle
/// held the lifecycle lock while an `update_bounds` sat inside the ordered
/// dispatcher's single stateful-mutation slot for 30+ seconds — silently
/// barriering every later command until the lane filled. A bounded wait turns
/// that into a fast, retryable error the renderer's latest-wins bounds loop
/// absorbs without user-visible noise.
const PREVIEW_SURFACE_LIFECYCLE_ACQUIRE_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(3);

/// The lifecycle mutex could not be acquired inside the budget: another
/// surface lifecycle operation (create/destroy/heal) is still running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewSurfaceBusy;

impl PreviewSurfaceBusy {
    pub const CODE: &'static str = "surface-busy";
    pub const MESSAGE: &'static str =
        "The preview surface is busy with another lifecycle operation; retry shortly.";
}

async fn acquire_preview_surface_lifecycle(
    state: &AppState,
) -> Result<tokio::sync::OwnedMutexGuard<()>, PreviewSurfaceBusy> {
    tokio::time::timeout(
        PREVIEW_SURFACE_LIFECYCLE_ACQUIRE_TIMEOUT,
        state.preview_surface_lifecycle.clone().lock_owned(),
    )
    .await
    .map_err(|_| PreviewSurfaceBusy)
}

pub async fn create_preview_surface(
    state: AppState,
    params: PreviewSurfaceCreateParams,
) -> Result<PreviewSurfaceStatus, PreviewSurfaceBusy> {
    create_preview_surface_with_reconcile_hook(state, params, |_| {}).await
}

async fn create_preview_surface_with_reconcile_hook(
    state: AppState,
    params: PreviewSurfaceCreateParams,
    before_compositor_action: impl FnMut(PreviewCompositorReconcilePoint),
) -> Result<PreviewSurfaceStatus, PreviewSurfaceBusy> {
    let target_fps = params.target_fps.clamp(30, 120);
    let capture_active = capture_owns_compositor(&state);
    let bounds = params.bounds;
    let source = params.source;
    let client_surface = accepted_client_surface(params.client_surface);
    let reused = {
        let _lifecycle = acquire_preview_surface_lifecycle(&state).await?;
        let mut slot = state.preview_surface.lock().await;
        slot.lifecycle_revision = slot.lifecycle_revision.saturating_add(1);
        let previous_client_surface = std::mem::replace(&mut slot.client_surface, client_surface);
        let reused = slot.status.state == PreviewSurfaceState::Live
            && (capture_active || slot.status.target_fps == target_fps);
        let next = if reused {
            let mut next = slot.status.clone();
            next.source = source;
            next.target_fps = target_fps;
            next.width = surface_render_dimension(bounds.width, bounds.scale_factor);
            next.height = surface_render_dimension(bounds.height, bounds.scale_factor);
            next.bounds = Some(bounds.clone());
            next.updated_at = Utc::now().to_rfc3339();
            let host_update = slot.native_host.update_bounds(&bounds);
            apply_native_host_update(
                &mut next,
                &mut slot.pending_native_host_commands,
                host_update,
            );
            next.pending_host_command_count = pending_host_command_count(&slot);
            refresh_client_drawn_identity(
                &mut next,
                previous_client_surface,
                client_surface,
                capture_active,
            );
            if capture_active {
                // Recording startup replaces any preview-owned compositor.
                // Never let later surface teardown target that stale run id.
                slot.run_id = None;
            }
            next
        } else {
            let had_surface = slot.run_id.is_some()
                || matches!(
                    slot.status.state,
                    PreviewSurfaceState::Starting | PreviewSurfaceState::Live
                );
            let host_destroy = slot.native_host.destroy();
            if had_surface && let Some(command) = host_destroy.command {
                push_host_command(&mut slot.pending_native_host_commands, command);
            }
            if let Some(run_id) = slot.run_id.take() {
                queue_retiring_preview_run(&mut slot, run_id);
            }
            slot.unchanged_picture_held_at = None;
            #[cfg(any(target_os = "windows", test))]
            {
                slot.d3d11_compositor_suspension = None;
                slot.d3d11_presenter_configuration = None;
            }

            let now = Utc::now().to_rfc3339();
            let message = proof_surface_running_message(
                &source,
                capture_active,
                cfg!(target_os = "linux"),
                client_surface,
            );
            let (transport, backing) = client_drawn_identity(client_surface);
            let mut next = PreviewSurfaceStatus {
                state: PreviewSurfaceState::Live,
                source,
                transport,
                backing,
                target_fps,
                width: surface_render_dimension(bounds.width, bounds.scale_factor),
                height: surface_render_dimension(bounds.height, bounds.scale_factor),
                frames_rendered: 0,
                presented_frame_id: None,
                compositor_frame_lag: None,
                dropped_frames: 0,
                input_to_present_latency_ms: None,
                input_to_present_latency_p50_ms: None,
                input_to_present_latency_p95_ms: None,
                input_to_present_latency_p99_ms: None,
                present_fps: None,
                interval_p95_ms: None,
                interval_p99_ms: None,
                native_preview_main_scene_mismatch_count: None,
                native_preview_main_scene_mismatch_age_ms: None,
                native_preview_main_last_skipped_scene_revision: None,
                native_preview_main_last_skipped_frame_scene_revision: None,
                native_preview_iosurface_import_live_count: None,
                native_preview_iosurface_import_peak_count: None,
                native_preview_iosurface_import_ceiling: None,
                frame_polling_suppressed: false,
                source_pixels_present: false,
                pending_host_command_count: 0,
                bounds: Some(bounds.clone()),
                windows_d3d11_presenter: None,
                started_at: Some(now.clone()),
                updated_at: now,
                message: Some(message),
            };
            let host_update = slot.native_host.create(&bounds);
            apply_native_host_update(
                &mut next,
                &mut slot.pending_native_host_commands,
                host_update,
            );
            next.pending_host_command_count = pending_host_command_count(&slot);
            next
        };
        let (width, height) = (next.width, next.height);
        slot.status = next;
        drop(slot);
        // Keep the target update ordered with the surface lifecycle changes.
        if width > 0 && height > 0 {
            state.preview_cpu_ring.set_target_size(width, height);
        }
        reused
    };

    if reused {
        register_preview_surface_resize(&state).await;
    }
    reconcile_live_preview_compositor_with_hook(&state, before_compositor_action).await;
    let response = emit_current_preview_surface_status(&state).await;
    Ok(response)
}

pub async fn update_preview_surface_bounds(
    state: &AppState,
    params: PreviewSurfaceBoundsParams,
) -> Result<PreviewSurfaceStatus, PreviewSurfaceBusy> {
    update_preview_surface_bounds_with_reconcile_hook(state, params, |_| {}).await
}

async fn update_preview_surface_bounds_with_reconcile_hook(
    state: &AppState,
    params: PreviewSurfaceBoundsParams,
    before_compositor_action: impl FnMut(PreviewCompositorReconcilePoint),
) -> Result<PreviewSurfaceStatus, PreviewSurfaceBusy> {
    {
        let _lifecycle = acquire_preview_surface_lifecycle(state).await?;
        let mut slot = state.preview_surface.lock().await;
        slot.lifecycle_revision = slot.lifecycle_revision.saturating_add(1);
        let mut next = slot.status.clone();
        next.width = surface_render_dimension(params.bounds.width, params.bounds.scale_factor);
        next.height = surface_render_dimension(params.bounds.height, params.bounds.scale_factor);
        next.bounds = Some(params.bounds.clone());
        next.updated_at = Utc::now().to_rfc3339();
        if next.state == PreviewSurfaceState::Unavailable
            || next.state == PreviewSurfaceState::Stopped
        {
            next.message =
                Some("Native preview surface bounds saved; surface is not live.".to_string());
        } else {
            let host_update = slot.native_host.update_bounds(&params.bounds);
            apply_native_host_update(
                &mut next,
                &mut slot.pending_native_host_commands,
                host_update,
            );
        }
        next.pending_host_command_count = pending_host_command_count(&slot);
        let (width, height) = (next.width, next.height);
        let active = matches!(
            next.state,
            PreviewSurfaceState::Starting | PreviewSurfaceState::Live
        );
        slot.status = next;
        drop(slot);
        if active && width > 0 && height > 0 {
            state.preview_cpu_ring.set_target_size(width, height);
        }
    }

    register_preview_surface_resize(state).await;
    reconcile_live_preview_compositor_with_hook(state, before_compositor_action).await;
    let response = emit_current_preview_surface_status(state).await;
    Ok(response)
}

pub async fn destroy_preview_surface(
    state: &AppState,
) -> Result<PreviewSurfaceStatus, PreviewSurfaceBusy> {
    destroy_preview_surface_with_reconcile_hook(state, |_| {}).await
}

async fn destroy_preview_surface_with_reconcile_hook(
    state: &AppState,
    mut before_compositor_action: impl FnMut(PreviewCompositorReconcilePoint),
) -> Result<PreviewSurfaceStatus, PreviewSurfaceBusy> {
    let lifecycle_revision = {
        let _lifecycle = acquire_preview_surface_lifecycle(state).await?;
        let mut slot = state.preview_surface.lock().await;
        slot.lifecycle_revision = slot.lifecycle_revision.saturating_add(1);
        let lifecycle_revision = slot.lifecycle_revision;
        let had_surface = slot.run_id.is_some()
            || matches!(
                slot.status.state,
                PreviewSurfaceState::Starting | PreviewSurfaceState::Live
            );
        let host_update = slot.native_host.destroy();
        if had_surface && let Some(command) = host_update.command {
            push_host_command(&mut slot.pending_native_host_commands, command);
        }
        #[cfg(any(target_os = "windows", test))]
        {
            slot.d3d11_compositor_suspension = None;
            slot.d3d11_presenter_configuration = None;
        }
        if let Some(run_id) = slot.run_id.take() {
            queue_retiring_preview_run(&mut slot, run_id);
        }
        let mut next = slot.status.clone();
        next.state = PreviewSurfaceState::Stopped;
        next.transport = PreviewTransport::Unavailable;
        next.backing = PreviewSurfaceBacking::None;
        next.frames_rendered = 0;
        next.presented_frame_id = None;
        next.compositor_frame_lag = None;
        next.dropped_frames = 0;
        next.input_to_present_latency_ms = None;
        next.input_to_present_latency_p50_ms = None;
        next.input_to_present_latency_p95_ms = None;
        next.input_to_present_latency_p99_ms = None;
        next.present_fps = None;
        next.interval_p95_ms = None;
        next.interval_p99_ms = None;
        if next.native_preview_iosurface_import_live_count.is_some()
            || next.native_preview_iosurface_import_peak_count.is_some()
            || next.native_preview_iosurface_import_ceiling.is_some()
        {
            next.native_preview_iosurface_import_live_count = Some(0);
        }
        next.frame_polling_suppressed = false;
        next.source_pixels_present = false;
        next.pending_host_command_count = pending_host_command_count(&slot);
        next.started_at = None;
        next.updated_at = Utc::now().to_rfc3339();
        next.message = Some("Native preview surface stopped.".to_string());
        slot.main_owned_bounds = None;
        slot.main_owned_host_bounds = None;
        slot.unchanged_picture_held_at = None;
        slot.status = next;
        drop(slot);
        state.preview_cpu_ring.clear_target_size();
        lifecycle_revision
    };

    reconcile_live_preview_compositor_with_hook(state, &mut before_compositor_action).await;
    before_compositor_action(PreviewCompositorReconcilePoint::BeforeDestroyDiagnostics {
        lifecycle_revision,
    });
    let diagnostic_stats = {
        // Keep the lifecycle fence through the diagnostics publication. A
        // newer create/update therefore either happens before this exact
        // revision check (and suppresses the stale reset) or after the reset
        // and publishes newer Live diagnostics in order.
        let _lifecycle = state.preview_surface_lifecycle.lock().await;
        let current_status = {
            let slot = state.preview_surface.lock().await;
            if slot.lifecycle_revision != lifecycle_revision
                || slot.status.state != PreviewSurfaceState::Stopped
            {
                None
            } else {
                Some(slot.status.clone())
            }
        };
        if let Some(current_status) = current_status {
            let mut diagnostics = state.diagnostics.lock().await;
            let mut next = diagnostics.clone();
            next.preview_transport = PreviewTransport::Unavailable;
            next.preview_target_fps = None;
            next.preview_frame_age_ms = None;
            next.preview_surface_backing = PreviewSurfaceBacking::None;
            next.preview_frame_polling_suppressed = false;
            next.preview_source_pixels_present = false;
            next.preview_present_fps = None;
            next.preview_input_to_present_latency_ms = None;
            next.preview_input_to_present_latency_p50_ms = None;
            next.preview_input_to_present_latency_p95_ms = None;
            next.preview_input_to_present_latency_p99_ms = None;
            next.preview_compositor_frame_lag = None;
            next.preview_render_frame_time_p50_ms = None;
            next.preview_render_frame_time_p95_ms = None;
            next.preview_render_frame_time_p99_ms = None;
            next.native_preview_iosurface_import_live_count =
                current_status.native_preview_iosurface_import_live_count;
            next.native_preview_iosurface_import_peak_count =
                current_status.native_preview_iosurface_import_peak_count;
            next.native_preview_iosurface_import_ceiling =
                current_status.native_preview_iosurface_import_ceiling;
            next.preview_repeated_frames = 0;
            next.preview_late_fps = 0.0;
            next.preview_latency_ms = None;
            next.preview_dropped_frames = 0;
            // The retired compositor may never publish another sample. Clear
            // its last Preview warning with the metrics, but keep unrelated
            // capture, recording and audio warnings intact.
            if next.bottleneck == DiagnosticBottleneck::Preview {
                next.bottleneck = DiagnosticBottleneck::None;
            }
            next.updated_at = Utc::now().to_rfc3339();
            *diagnostics = next.clone();
            state.emit_event(
                "diagnostics.stats",
                apply_runtime_diagnostics_snapshot(next.clone(), state.ffmpeg_work.snapshot()),
            );
            Some(next)
        } else {
            None
        }
    };
    if diagnostic_stats.is_none() {
        return Ok(emit_current_preview_surface_status(state).await);
    }
    Ok(emit_current_preview_surface_status(state).await)
}

pub async fn preview_surface_status(state: &AppState) -> PreviewSurfaceStatus {
    state.preview_surface.lock().await.status.clone()
}

pub async fn take_native_preview_host_commands(state: &AppState) -> Vec<NativePreviewHostCommand> {
    let mut slot = state.preview_surface.lock().await;
    let commands = std::mem::take(&mut slot.pending_native_host_commands);
    slot.status.pending_host_command_count = pending_host_command_count(&slot);
    commands
}

pub async fn update_preview_surface_present(
    state: &AppState,
    params: PreviewSurfacePresentParams,
) -> PreviewSurfaceStatus {
    let (status, new_drops) = {
        let mut slot = state.preview_surface.lock().await;
        if is_stale_present_update(&slot.status, &params) {
            return slot.status.clone();
        }
        // A stopped (or never created) surface has no presenter left to report
        // on. Main's 250 ms present report can still be in flight when the
        // backend destroys the surface: the capture-decay soak destroys
        // backend-first and drains main's destroy afterwards, and the
        // renderer's teardown sends the two requests over different sockets.
        // Applying that report would put the pre-destroy presenter state back
        // over the reset, so the stopped status would claim a live
        // CAMetalLayer presenter and retained IOSurface imports after teardown.
        if matches!(
            slot.status.state,
            PreviewSurfaceState::Stopped | PreviewSurfaceState::Unavailable
        ) {
            return slot.status.clone();
        }
        let mut next = slot.status.clone();
        let native_claim_allowed = native_present_claim_allowed(&slot.status, &params);
        let blocked_native_claim = present_update_claims_native(&params) && !native_claim_allowed;
        if let Some(transport) = params.transport
            && (transport != PreviewTransport::NativeSurface || native_claim_allowed)
        {
            next.transport = transport;
        }
        if let Some(backing) = params.backing
            && (backing != PreviewSurfaceBacking::CaMetalLayer || native_claim_allowed)
        {
            next.backing = backing;
        }
        if let Some(frame_id) = params.presented_frame_id {
            next.presented_frame_id = Some(frame_id);
            next.frames_rendered = next.frames_rendered.max(frame_id);
        }
        if blocked_native_claim {
            next.message = Some(
                "Native preview surface is waiting for its first presented compositor frame."
                    .to_string(),
            );
        }
        next.compositor_frame_lag = params.compositor_frame_lag;
        next.dropped_frames = next.dropped_frames.max(params.dropped_frames);
        let new_drops = next
            .dropped_frames
            .saturating_sub(slot.status.dropped_frames);
        next.input_to_present_latency_ms = params.input_to_present_latency_ms;
        next.input_to_present_latency_p50_ms = params.input_to_present_latency_p50_ms;
        next.input_to_present_latency_p95_ms = params.input_to_present_latency_p95_ms;
        next.input_to_present_latency_p99_ms = params.input_to_present_latency_p99_ms;
        next.present_fps = params.present_fps;
        next.interval_p95_ms = params.interval_p95_ms;
        next.interval_p99_ms = params.interval_p99_ms;
        next.native_preview_main_scene_mismatch_count =
            params.native_preview_main_scene_mismatch_count;
        next.native_preview_main_scene_mismatch_age_ms =
            params.native_preview_main_scene_mismatch_age_ms;
        next.native_preview_main_last_skipped_scene_revision =
            params.native_preview_main_last_skipped_scene_revision;
        next.native_preview_main_last_skipped_frame_scene_revision =
            params.native_preview_main_last_skipped_frame_scene_revision;
        next.native_preview_iosurface_import_live_count =
            params.native_preview_iosurface_import_live_count;
        next.native_preview_iosurface_import_peak_count =
            params.native_preview_iosurface_import_peak_count;
        next.native_preview_iosurface_import_ceiling =
            params.native_preview_iosurface_import_ceiling;
        if params.message.is_some() {
            next.message = params.message;
        }
        next.frame_polling_suppressed = params.frame_polling_suppressed;
        next.source_pixels_present = params.source_pixels_present;
        next.updated_at = Utc::now().to_rfc3339();
        slot.status = next.clone();
        (next, new_drops)
    };

    emit_preview_surface_present_diagnostics(state, &status, new_drops).await;
    state.emit_event("preview.surface.status", status.clone());
    status
}

#[allow(dead_code)]
pub async fn activate_native_preview_host(
    state: &AppState,
    activation: NativePreviewHostActivation,
) -> PreviewSurfaceStatus {
    let status = {
        let mut slot = state.preview_surface.lock().await;
        let mut next = slot.status.clone();
        if next.state != PreviewSurfaceState::Live {
            return next;
        }
        apply_native_host_activation(&mut next, activation);
        next.updated_at = Utc::now().to_rfc3339();
        slot.status = next.clone();
        next
    };

    emit_preview_surface_present_diagnostics(state, &status, 0).await;
    state.emit_event("preview.surface.status", status.clone());
    status
}

/// Mirrors every backend presenter transition into renderer-safe preview
/// status. Canonical D3D identifiers are claimed only after the presenter
/// contract proves a live source and first successful present.
#[cfg(target_os = "windows")]
pub async fn begin_windows_d3d11_presenter_configuration(
    state: &AppState,
    media_generation: u64,
    preview_generation: u64,
) -> Result<(), String> {
    let _surface_lifecycle = state.preview_surface_lifecycle.lock().await;
    let mut slot = state.preview_surface.lock().await;
    validate_windows_d3d11_presenter_update_identity(
        media_generation,
        Some(preview_generation),
        slot.main_owned_generation,
    )?;
    if slot.status.state != PreviewSurfaceState::Live {
        return Err("Windows D3D11 presenter configuration requires a live preview surface".into());
    }
    slot.d3d11_presenter_configuration = Some((media_generation, preview_generation));
    Ok(())
}

#[cfg(target_os = "windows")]
pub async fn cancel_windows_d3d11_presenter_configuration(
    state: &AppState,
    media_generation: u64,
    preview_generation: u64,
) {
    let _surface_lifecycle = state.preview_surface_lifecycle.lock().await;
    let mut slot = state.preview_surface.lock().await;
    if slot.d3d11_presenter_configuration == Some((media_generation, preview_generation)) {
        slot.d3d11_presenter_configuration = None;
    }
}

#[cfg(any(target_os = "windows", test))]
fn validate_windows_d3d11_presenter_update_identity(
    media_generation: u64,
    preview_generation: Option<u64>,
    main_owned_generation: Option<u64>,
) -> Result<(u64, u64), String> {
    let preview_generation = preview_generation
        .filter(|generation| *generation != 0)
        .ok_or_else(|| {
            "Windows D3D11 presenter update requires a nonzero preview generation".to_string()
        })?;
    if media_generation == 0 {
        return Err("Windows D3D11 presenter update requires a nonzero media generation".into());
    }
    if main_owned_generation != Some(preview_generation) {
        return Err(format!(
            "stale Windows D3D11 presenter update for preview generation {preview_generation}; current main-owned generation is {main_owned_generation:?}"
        ));
    }
    Ok((media_generation, preview_generation))
}

#[cfg(any(target_os = "windows", test))]
fn validate_windows_d3d11_presenter_configuration_authority(
    identity: (u64, u64),
    configured_identity: Option<(u64, u64)>,
) -> Result<(), String> {
    if configured_identity != Some(identity) {
        return Err(format!(
            "Windows D3D11 presenter update {identity:?} has no current configuration authority"
        ));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub async fn update_windows_d3d11_presenter_status(
    state: &AppState,
    presenter: WindowsD3d11PresenterStatus,
) -> Result<PreviewSurfaceStatus, String> {
    let surface_lifecycle = state.preview_surface_lifecycle.lock().await;
    let status = {
        let mut slot = state.preview_surface.lock().await;
        let identity = validate_windows_d3d11_presenter_update_identity(
            presenter.diagnostics.media_generation,
            presenter.diagnostics.preview_generation,
            slot.main_owned_generation,
        )?;
        validate_windows_d3d11_presenter_configuration_authority(
            identity,
            slot.d3d11_presenter_configuration,
        )?;
        let mut next = slot.status.clone();
        next.windows_d3d11_presenter = Some(presenter.diagnostics.clone());
        if presenter.canonical_claim_ready {
            let presented_frame_id = presenter
                .diagnostics
                .last_presented_sequence
                .unwrap_or(presenter.diagnostics.successful_presents);
            next.transport = PreviewTransport::D3d11SharedTexture;
            next.backing = PreviewSurfaceBacking::DirectcompositionSwapChain;
            next.presented_frame_id = Some(presented_frame_id);
            next.frames_rendered = next.frames_rendered.max(presented_frame_id);
            next.frame_polling_suppressed = true;
            next.source_pixels_present = true;
            // The slot's cadence and latency were last written by the proof
            // surface's present reports; the canonical status owns its own.
            let timing = presenter.timing;
            next.present_fps = timing.present_fps;
            next.interval_p95_ms = timing.interval_p95_ms;
            next.interval_p99_ms = timing.interval_p99_ms;
            next.input_to_present_latency_ms = timing.latency_ms;
            next.input_to_present_latency_p50_ms = timing.latency_p50_ms;
            next.input_to_present_latency_p95_ms = timing.latency_p95_ms;
            next.input_to_present_latency_p99_ms = timing.latency_p99_ms;
            next.message =
                Some("Backend D3D11 DirectComposition preview is presenting.".to_string());
        } else {
            (next.transport, next.backing) = client_drawn_identity(slot.client_surface);
            next.frame_polling_suppressed = false;
            next.source_pixels_present = false;
            next.message = Some(format!(
                "Windows native preview is using the {} fallback: {}.",
                client_drawn_name(slot.client_surface),
                presenter
                    .diagnostics
                    .fallback_reason
                    .as_deref()
                    .unwrap_or("waiting-first-present")
            ));
        }
        next.updated_at = Utc::now().to_rfc3339();
        slot.status = next.clone();
        next
    };
    drop(surface_lifecycle);
    emit_preview_surface_present_diagnostics(state, &status, 0).await;
    state.emit_event("preview.surface.status", status.clone());
    Ok(status)
}

#[cfg(target_os = "windows")]
pub async fn trusted_windows_d3d11_preview_placement(
    state: &AppState,
    media_generation: u64,
    adapter_luid: DxgiAdapterLuid,
) -> Result<WindowsD3d11PreviewPlacement, String> {
    let trusted_bounds = state
        .preview_surface
        .lock()
        .await
        .main_owned_host_bounds
        .clone()
        .ok_or_else(|| {
            "Electron main has not supplied trusted Windows preview bounds".to_string()
        })?;
    WindowsD3d11PreviewPlacement::from_trusted_host_bounds(
        media_generation,
        adapter_luid,
        &trusted_bounds,
    )
}

#[cfg(any(target_os = "windows", test))]
fn validate_windows_d3d11_presenter_teardown_identity(
    media_generation: u64,
    preview_generation: u64,
    main_owned_generation: Option<u64>,
    presenter: Option<&crate::protocol::WindowsD3d11PresenterDiagnostics>,
) -> Result<(), String> {
    if media_generation == 0 || preview_generation == 0 {
        return Err(
            "Windows D3D11 presenter teardown requires nonzero media and preview generations"
                .to_string(),
        );
    }
    if main_owned_generation != Some(preview_generation) {
        return Err(format!(
            "stale Windows D3D11 presenter teardown for preview generation {preview_generation}; current main-owned generation is {main_owned_generation:?}"
        ));
    }
    let presenter = presenter.ok_or_else(|| {
        "Windows D3D11 presenter teardown requires an existing presenter identity".to_string()
    })?;
    if presenter.media_generation != media_generation
        || presenter.preview_generation != Some(preview_generation)
    {
        return Err(format!(
            "stale Windows D3D11 presenter teardown for media/preview generation {media_generation}/{preview_generation}; current presenter identity is {}/{:?}",
            presenter.media_generation, presenter.preview_generation
        ));
    }
    Ok(())
}

#[cfg(any(target_os = "windows", test))]
pub async fn teardown_windows_d3d11_presenter_status(
    state: &AppState,
    media_generation: u64,
    preview_generation: u64,
    fallback_reason: impl Into<String>,
) -> Result<PreviewSurfaceStatus, String> {
    let fallback_reason = fallback_reason.into();
    let surface_lifecycle = state.preview_surface_lifecycle.lock().await;
    let status = {
        let mut slot = state.preview_surface.lock().await;
        if !matches!(
            slot.status.state,
            PreviewSurfaceState::Starting | PreviewSurfaceState::Live
        ) {
            return Err(format!(
                "Windows D3D11 presenter teardown requires an active preview surface, found {:?}",
                slot.status.state
            ));
        }
        validate_windows_d3d11_presenter_teardown_identity(
            media_generation,
            preview_generation,
            slot.main_owned_generation,
            slot.status.windows_d3d11_presenter.as_ref(),
        )?;
        slot.d3d11_presenter_configuration = None;
        let mut next = slot.status.clone();
        let diagnostics = next
            .windows_d3d11_presenter
            .as_mut()
            .expect("the exact presenter identity was just validated");
        diagnostics.source_live = false;
        diagnostics.first_present_succeeded = false;
        diagnostics.fallback_reason = Some(fallback_reason.clone());
        (next.transport, next.backing) = client_drawn_identity(slot.client_surface);
        next.frame_polling_suppressed = false;
        next.source_pixels_present = false;
        next.message = Some(format!(
            "Windows native preview presenter stopped; {} fallback is active: {fallback_reason}.",
            client_drawn_name(slot.client_surface)
        ));
        next.updated_at = Utc::now().to_rfc3339();
        slot.status = next.clone();
        next
    };
    drop(surface_lifecycle);
    emit_preview_surface_present_diagnostics(state, &status, 0).await;
    state.emit_event("preview.surface.status", status.clone());
    Ok(status)
}

fn is_stale_present_update(
    current: &PreviewSurfaceStatus,
    params: &PreviewSurfacePresentParams,
) -> bool {
    matches!(
        (current.presented_frame_id, params.presented_frame_id),
        (Some(current_frame), Some(next_frame)) if next_frame < current_frame
    )
}

fn present_update_claims_native(params: &PreviewSurfacePresentParams) -> bool {
    matches!(params.transport, Some(PreviewTransport::NativeSurface))
        || matches!(params.backing, Some(PreviewSurfaceBacking::CaMetalLayer))
}

fn native_present_claim_allowed(
    current: &PreviewSurfaceStatus,
    params: &PreviewSurfacePresentParams,
) -> bool {
    params.presented_frame_id.is_some()
        || (current.transport == PreviewTransport::NativeSurface
            && current.backing == PreviewSurfaceBacking::CaMetalLayer
            && current.presented_frame_id.is_some())
}

pub async fn register_preview_surface_resize(state: &AppState) {
    let resize_count = {
        let mut metrics = state.preview_metrics.lock().await;
        metrics.surface_resize_count = metrics.surface_resize_count.saturating_add(1);
        metrics.surface_resize_count
    };
    let diagnostic_stats = {
        let mut diagnostics = state.diagnostics.lock().await;
        let next = apply_preview_surface_resize(diagnostics.clone(), resize_count);
        *diagnostics = next.clone();
        next
    };
    state.emit_event(
        "diagnostics.stats",
        apply_runtime_diagnostics_snapshot(diagnostic_stats, state.ffmpeg_work.snapshot()),
    );
}

/// A capture armed the preview run in place (instant-record P4.1): the surface
/// stops tracking it for the lease's lifetime. No retirement is queued — the
/// run is alive and owned by the capture; `release_compositor_capture_lease`
/// hands it back and the reconciler re-adopts the same run id.
pub(crate) async fn detach_preview_run_for_capture_lease(state: &AppState, run_id: &str) {
    let mut slot = state.preview_surface.lock().await;
    if slot.run_id.as_deref() == Some(run_id) {
        slot.run_id = None;
    }
    slot.retiring_run_ids.retain(|queued| queued != run_id);
}

/// After a capture lease is released the run is preview-labelled again at the
/// surface's dimensions; one reconcile pass adopts it and converges.
pub(crate) async fn reconcile_preview_after_capture_release(state: &AppState) {
    reconcile_live_preview_compositor(state).await;
}

fn queue_retiring_preview_run(slot: &mut PreviewSurfaceRuntime, run_id: String) {
    if !slot.retiring_run_ids.iter().any(|queued| queued == &run_id) {
        slot.retiring_run_ids.push(run_id);
    }
}

/// Attempt one bounded exact-run retirement. A compositor stop timeout keeps
/// the worker handle installed and marks the compositor Failed, so absence of
/// the exact run ID—not the stop call's return value—is the commit proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewRetirementAttempt {
    Retired,
    InProgress,
    Retained,
}

async fn try_retire_preview_run(state: &AppState, run_id: &str) -> PreviewRetirementAttempt {
    let stop_lane = {
        let slot = state.preview_surface.lock().await;
        if !slot.retiring_run_ids.iter().any(|queued| queued == run_id) {
            return PreviewRetirementAttempt::Retired;
        }
        slot.retirement_stop_lane.clone()
    };
    let Ok(_stop_lane) = stop_lane.try_lock_owned() else {
        return PreviewRetirementAttempt::InProgress;
    };
    // Debt may have cleared while this attempt was waiting to claim the lane.
    if !state
        .preview_surface
        .lock()
        .await
        .retiring_run_ids
        .iter()
        .any(|queued| queued == run_id)
    {
        return PreviewRetirementAttempt::Retired;
    }
    // A run leased to a capture is not preview debt: the capture returns or
    // stops it on release. Drop the queued retirement instead of stopping the
    // compositor underneath the encoder.
    if crate::compositor::compositor_capture_lease_run_id(state)
        .await
        .as_deref()
        == Some(run_id)
    {
        let mut slot = state.preview_surface.lock().await;
        slot.retiring_run_ids.retain(|queued| queued != run_id);
        if slot.run_id.as_deref() == Some(run_id) {
            slot.run_id = None;
        }
        return PreviewRetirementAttempt::Retired;
    }

    let _ = stop_compositor_if_run_id(state, run_id).await;
    let exact_run_absent = crate::compositor::compositor_status(state)
        .await
        .run_id
        .as_deref()
        != Some(run_id);
    let mut slot = state.preview_surface.lock().await;
    if exact_run_absent {
        slot.retiring_run_ids.retain(|queued| queued != run_id);
        if slot.run_id.as_deref() == Some(run_id) {
            slot.run_id = None;
        }
        PreviewRetirementAttempt::Retired
    } else {
        PreviewRetirementAttempt::Retained
    }
}

/// A foreground surface RPC performs at most one bounded stop attempt. If the
/// worker misses that deadline, this process-owned task retries with bounded
/// backoff while the retained debt blocks any overlapping successor run.
async fn claim_preview_retirement_retry(state: &AppState) -> bool {
    let mut slot = state.preview_surface.lock().await;
    if slot.retiring_run_ids.is_empty() || slot.retirement_retry_scheduled {
        false
    } else {
        slot.retirement_retry_scheduled = true;
        true
    }
}

/// A Windows D3D11 take has no compositor run to give back when it ends, and
/// its monitor restores the Preview while the take still holds the capture
/// permit, so the live surface is reconciled again once that is released.
#[cfg(any(target_os = "windows", test))]
fn spawn_reconcile_after_capture(state: AppState) {
    tokio::spawn(async move {
        state.ffmpeg_work.wait_until_capture_released().await;
        state
            .preview_surface
            .lock()
            .await
            .reconcile_after_capture_scheduled = false;
        reconcile_live_preview_compositor(&state).await;
    });
}

fn spawn_preview_retirement_retry(retry_state: AppState) {
    tokio::spawn(async move {
        let mut resolved = false;
        for delay in [
            std::time::Duration::from_millis(100),
            std::time::Duration::from_millis(250),
            std::time::Duration::from_millis(500),
        ] {
            tokio::time::sleep(delay).await;
            // Contention with another exact-run stop is not a failed retry.
            // Let that bounded attempt publish its result before consuming this
            // backoff slot, otherwise several reconcilers can exhaust every
            // retry while the first stop is still legitimately awaiting its
            // worker deadline.
            loop {
                let run_id = {
                    retry_state
                        .preview_surface
                        .lock()
                        .await
                        .retiring_run_ids
                        .first()
                        .cloned()
                };
                let Some(run_id) = run_id else {
                    resolved = true;
                    break;
                };
                match try_retire_preview_run(&retry_state, &run_id).await {
                    PreviewRetirementAttempt::Retired => {
                        resolved = retry_state
                            .preview_surface
                            .lock()
                            .await
                            .retiring_run_ids
                            .is_empty();
                        break;
                    }
                    PreviewRetirementAttempt::Retained => break,
                    PreviewRetirementAttempt::InProgress => {
                        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    }
                }
            }
            if resolved {
                break;
            }
        }

        {
            let mut slot = retry_state.preview_surface.lock().await;
            slot.retirement_retry_scheduled = false;
            resolved = resolved || slot.retiring_run_ids.is_empty();
        }
        if resolved {
            reconcile_live_preview_compositor(&retry_state).await;
        } else {
            let message = "Native preview compositor retirement still owns an exact run after bounded retries; a successor remains blocked to prevent overlapping workers.";
            retry_state.emit_log("error", message);
            let _ = crate::recording::emit_health_event(
                &retry_state,
                None,
                crate::protocol::HealthLevel::Error,
                "preview-compositor-retirement-timeout",
                message,
            );
        }
    });
}

/// Status replies and their matching surface events are serialized with the
/// short lifecycle transaction. A superseded request therefore reports the
/// current surface and may emit a duplicate current event, but can never
/// publish its captured older state after a newer request.
async fn emit_current_preview_surface_status(state: &AppState) -> PreviewSurfaceStatus {
    let _lifecycle = state.preview_surface_lifecycle.lock().await;
    let status = state.preview_surface.lock().await.status.clone();
    state.emit_event("preview.surface.status", status.clone());
    status
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum PreviewCompositorReconcilePoint {
    BeforeDestroyDiagnostics {
        lifecycle_revision: u64,
    },
    BeforeStop {
        run_id: String,
    },
    BeforeResize {
        lifecycle_revision: u64,
        run_id: String,
        width: u32,
        height: u32,
    },
    AfterResize {
        lifecycle_revision: u64,
        run_id: String,
        width: u32,
        height: u32,
    },
    BeforeStart {
        lifecycle_revision: u64,
        width: u32,
        height: u32,
    },
    AfterStartBeforeAdopt {
        lifecycle_revision: u64,
        run_id: String,
    },
}

/// Bring the latest desired surface revision into agreement with the global
/// preview compositor. This is deliberately a convergence loop rather than a
/// one-shot continuation for the caller's captured revision: an older
/// stop/start finishing late helps the newest create/update complete instead
/// of abandoning a live surface without a run.
async fn reconcile_live_preview_compositor(state: &AppState) {
    reconcile_live_preview_compositor_with_hook(state, |_| {}).await;
}

async fn reconcile_live_preview_compositor_with_hook(
    state: &AppState,
    mut before_compositor_action: impl FnMut(PreviewCompositorReconcilePoint),
) {
    let mut convergence_iterations = 0_u16;
    loop {
        convergence_iterations = convergence_iterations.saturating_add(1);
        if convergence_iterations > 256 {
            let compositor = crate::compositor::compositor_status(state).await;
            let surface = state.preview_surface.lock().await;
            let message = format!(
                "Native preview reconciliation did not converge after 256 state transitions (surface revision {}, state {:?}, run {:?}; compositor state {:?}, run {:?}).",
                surface.lifecycle_revision,
                surface.status.state,
                surface.run_id,
                compositor.state,
                compositor.run_id,
            );
            drop(surface);
            state.emit_log("error", message.clone());
            let _ = crate::recording::emit_health_event(
                state,
                None,
                crate::protocol::HealthLevel::Error,
                "preview-surface-reconciliation-exhausted",
                &message,
            );
            return;
        }
        // Superseded runs are process-owned cleanup debt. Any overlapping
        // reconciler may drain it, but every stop remains exact-run fenced.
        let retiring_run_id = {
            let slot = state.preview_surface.lock().await;
            slot.retiring_run_ids.first().cloned()
        };
        if let Some(run_id) = retiring_run_id {
            before_compositor_action(PreviewCompositorReconcilePoint::BeforeStop {
                run_id: run_id.clone(),
            });
            let still_retiring = {
                let slot = state.preview_surface.lock().await;
                slot.retiring_run_ids.iter().any(|queued| queued == &run_id)
            };
            if !still_retiring {
                continue;
            }
            match try_retire_preview_run(state, &run_id).await {
                PreviewRetirementAttempt::Retired => continue,
                PreviewRetirementAttempt::InProgress | PreviewRetirementAttempt::Retained => {}
            }
            if claim_preview_retirement_retry(state).await {
                spawn_preview_retirement_retry(state.clone());
            }
            return;
        }

        let compositor = crate::compositor::compositor_status(state).await;
        let (lifecycle_revision, status, surface_run_id, suspended, retirement_appeared) = {
            let slot = state.preview_surface.lock().await;
            (
                slot.lifecycle_revision,
                slot.status.clone(),
                slot.run_id.clone(),
                preview_compositor_is_suspended(&slot),
                !slot.retiring_run_ids.is_empty(),
            )
        };
        if retirement_appeared {
            continue;
        }
        let global_preview_run_id = (compositor.frame_pipeline.consumer.as_deref()
            == Some("native-preview"))
        .then(|| compositor.run_id.clone())
        .flatten();
        let global_live_preview_run_id = (compositor.state == CompositorState::Live)
            .then(|| global_preview_run_id.clone())
            .flatten();

        if status.state != PreviewSurfaceState::Live {
            let mut slot = state.preview_surface.lock().await;
            if slot.lifecycle_revision != lifecycle_revision
                || slot.status.state == PreviewSurfaceState::Live
            {
                continue;
            }
            if let Some(run_id) = slot.run_id.take() {
                queue_retiring_preview_run(&mut slot, run_id);
            }
            if let Some(run_id) = global_preview_run_id {
                queue_retiring_preview_run(&mut slot, run_id);
            }
            if slot.retiring_run_ids.is_empty() {
                return;
            }
            continue;
        }

        // D3D11 owns preview production while this reservation is present;
        // its exact generation restores the CPU compositor when it releases.
        if suspended {
            return;
        }

        if capture_owns_compositor(state) {
            let mut slot = state.preview_surface.lock().await;
            if slot.lifecycle_revision != lifecycle_revision
                || slot.status.state != PreviewSurfaceState::Live
            {
                continue;
            }
            if let Some(run_id) = slot.run_id.take() {
                queue_retiring_preview_run(&mut slot, run_id);
            }
            if let Some(run_id) = global_preview_run_id {
                queue_retiring_preview_run(&mut slot, run_id);
            }
            if slot.retiring_run_ids.is_empty() {
                #[cfg(any(target_os = "windows", test))]
                if !std::mem::replace(&mut slot.reconcile_after_capture_scheduled, true) {
                    spawn_reconcile_after_capture(state.clone());
                }
                return;
            }
            continue;
        }

        if let Some(run_id) = surface_run_id {
            if global_live_preview_run_id.as_deref() != Some(run_id.as_str()) {
                let mut slot = state.preview_surface.lock().await;
                if slot.lifecycle_revision == lifecycle_revision
                    && slot.run_id.as_deref() == Some(run_id.as_str())
                {
                    slot.run_id = None;
                    if global_preview_run_id.as_deref() == Some(run_id.as_str()) {
                        queue_retiring_preview_run(&mut slot, run_id);
                    }
                }
                continue;
            }
            if compositor.target_fps != status.target_fps {
                let mut slot = state.preview_surface.lock().await;
                if slot.lifecycle_revision == lifecycle_revision
                    && slot.run_id.as_deref() == Some(run_id.as_str())
                {
                    slot.run_id = None;
                    queue_retiring_preview_run(&mut slot, run_id);
                }
                continue;
            }

            before_compositor_action(PreviewCompositorReconcilePoint::BeforeResize {
                lifecycle_revision,
                run_id: run_id.clone(),
                width: status.width,
                height: status.height,
            });

            // The hook represents any slow external scheduling gap. Re-read
            // both owners afterwards; the resize function then repeats the
            // surface check synchronously while holding compositor ownership.
            let checked_compositor = crate::compositor::compositor_status(state).await;
            let resize_still_current = {
                let slot = state.preview_surface.lock().await;
                slot.permits_compositor_resize(
                    lifecycle_revision,
                    &run_id,
                    status.width,
                    status.height,
                )
            } && checked_compositor.run_id.as_deref()
                == Some(run_id.as_str())
                && checked_compositor.frame_pipeline.consumer.as_deref() == Some("native-preview")
                && checked_compositor.target_fps == status.target_fps
                && !capture_owns_compositor(state);
            if !resize_still_current {
                continue;
            }

            let resized = resize_preview_compositor_if_run_id_at_revision(
                state,
                &run_id,
                lifecycle_revision,
                status.width,
                status.height,
            )
            .await;
            before_compositor_action(PreviewCompositorReconcilePoint::AfterResize {
                lifecycle_revision,
                run_id: run_id.clone(),
                width: status.width,
                height: status.height,
            });

            let latest_compositor = crate::compositor::compositor_status(state).await;
            let converged = resized.is_some()
                && latest_compositor.run_id.as_deref() == Some(run_id.as_str())
                && latest_compositor.state == CompositorState::Live
                && latest_compositor.frame_pipeline.consumer.as_deref() == Some("native-preview")
                && latest_compositor.target_fps == status.target_fps
                && latest_compositor.width == status.width
                && latest_compositor.height == status.height
                && {
                    let slot = state.preview_surface.lock().await;
                    slot.permits_compositor_resize(
                        lifecycle_revision,
                        &run_id,
                        status.width,
                        status.height,
                    )
                };
            if converged {
                return;
            }
            tokio::task::yield_now().await;
            continue;
        }

        if let Some(run_id) = global_preview_run_id {
            let mut slot = state.preview_surface.lock().await;
            if slot.lifecycle_revision != lifecycle_revision
                || slot.status.state != PreviewSurfaceState::Live
                || slot.run_id.is_some()
                || !slot.retiring_run_ids.is_empty()
                || preview_compositor_is_suspended(&slot)
            {
                continue;
            }
            if compositor.state != CompositorState::Live
                || compositor.target_fps != slot.status.target_fps
            {
                queue_retiring_preview_run(&mut slot, run_id);
            } else {
                // A concurrent starter publishes globally before it can
                // install into the surface slot. Adopt that exact preview run
                // and let the next iteration resize it to the latest revision.
                slot.run_id = Some(run_id);
            }
            continue;
        }

        // Never adopt, resize, or stop recording/stream compositor runs.
        if compositor.run_id.is_some() {
            return;
        }

        before_compositor_action(PreviewCompositorReconcilePoint::BeforeStart {
            lifecycle_revision,
            width: status.width,
            height: status.height,
        });
        let checked_compositor = crate::compositor::compositor_status(state).await;
        let start_still_current =
            checked_compositor.run_id.is_none() && !capture_owns_compositor(state) && {
                let slot = state.preview_surface.lock().await;
                slot.lifecycle_revision == lifecycle_revision
                    && slot.status.state == PreviewSurfaceState::Live
                    && slot.status.target_fps == status.target_fps
                    && slot.status.width == status.width
                    && slot.status.height == status.height
                    && slot.run_id.is_none()
                    && slot.retiring_run_ids.is_empty()
                    && !preview_compositor_is_suspended(&slot)
            };
        if !start_still_current {
            continue;
        }

        let started_run_id = start_synthetic_compositor_if_idle(
            state.clone(),
            idle_preview_start_params(state, status.target_fps, status.width, status.height),
        )
        .await
        .and_then(|status| status.run_id);
        if let Some(run_id) = started_run_id.as_ref() {
            before_compositor_action(PreviewCompositorReconcilePoint::AfterStartBeforeAdopt {
                lifecycle_revision,
                run_id: run_id.clone(),
            });
            // A D3D11 session took the Preview while this run started: the
            // surface had no run for it to stop, so it goes here.
            #[cfg(any(target_os = "windows", test))]
            {
                let mut slot = state.preview_surface.lock().await;
                if preview_compositor_is_suspended(&slot) && slot.run_id.is_none() {
                    queue_retiring_preview_run(&mut slot, run_id.clone());
                }
            }
        }
        // Never install from the captured pre-start surface. Re-enter via the
        // global-run adoption branch, which reads the latest desired revision.
        if started_run_id.is_none()
            && crate::compositor::compositor_status(state)
                .await
                .run_id
                .is_none()
        {
            return;
        }
    }
}

fn preview_compositor_is_suspended(slot: &PreviewSurfaceRuntime) -> bool {
    #[cfg(any(target_os = "windows", test))]
    {
        slot.d3d11_compositor_suspension.is_some() || slot.d3d11_preview_generation.is_some()
    }
    #[cfg(not(any(target_os = "windows", test)))]
    {
        let _ = slot;
        false
    }
}

fn capture_owns_compositor(state: &AppState) -> bool {
    let snapshot = state.ffmpeg_work.snapshot();
    snapshot.capture_active || snapshot.capture_waiting > 0
}

/// After a portal preview layout commit, the CPU/BMP proof path needs a live
/// compositor even when Electron has not yet created a surface. Linux portal
/// ScreenOnly failed Phase D that way: the scene applied, PipeWire frames
/// arrived, and the proof window kept painting synthetic pixels.
///
/// Only portal screen/window scenes start a compositor here. Starting one on
/// every idle commit (and then reconciling against a non-Live surface) stop/
/// starts the spawn_blocking worker under concurrent scene commits, recording
/// scene leases, and preview-layout public API tests.
pub(crate) async fn ensure_preview_compositor_after_scene_commit(state: &AppState, scene: &Scene) {
    if capture_owns_compositor(state) || !scene_needs_portal_proof_compositor(scene) {
        return;
    }
    // Do not call reconcile_live_preview_compositor: with no Live proof
    // surface it queues a just-started native-preview run as retirement debt.
    if crate::compositor::compositor_status(state)
        .await
        .run_id
        .is_some()
    {
        sync_preview_surface_source_from_compositor(state).await;
        return;
    }
    let (width, height, target_fps) = preview_compositor_start_size(scene);
    let _ = start_synthetic_compositor_if_idle(
        state.clone(),
        idle_preview_start_params(state, target_fps, width, height),
    )
    .await;
    sync_preview_surface_source_from_compositor(state).await;
}

/// The idle preview run's start parameters (plan 205 S1): the native preview
/// consumer, no auxiliary leg, no captions (they exist only in a session),
/// and the highlight and Buddy flags of the program while nothing runs, read
/// from the stored layout (`compositor::idle_overlay_flags`). When the Buddy
/// is in it, its atlas for this canvas starts building now.
fn idle_preview_start_params(
    state: &AppState,
    target_fps: u32,
    width: u32,
    height: u32,
) -> CompositorStartParams {
    let overlays = crate::compositor::idle_overlay_flags(state);
    crate::compositor::prepare_idle_buddy(state, overlays, (width, height));
    CompositorStartParams {
        benchmark: false,
        target_fps,
        width,
        height,
        frame_consumer: CompositorFrameConsumer::NativePreview,
        stream_output: None,
        source_iso_output: None,
        caption_overlay_on_primary: false,
        caption_overlay_on_aux: false,
        highlight_overlay_on_primary: overlays.highlight_on_primary,
        highlight_overlay_on_aux: overlays.highlight_on_aux,
        buddy_overlay_on_primary: overlays.buddy_on_primary,
        buddy_overlay_on_aux: overlays.buddy_on_aux,
        chat_overlay_on_primary: overlays.chat_on_primary,
        chat_overlay_on_aux: overlays.chat_on_aux,
        replay_only: false,
        highlight_overlay_on_program: overlays.highlight_on_program,
        buddy_overlay_on_program: overlays.buddy_on_program,
        chat_overlay_on_program: overlays.chat_on_program,
    }
}

fn scene_needs_portal_proof_compositor(scene: &Scene) -> bool {
    scene.sources.iter().any(|source| {
        source.visible
            && matches!(
                source.kind,
                SceneSourceKind::Screen | SceneSourceKind::Window
            )
            && source
                .device_id
                .as_deref()
                .is_some_and(|id| crate::linux_portal_capture::parse_portal_source_id(id).is_some())
    })
}

fn preview_compositor_start_size(scene: &Scene) -> (u32, u32, u32) {
    let preview = scene
        .outputs
        .iter()
        .find(|output| output.kind == SceneOutputKind::Preview)
        .or_else(|| scene.outputs.first());
    preview
        .map(|output| {
            (
                output.width.max(1),
                output.height.max(1),
                output.fps.clamp(30, 120),
            )
        })
        .unwrap_or((1280, 720, 60))
}

fn preview_surface_source_from_compositor_sources(
    sources: &[CompositorSceneSourceStatus],
) -> Option<PreviewSurfaceSource> {
    let mut camera = false;
    for source in sources.iter().filter(|source| source.visible) {
        match source.kind {
            CompositorSceneSourceKind::Window => return Some(PreviewSurfaceSource::Window),
            CompositorSceneSourceKind::Screen => return Some(PreviewSurfaceSource::Screen),
            CompositorSceneSourceKind::Camera => camera = true,
            CompositorSceneSourceKind::TestPattern
            | CompositorSceneSourceKind::ScreenImage
            | CompositorSceneSourceKind::BackgroundImage => {}
        }
    }
    camera.then_some(PreviewSurfaceSource::Camera)
}

async fn sync_preview_surface_source_from_compositor(state: &AppState) {
    let compositor = crate::compositor::compositor_status(state).await;
    let Some(source) = preview_surface_source_from_compositor_sources(&compositor.scene_sources)
    else {
        return;
    };
    let status = {
        let mut slot = state.preview_surface.lock().await;
        if slot.status.state != PreviewSurfaceState::Live || slot.status.source == source {
            return;
        }
        slot.status.source = source;
        slot.status.updated_at = Utc::now().to_rfc3339();
        if !capture_owns_compositor(state) {
            slot.status.message = Some(proof_surface_running_message(
                &slot.status.source,
                false,
                cfg!(target_os = "linux"),
                slot.client_surface,
            ));
        }
        slot.status.clone()
    };
    state.emit_event("preview.surface.status", status);
}

/// How many native host commands wait for a taker. Electron takes them on
/// every surface mutation; the GPUI feed takes them only at some lifecycle
/// points, so between takes every bounds change queued one more command.
const MAX_PENDING_HOST_COMMANDS: usize = 64;

/// Queues `command`. Under [`MAX_PENDING_HOST_COMMANDS`] every command
/// stays, in order (a taker sees each one, as before). Past it, what a taker
/// can't miss is kept:
/// - first a bounds change followed by another goes (the taker applies the
///   latest bounds; the earlier one changes nothing);
/// - then the oldest whole Create..Destroy cycle (a surface created and
///   destroyed again is nothing to replay); a Create never goes alone.
fn push_host_command(
    pending: &mut Vec<NativePreviewHostCommand>,
    command: NativePreviewHostCommand,
) {
    use NativePreviewHostCommandKind::{Create, Destroy, UpdateBounds};
    pending.push(command);
    while pending.len() > MAX_PENDING_HOST_COMMANDS {
        if let Some(superseded) = pending
            .windows(2)
            .position(|pair| pair[0].kind == UpdateBounds && pair[1].kind == UpdateBounds)
        {
            pending.remove(superseded);
            continue;
        }
        let Some(create) = pending.iter().position(|queued| queued.kind == Create) else {
            break;
        };
        let Some(destroy) = pending[create..]
            .iter()
            .position(|queued| queued.kind == Destroy)
            .map(|offset| create + offset)
        else {
            break;
        };
        pending.drain(create..=destroy);
    }
}

fn apply_native_host_update(
    status: &mut PreviewSurfaceStatus,
    pending_commands: &mut Vec<NativePreviewHostCommand>,
    update: NativePreviewHostLifecycleUpdate,
) {
    if let Some(command) = update.command {
        push_host_command(pending_commands, command);
    }

    if let Some(activation) = update.activation {
        apply_native_host_activation(status, activation);
    }
}

fn apply_native_host_activation(
    status: &mut PreviewSurfaceStatus,
    NativePreviewHostActivation {
        transport,
        backing,
        presented_frame_id,
        frame_polling_suppressed,
        source_pixels_present,
        windows_d3d11_presenter,
        message,
    }: NativePreviewHostActivation,
) {
    let presented_frame_id = status
        .presented_frame_id
        .map(|current_frame_id| current_frame_id.max(presented_frame_id))
        .unwrap_or(presented_frame_id);
    status.transport = transport;
    status.backing = backing;
    status.presented_frame_id = Some(presented_frame_id);
    status.frames_rendered = status.frames_rendered.max(presented_frame_id);
    status.frame_polling_suppressed = frame_polling_suppressed;
    status.source_pixels_present = source_pixels_present;
    status.windows_d3d11_presenter = windows_d3d11_presenter;
    if let Some(message) = message {
        status.message = Some(message);
    }
}

/// `new_drops` is what this report adds to `previewDroppedFrames`: reports run
/// side by side, so each is counted where the surface takes it in
/// ([`update_preview_surface_present`]), never from the order they get here.
async fn emit_preview_surface_present_diagnostics(
    state: &AppState,
    status: &PreviewSurfaceStatus,
    new_drops: u64,
) {
    // Plan 272: a held picture is presented once a second on purpose. The
    // presenter's gaps then say nothing about rendering, and Health read them
    // as "Slow frames": keep the compositor's own rate and frame times.
    let held_picture = state
        .preview_surface
        .lock()
        .await
        .unchanged_picture_held_at
        .is_some_and(|held_at| held_at.elapsed() < HELD_PRESENT_RATE_SETTLE);
    let diagnostic_stats = {
        let mut diagnostics = state.diagnostics.lock().await;
        let mut next = diagnostics.clone();
        if !held_picture {
            next.preview_present_fps = status.present_fps;
            next.preview_render_frame_time_p95_ms = status.interval_p95_ms;
            next.preview_render_frame_time_p99_ms = status.interval_p99_ms;
        }
        next.preview_input_to_present_latency_ms = status.input_to_present_latency_ms;
        next.preview_input_to_present_latency_p50_ms = status.input_to_present_latency_p50_ms;
        next.preview_input_to_present_latency_p95_ms = status.input_to_present_latency_p95_ms;
        next.preview_input_to_present_latency_p99_ms = status.input_to_present_latency_p99_ms;
        next.preview_compositor_frame_lag = status.compositor_frame_lag;
        next.preview_dropped_frames = next.preview_dropped_frames.saturating_add(new_drops);
        next.preview_frame_age_ms = status.input_to_present_latency_ms;
        next.preview_transport = status.transport;
        next.preview_surface_backing = status.backing;
        next.preview_frame_polling_suppressed = status.frame_polling_suppressed;
        next.preview_source_pixels_present = status.source_pixels_present;
        next.native_preview_iosurface_import_live_count =
            status.native_preview_iosurface_import_live_count;
        next.native_preview_iosurface_import_peak_count =
            status.native_preview_iosurface_import_peak_count;
        next.native_preview_iosurface_import_ceiling =
            status.native_preview_iosurface_import_ceiling;
        next.updated_at = Utc::now().to_rfc3339();
        *diagnostics = next.clone();
        next
    };
    // The stored diagnostics above are current after every report (a
    // `diagnostics.stats` request reads them). The broadcast is the whole
    // snapshot, about 13 KB, and a present report arrives every 250 ms: at that
    // rate it was 60 of the 86 KiB/s the native preview probe measured on the
    // WebSocket, against its 80 KiB/s budget. Broadcast it at most every
    // `PRESENT_DIAGNOSTICS_BROADCAST_INTERVAL`; the compositor's own 2 s window
    // and every explicit request still publish the latest.
    let due = {
        let mut metrics = state.preview_metrics.lock().await;
        let now = Instant::now();
        let due =
            present_diagnostics_broadcast_due(metrics.last_present_diagnostics_broadcast_at, now);
        if due {
            metrics.last_present_diagnostics_broadcast_at = Some(now);
        }
        due
    };
    if !due {
        return;
    }
    state.emit_event(
        "diagnostics.stats",
        apply_runtime_diagnostics_snapshot(diagnostic_stats, state.ffmpeg_work.snapshot()),
    );
}

/// How often a present report may rebroadcast the whole diagnostics snapshot.
/// Electron main reports every 250 ms; every second report passes (the interval
/// is shorter than two reports so timer jitter cannot skip one).
const PRESENT_DIAGNOSTICS_BROADCAST_INTERVAL: Duration = Duration::from_millis(400);

fn present_diagnostics_broadcast_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|last| {
        now.saturating_duration_since(last) >= PRESENT_DIAGNOSTICS_BROADCAST_INTERVAL
    })
}

fn pending_host_command_count(slot: &PreviewSurfaceRuntime) -> u64 {
    slot.pending_native_host_commands.len() as u64
}

fn surface_dimension(value: f64) -> u32 {
    value.round().clamp(1.0, f64::from(u32::MAX)) as u32
}

/// Preview canvas dimensions in device pixels. The dock-slot bounds arrive in
/// CSS points; compositing the scene at point size and upscaling to a Retina
/// drawable throws away half the resolution before the present blit can do
/// anything about it. The scale is clamped so a corrupt renderer value cannot
/// balloon the canvas.
fn surface_render_dimension(value: f64, scale_factor: f64) -> u32 {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor.clamp(1.0, 3.0)
    } else {
        1.0
    };
    surface_dimension(value * scale)
}

/// #3114: only a client-drawn identity is taken from `preview.surface.create`;
/// a native or backend-presented surface is claimed by what it presents.
fn accepted_client_surface(client: Option<PreviewClientSurface>) -> Option<PreviewClientSurface> {
    client.filter(|client| {
        client.transport == PreviewTransport::CpuSharedMemory
            && matches!(
                client.backing,
                PreviewSurfaceBacking::GpuiImage
                    | PreviewSurfaceBacking::WlShmSubsurface
                    | PreviewSurfaceBacking::X11ShmChildWindow
            )
    })
}

/// #3114: the transport and backing of the Preview the client draws itself:
/// the GPUI app's CPU route, or the Electron proof surface when the client
/// named none.
fn client_drawn_identity(
    client: Option<PreviewClientSurface>,
) -> (PreviewTransport, PreviewSurfaceBacking) {
    client.map_or(
        (
            PreviewTransport::ElectronProofSurface,
            PreviewSurfaceBacking::ElectronBrowserWindow,
        ),
        |client| (client.transport, client.backing),
    )
}

/// #3114: a reused surface the client draws itself takes the creating
/// client's identity, so a GPUI create never answers with the Electron
/// label a previous client left. An active native or backend presenter
/// keeps its claim. The copy changes only with the identity: a
/// presenter-fallback message keeps its reason with the client renamed,
/// and a same-client reuse keeps whatever the status said.
fn refresh_client_drawn_identity(
    next: &mut PreviewSurfaceStatus,
    previous: Option<PreviewClientSurface>,
    client: Option<PreviewClientSurface>,
    capture_active: bool,
) {
    if !matches!(
        next.transport,
        PreviewTransport::ElectronProofSurface | PreviewTransport::CpuSharedMemory
    ) {
        return;
    }
    (next.transport, next.backing) = client_drawn_identity(client);
    if previous == client {
        return;
    }
    if next.windows_d3d11_presenter.is_some() {
        if let Some(message) = next.message.as_mut() {
            *message = message.replacen(client_drawn_name(previous), client_drawn_name(client), 1);
        }
    } else {
        next.message = Some(proof_surface_running_message(
            &next.source,
            capture_active,
            cfg!(target_os = "linux"),
            client,
        ));
    }
}

/// #3114: what status copy calls the client-drawn Preview.
fn client_drawn_name(client: Option<PreviewClientSurface>) -> &'static str {
    if client.is_some() {
        "app-drawn CPU preview"
    } else {
        "Electron proof"
    }
}

/// The message a fresh client-drawn surface carries: the Electron proof
/// surface, or (#3114) the GPUI app's CPU preview. On Linux the proof
/// surface IS the preview (port plan L5, Plan 0007): CPU composition shown
/// through the BMP proof transport, never a native surface, so the copy
/// names that path instead of reading like a fallback.
fn proof_surface_running_message(
    source: &PreviewSurfaceSource,
    capture_active: bool,
    linux: bool,
    client: Option<PreviewClientSurface>,
) -> String {
    let kind = match source {
        PreviewSurfaceSource::Camera => "camera",
        PreviewSurfaceSource::Screen => "screen",
        PreviewSurfaceSource::Window => "window",
        PreviewSurfaceSource::Synthetic => "synthetic",
    };
    if client.is_some() {
        let doing = if capture_active {
            "attached while recording; compositor ownership stays with the recording"
        } else {
            "running"
        };
        return format!(
            "App-drawn CPU {kind} preview {doing} (shared-memory frames, not a native surface)."
        );
    }
    if capture_active {
        return "Native preview surface attached while recording; compositor ownership stays with the recording."
            .to_string();
    }
    if linux {
        return format!(
            "Linux CPU preview: Electron proof {kind} preview surface running (CPU composition, not a native surface)."
        );
    }
    match source {
        PreviewSurfaceSource::Synthetic => {
            "Synthetic Electron proof preview surface running.".to_string()
        }
        _ => format!("Electron proof {kind} preview surface running."),
    }
}

fn unavailable_status(message: Option<String>) -> PreviewSurfaceStatus {
    PreviewSurfaceStatus {
        state: PreviewSurfaceState::Unavailable,
        source: PreviewSurfaceSource::Synthetic,
        transport: PreviewTransport::Unavailable,
        backing: PreviewSurfaceBacking::None,
        target_fps: 60,
        width: 0,
        height: 0,
        frames_rendered: 0,
        presented_frame_id: None,
        compositor_frame_lag: None,
        dropped_frames: 0,
        input_to_present_latency_ms: None,
        input_to_present_latency_p50_ms: None,
        input_to_present_latency_p95_ms: None,
        input_to_present_latency_p99_ms: None,
        present_fps: None,
        interval_p95_ms: None,
        interval_p99_ms: None,
        native_preview_main_scene_mismatch_count: None,
        native_preview_main_scene_mismatch_age_ms: None,
        native_preview_main_last_skipped_scene_revision: None,
        native_preview_main_last_skipped_frame_scene_revision: None,
        native_preview_iosurface_import_live_count: None,
        native_preview_iosurface_import_peak_count: None,
        native_preview_iosurface_import_ceiling: None,
        frame_polling_suppressed: false,
        source_pixels_present: false,
        pending_host_command_count: 0,
        bounds: None,
        windows_d3d11_presenter: None,
        started_at: None,
        updated_at: Utc::now().to_rfc3339(),
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::{
        CompositorFrameEvidence, compositor_latest_frame_evidence, compositor_status,
        stop_compositor,
    };
    use crate::native_preview_host::{NativePreviewHostActivation, NativePreviewHostCommandKind};
    use crate::protocol::{CompositorState, PreviewSurfaceBounds};
    use crate::storage::Database;
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::sync::broadcast;

    fn test_state() -> AppState {
        test_state_with_event_capacity(16)
    }

    fn test_state_with_event_capacity(capacity: usize) -> AppState {
        let (events, _) = broadcast::channel(capacity);
        AppState::new(
            "test-token".to_string(),
            1234,
            events,
            Database::open_in_memory_for_tests(),
        )
    }

    /// How long any gated step in these tests may take before the test fails
    /// with a message. Far above a loaded CI runner's latency, far below the
    /// job timeout: a stuck step fails the test instead of hanging the job.
    const GATE_STEP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

    /// A gate a reconcile hook parks on, standing in for slow external work.
    ///
    /// `park` hands the worker's queued tasks to another thread before it
    /// blocks (`block_in_place`). A plain Condvar wait strands the task in
    /// the worker's LIFO slot, which no other worker can steal; when that task
    /// had just been handed a Tokio mutex the whole state stays locked until
    /// the gate opens, and the step under test times out. The wait is bounded,
    /// and the gate opens when the test's `ReconcileGateRelease` drops, so a
    /// failed assertion can never leave a runtime worker parked (runtime
    /// teardown would wait for it forever).
    #[derive(Clone)]
    struct ReconcileGate(Arc<(StdMutex<bool>, std::sync::Condvar)>);

    impl ReconcileGate {
        fn new() -> (Self, ReconcileGateRelease) {
            let gate = Self(Arc::new((StdMutex::new(false), std::sync::Condvar::new())));
            (gate.clone(), ReconcileGateRelease(gate))
        }

        /// Call from inside a reconcile hook on a multi-thread runtime.
        fn park(&self, what: &str) {
            tokio::task::block_in_place(|| {
                let (released, wake) = &*self.0;
                let (released, _) = wake
                    .wait_timeout_while(
                        released.lock().unwrap_or_else(|poison| poison.into_inner()),
                        GATE_STEP_TIMEOUT,
                        |released| !*released,
                    )
                    .unwrap_or_else(|poison| poison.into_inner());
                assert!(*released, "{what}: the gate was never opened");
            });
        }

        fn open(&self) {
            let (released, wake) = &*self.0;
            *released.lock().unwrap_or_else(|poison| poison.into_inner()) = true;
            wake.notify_all();
        }
    }

    /// Opens its gate when dropped, including while a failed test unwinds.
    struct ReconcileGateRelease(ReconcileGate);

    impl ReconcileGateRelease {
        fn open(&self) {
            self.0.open();
        }
    }

    impl Drop for ReconcileGateRelease {
        fn drop(&mut self) {
            self.0.open();
        }
    }

    /// Awaits one gated step, failing the test with `what` instead of hanging.
    async fn within_gate_timeout<T>(what: &str, step: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(GATE_STEP_TIMEOUT, step)
            .await
            .unwrap_or_else(|_| panic!("{what}: still waiting after {GATE_STEP_TIMEOUT:?}"))
    }

    /// A test that fails before it stops its preview run leaves the render
    /// loop running. Dropping the runtime must still finish, or the failure
    /// becomes a test binary that never exits (a CI job hung until cancelled).
    #[test]
    fn dropping_a_test_runtime_never_waits_on_a_leftover_preview_run() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("test runtime");
        let _state = runtime.block_on(async {
            let state = test_state();
            create_preview_surface(
                state.clone(),
                PreviewSurfaceCreateParams {
                    bounds: bounds(640.0, 360.0),
                    target_fps: 60,
                    source: PreviewSurfaceSource::Synthetic,
                    client_surface: None,
                },
            )
            .await
            .expect("preview surface lifecycle available");
            assert!(
                compositor_status(&state).await.run_id.is_some(),
                "a live preview surface owns a running render loop"
            );
            state
        });
        let (dropped_tx, dropped_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(runtime);
            let _ = dropped_tx.send(());
        });
        dropped_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("dropping the runtime waited on the preview render loop it left running");
    }

    #[test]
    fn surface_render_dimension_scales_to_device_pixels() {
        // Bounds arrive in CSS points; the canvas must render at device pixels.
        assert_eq!(surface_render_dimension(700.0, 2.0), 1400);
        assert_eq!(surface_render_dimension(700.0, 1.0), 700);
        // Corrupt or missing scale factors fall back to 1x, and runaway
        // values clamp so the canvas cannot balloon.
        assert_eq!(surface_render_dimension(700.0, f64::NAN), 700);
        assert_eq!(surface_render_dimension(700.0, 0.0), 700);
        assert_eq!(surface_render_dimension(700.0, 10.0), 2100);
    }

    fn bounds(width: f64, height: f64) -> PreviewSurfaceBounds {
        PreviewSurfaceBounds {
            screen_x: 100.0,
            screen_y: 120.0,
            width,
            height,
            scale_factor: 2.0,
            screen_height: Some(1080.0),
            ..Default::default()
        }
    }

    // Linux memfd handles use distinct file descriptors, so this writer can
    // run alongside the CPU ring tests without sharing a mapping name.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn cpu_ring_tracks_preview_surface_viewport() {
        let state = test_state();
        let create = |width, height| {
            create_preview_surface(
                state.clone(),
                PreviewSurfaceCreateParams {
                    bounds: bounds(width, height),
                    target_fps: 60,
                    source: PreviewSurfaceSource::Synthetic,
                    client_surface: None,
                },
            )
        };
        create(256.0, 144.0).await.unwrap();

        // Keep a 4K program frame independent of the preview compositor.
        let store: crate::compositor::CompositorFrameStore =
            Arc::new(StdMutex::new(crate::frame_store::FrameStore::new(2)));
        store.lock().unwrap().publish(
            1,
            3840,
            2160,
            crate::compositor::CompositorPixelFormat::yuv420p_cpu_buffer(),
            Instant::now(),
            vec![128; 3840 * 2160 * 3 / 2],
        );
        let service = &state.preview_cpu_ring;
        let (_, _owner) = service
            .open(
                1,
                crate::preview_cpu_ring::DisplayDemand::default(),
                Box::new(move || Some(store.clone())),
                Box::new(|_| None),
                None,
            )
            .unwrap();
        let wait_for_size = async |size| {
            within_gate_timeout(&format!("CPU preview ring at {size:?}"), async {
                while service
                    .status()
                    .ring
                    .is_none_or(|ring| (ring.width, ring.height) != size)
                {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await;
        };
        wait_for_size((512, 288)).await;

        create(224.0, 126.0).await.unwrap();
        wait_for_size((448, 252)).await;

        update_preview_surface_bounds(
            &state,
            PreviewSurfaceBoundsParams {
                bounds: bounds(160.0, 90.0),
            },
        )
        .await
        .unwrap();
        wait_for_size((320, 180)).await;

        apply_main_owned_preview_surface_bounds(
            &state,
            MainOwnedPreviewSurfaceBoundsParams {
                bounds: MainOwnedPreviewSurfaceBounds {
                    bounds: bounds(192.0, 108.0),
                    order_above_window_handle: None,
                    physical_placement: None,
                },
                generation: 1,
            },
        )
        .await
        .unwrap();
        wait_for_size((384, 216)).await;

        destroy_preview_surface(&state).await.unwrap();
        wait_for_size((1280, 720)).await;
    }

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn windows_d3d11_main_owned_preview_bounds_are_generation_bound_and_redacted() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let first = apply_main_owned_preview_surface_bounds(
            &state,
            MainOwnedPreviewSurfaceBoundsParams {
                bounds: MainOwnedPreviewSurfaceBounds {
                    bounds: bounds(1280.0, 720.0),
                    order_above_window_handle: None,
                    physical_placement: None,
                },
                generation: 7,
            },
        )
        .await
        .unwrap();
        assert_eq!(first.width, 2560);
        assert_eq!(first.height, 1440);
        assert!(
            serde_json::to_value(&first)
                .unwrap()
                .pointer("/bounds/orderAboveWindowHandle")
                .is_none()
        );

        let stale = apply_main_owned_preview_surface_bounds(
            &state,
            MainOwnedPreviewSurfaceBoundsParams {
                bounds: MainOwnedPreviewSurfaceBounds {
                    bounds: bounds(320.0, 180.0),
                    order_above_window_handle: None,
                    physical_placement: None,
                },
                generation: 6,
            },
        )
        .await
        .unwrap_err();
        assert!(stale.contains("stale preview generation"));
        assert_eq!(
            state.preview_surface.lock().await.main_owned_generation,
            Some(7)
        );

        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    /// #3114: the GPUI app draws its own Preview from the CPU ring, so the
    /// surface it creates is named for that from the first status on, and a
    /// client never claims a native surface at create.
    #[tokio::test]
    async fn create_surface_names_the_clients_own_preview() {
        let gpui = PreviewClientSurface {
            transport: PreviewTransport::CpuSharedMemory,
            backing: PreviewSurfaceBacking::GpuiImage,
        };
        let state = test_state();
        let status = create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 30,
                source: PreviewSurfaceSource::Screen,
                client_surface: Some(gpui),
            },
        )
        .await
        .expect("preview surface lifecycle available");
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(status.state, PreviewSurfaceState::Live);
        assert_eq!(status.transport, PreviewTransport::CpuSharedMemory);
        assert_eq!(status.backing, PreviewSurfaceBacking::GpuiImage);
        let message = status.message.unwrap_or_default();
        assert!(
            message.starts_with("App-drawn CPU screen preview running"),
            "{message}"
        );
        assert!(!message.contains("Electron"), "{message}");

        // A native identity is claimed by presenting, never at create.
        for claimed in [
            PreviewClientSurface {
                transport: PreviewTransport::NativeSurface,
                backing: PreviewSurfaceBacking::CaMetalLayer,
            },
            PreviewClientSurface {
                transport: PreviewTransport::CpuSharedMemory,
                backing: PreviewSurfaceBacking::DirectcompositionSwapChain,
            },
        ] {
            assert_eq!(accepted_client_surface(Some(claimed)), None);
        }
        assert_eq!(accepted_client_surface(Some(gpui)), Some(gpui));
    }

    /// #3114 review: a same-FPS create reuses the live surface. It must
    /// answer with the creating client's identity, not the one a previous
    /// client left, while an active native presenter keeps its claim.
    #[tokio::test]
    async fn a_reused_surface_takes_the_creating_clients_identity() {
        let gpui = PreviewClientSurface {
            transport: PreviewTransport::CpuSharedMemory,
            backing: PreviewSurfaceBacking::GpuiImage,
        };
        let create = |client_surface| PreviewSurfaceCreateParams {
            bounds: bounds(800.0, 450.0),
            target_fps: 30,
            source: PreviewSurfaceSource::Screen,
            client_surface,
        };
        let state = test_state();
        let electron = create_preview_surface(state.clone(), create(None))
            .await
            .expect("preview surface lifecycle available");
        assert_eq!(electron.transport, PreviewTransport::ElectronProofSurface);
        let started_at = electron.started_at.clone();

        let reused = create_preview_surface(state.clone(), create(Some(gpui)))
            .await
            .expect("preview surface lifecycle available");
        assert_eq!(reused.started_at, started_at, "the live surface was reused");
        assert_eq!(reused.transport, PreviewTransport::CpuSharedMemory);
        assert_eq!(reused.backing, PreviewSurfaceBacking::GpuiImage);
        let message = reused.message.clone().unwrap_or_default();
        assert!(
            message.starts_with("App-drawn CPU screen preview"),
            "{message}"
        );
        // The stored status took the same identity as the reply. The preview
        // compositor the first create started keeps running on its own
        // thread and counts each frame it publishes into the live status
        // (`try_update_preview_surface_frames`: `frames_rendered` and
        // `updated_at`, nothing else), so the reply is a snapshot that a first
        // frame may already have moved on from. Compare everything else.
        let mut stored = state.preview_surface.lock().await.status.clone();
        assert!(
            stored.frames_rendered >= reused.frames_rendered,
            "the frame count never rewinds"
        );
        stored.frames_rendered = reused.frames_rendered;
        stored.updated_at = reused.updated_at.clone();
        assert_eq!(stored, reused);

        // A presenter's fallback copy keeps its reason; only the name moves.
        {
            let mut surface = state.preview_surface.lock().await;
            surface.status.windows_d3d11_presenter =
                Some(crate::protocol::WindowsD3d11PresenterDiagnostics::default());
            surface.status.message = Some(
                "Windows native preview is using the app-drawn CPU preview fallback: adapter-lost."
                    .to_string(),
            );
        }
        let back = create_preview_surface(state.clone(), create(None))
            .await
            .expect("preview surface lifecycle available");
        assert_eq!(back.transport, PreviewTransport::ElectronProofSurface);
        assert_eq!(
            back.message.as_deref(),
            Some("Windows native preview is using the Electron proof fallback: adapter-lost.")
        );

        // An active native presenter keeps what it presents.
        {
            let mut surface = state.preview_surface.lock().await;
            surface.status.transport = PreviewTransport::D3d11SharedTexture;
            surface.status.backing = PreviewSurfaceBacking::DirectcompositionSwapChain;
            surface.status.message =
                Some("Backend D3D11 DirectComposition preview is presenting.".to_string());
        }
        let presenting = create_preview_surface(state.clone(), create(Some(gpui)))
            .await
            .expect("preview surface lifecycle available");
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
        assert_eq!(presenting.transport, PreviewTransport::D3d11SharedTexture);
        assert_eq!(
            presenting.backing,
            PreviewSurfaceBacking::DirectcompositionSwapChain
        );
        assert_eq!(
            presenting.message.as_deref(),
            Some("Backend D3D11 DirectComposition preview is presenting.")
        );
    }

    /// #3114: when the backend D3D11 presenter stops, the GPUI app's own
    /// Preview is what shows again; the status says so, not "Electron proof".
    #[tokio::test]
    async fn d3d11_presenter_teardown_falls_back_to_the_clients_own_preview() {
        let state = test_state();
        {
            let mut surface = state.preview_surface.lock().await;
            surface.status.state = PreviewSurfaceState::Live;
            surface.main_owned_generation = Some(41);
            surface.d3d11_presenter_configuration = Some((31, 41));
            surface.client_surface = Some(PreviewClientSurface {
                transport: PreviewTransport::CpuSharedMemory,
                backing: PreviewSurfaceBacking::GpuiImage,
            });
            surface.status.windows_d3d11_presenter =
                Some(crate::protocol::WindowsD3d11PresenterDiagnostics {
                    media_generation: 31,
                    preview_generation: Some(41),
                    source_live: true,
                    first_present_succeeded: true,
                    ..Default::default()
                });
        }

        let status =
            teardown_windows_d3d11_presenter_status(&state, 31, 41, "exact-generation-stopped")
                .await
                .expect("the exact current presenter may be torn down");

        assert_eq!(status.transport, PreviewTransport::CpuSharedMemory);
        assert_eq!(status.backing, PreviewSurfaceBacking::GpuiImage);
        assert_eq!(
            status.message.as_deref(),
            Some(
                "Windows native preview presenter stopped; app-drawn CPU preview fallback is active: exact-generation-stopped."
            )
        );
    }

    #[tokio::test]
    async fn create_surface_starts_synthetic_native_status() {
        let state = test_state();
        let status = create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let surface = state.preview_surface.lock().await;
        let last_command_kind = surface.native_host.last_command_kind();
        let drawable_size = surface
            .native_host
            .bounds()
            .map(|bounds| bounds.drawable_size());
        drop(surface);
        let compositor = compositor_status(&state).await;
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(status.state, PreviewSurfaceState::Live);
        assert_eq!(status.transport, PreviewTransport::ElectronProofSurface);
        assert_eq!(status.backing, PreviewSurfaceBacking::ElectronBrowserWindow);
        assert_eq!(status.target_fps, 60);
        assert_eq!(status.width, 1600);
        assert_eq!(status.height, 900);
        assert_eq!(status.pending_host_command_count, 1);
        assert_eq!(
            compositor.frame_pipeline.consumer.as_deref(),
            Some("native-preview")
        );
        assert_eq!(compositor.frame_pipeline.gpu_readbacks, 0);
        assert_eq!(compositor.frame_pipeline.yuv_frames_converted, 0);
        assert_eq!(
            last_command_kind,
            Some(NativePreviewHostCommandKind::Create)
        );
        assert_eq!(drawable_size, Some((1600.0, 900.0)));
    }

    #[tokio::test]
    async fn duplicate_create_preserves_live_compositor_and_native_present_state() {
        let state = test_state();
        let first = create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        take_native_preview_host_commands(&state).await;
        let first_compositor = compositor_status(&state).await;
        update_preview_surface_present(
            &state,
            PreviewSurfacePresentParams {
                transport: Some(PreviewTransport::NativeSurface),
                backing: Some(PreviewSurfaceBacking::CaMetalLayer),
                presented_frame_id: Some(42),
                compositor_frame_lag: Some(0),
                dropped_frames: 0,
                input_to_present_latency_ms: Some(18),
                input_to_present_latency_p50_ms: Some(17),
                input_to_present_latency_p95_ms: Some(20),
                input_to_present_latency_p99_ms: Some(23),
                present_fps: Some(60.0),
                interval_p95_ms: Some(17.0),
                interval_p99_ms: Some(18.0),
                native_preview_main_scene_mismatch_count: None,
                native_preview_main_scene_mismatch_age_ms: None,
                native_preview_main_last_skipped_scene_revision: None,
                native_preview_main_last_skipped_frame_scene_revision: None,
                native_preview_iosurface_import_live_count: Some(2),
                native_preview_iosurface_import_peak_count: Some(4),
                native_preview_iosurface_import_ceiling: Some(4),
                message: Some("Native preview is healthy.".to_string()),
                frame_polling_suppressed: true,
                source_pixels_present: true,
            },
        )
        .await;

        let duplicate = create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Screen,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let second_compositor = compositor_status(&state).await;
        let commands = take_native_preview_host_commands(&state).await;
        let stopped = destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(second_compositor.run_id, first_compositor.run_id);
        assert_eq!(second_compositor.width, 1280);
        assert_eq!(second_compositor.height, 720);
        assert_eq!(duplicate.started_at, first.started_at);
        assert_eq!(duplicate.source, PreviewSurfaceSource::Screen);
        assert_eq!(duplicate.width, 1280);
        assert_eq!(duplicate.height, 720);
        assert_eq!(duplicate.transport, PreviewTransport::NativeSurface);
        assert_eq!(duplicate.backing, PreviewSurfaceBacking::CaMetalLayer);
        assert_eq!(duplicate.presented_frame_id, Some(42));
        assert_eq!(duplicate.frames_rendered, 42);
        assert_eq!(
            duplicate.native_preview_iosurface_import_live_count,
            Some(2)
        );
        assert_eq!(
            duplicate.native_preview_iosurface_import_peak_count,
            Some(4)
        );
        assert_eq!(duplicate.native_preview_iosurface_import_ceiling, Some(4));
        assert_eq!(stopped.native_preview_iosurface_import_live_count, Some(0));
        assert_eq!(stopped.native_preview_iosurface_import_peak_count, Some(4));
        assert_eq!(stopped.native_preview_iosurface_import_ceiling, Some(4));
        assert_eq!(
            duplicate.message.as_deref(),
            Some("Native preview is healthy.")
        );
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].kind, NativePreviewHostCommandKind::UpdateBounds);
    }

    #[test]
    fn present_reports_rebroadcast_the_diagnostics_snapshot_at_most_every_interval() {
        let start = Instant::now();
        assert!(present_diagnostics_broadcast_due(None, start));
        assert!(!present_diagnostics_broadcast_due(
            Some(start),
            start + Duration::from_millis(250)
        ));
        assert!(present_diagnostics_broadcast_due(
            Some(start),
            start + Duration::from_millis(400)
        ));
        // Electron main reports every 250 ms, with a little timer jitter: every
        // second report broadcasts, none is skipped twice in a row.
        let mut last = None;
        let mut broadcasts = 0;
        for report in 0..40u64 {
            let at = start + Duration::from_millis(report * 250 + (report % 3) * 7);
            if present_diagnostics_broadcast_due(last, at) {
                last = Some(at);
                broadcasts += 1;
            }
        }
        assert_eq!(
            broadcasts, 20,
            "40 reports at 4 Hz broadcast 20 times, not 40"
        );
    }

    /// The probe measured `diagnostics.stats` at 60 of the 86 KiB/s on the
    /// WebSocket because every 250 ms present report rebroadcast the snapshot.
    /// The stored diagnostics must still follow every report.
    #[tokio::test]
    async fn back_to_back_present_reports_broadcast_diagnostics_once_and_store_both() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        take_native_preview_host_commands(&state).await;
        // The create above may have broadcast; count from here, with the
        // interval clear so the first report is due whatever came before.
        let mut events = state.events.subscribe();
        state
            .preview_metrics
            .lock()
            .await
            .last_present_diagnostics_broadcast_at = None;

        let mut first = native_presenter_report(1);
        first.present_fps = Some(59.0);
        update_preview_surface_present(&state, first).await;
        let mut second = native_presenter_report(1);
        second.present_fps = Some(31.0);
        update_preview_surface_present(&state, second).await;

        let mut diagnostics_events = Vec::new();
        let mut surface_status_events = 0;
        while let Ok(event) = events.try_recv() {
            match event.event.as_str() {
                "diagnostics.stats" => diagnostics_events.push(event.payload),
                "preview.surface.status" => surface_status_events += 1,
                _ => {}
            }
        }
        assert_eq!(
            diagnostics_events.len(),
            1,
            "the second report, inside the interval, must not rebroadcast the snapshot"
        );
        assert_eq!(diagnostics_events[0]["previewPresentFps"], 59.0);
        // The status event is small and every report still publishes it.
        assert_eq!(surface_status_events, 2);
        // The stored diagnostics follow the later report, so a request reads it.
        let stored = state.diagnostics.lock().await.clone();
        assert_eq!(stored.preview_present_fps, Some(31.0));
    }

    fn native_presenter_report(live_count: u64) -> PreviewSurfacePresentParams {
        PreviewSurfacePresentParams {
            transport: Some(PreviewTransport::NativeSurface),
            backing: Some(PreviewSurfaceBacking::CaMetalLayer),
            presented_frame_id: Some(42),
            compositor_frame_lag: Some(0),
            dropped_frames: 0,
            input_to_present_latency_ms: Some(18),
            input_to_present_latency_p50_ms: Some(17),
            input_to_present_latency_p95_ms: Some(20),
            input_to_present_latency_p99_ms: Some(23),
            present_fps: Some(60.0),
            interval_p95_ms: Some(17.0),
            interval_p99_ms: Some(18.0),
            native_preview_main_scene_mismatch_count: None,
            native_preview_main_scene_mismatch_age_ms: None,
            native_preview_main_last_skipped_scene_revision: None,
            native_preview_main_last_skipped_frame_scene_revision: None,
            native_preview_iosurface_import_live_count: Some(live_count),
            native_preview_iosurface_import_peak_count: Some(3),
            native_preview_iosurface_import_ceiling: Some(3),
            message: Some(
                "In-process CAMetalLayer preview is presenting compositor output.".to_string(),
            ),
            frame_polling_suppressed: true,
            source_pixels_present: true,
        }
    }

    /// Main's 250 ms present report can still be in flight when the backend
    /// destroys the surface (the capture-decay soak destroys backend-first and
    /// drains main's destroy afterwards; the renderer's teardown sends the two
    /// requests over different sockets). The report describes a presenter that
    /// no longer exists, so it must not resurrect the pre-destroy state over
    /// the stopped status: on 2026-10-31 the 60-minute soak's teardown read
    /// "presenting compositor output" with 3 retained IOSurface imports for
    /// the whole 10 s release window because exactly that happened.
    #[tokio::test]
    async fn present_report_after_destroy_leaves_the_stopped_status_alone() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        take_native_preview_host_commands(&state).await;
        let live = update_preview_surface_present(&state, native_presenter_report(3)).await;
        assert_eq!(live.state, PreviewSurfaceState::Live);
        assert_eq!(live.native_preview_iosurface_import_live_count, Some(3));

        let stopped = destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
        assert_eq!(stopped.state, PreviewSurfaceState::Stopped);
        assert_eq!(stopped.native_preview_iosurface_import_live_count, Some(0));

        // The late report: main has not drained the destroy host command yet.
        let late = update_preview_surface_present(&state, native_presenter_report(3)).await;
        assert_eq!(late.state, PreviewSurfaceState::Stopped);
        assert_eq!(late.native_preview_iosurface_import_live_count, Some(0));
        assert_eq!(late.native_preview_iosurface_import_peak_count, Some(3));
        assert_eq!(late.native_preview_iosurface_import_ceiling, Some(3));
        assert_eq!(late.transport, PreviewTransport::Unavailable);
        assert_eq!(late.backing, PreviewSurfaceBacking::None);
        assert!(!late.frame_polling_suppressed);
        assert!(!late.source_pixels_present);
        assert_eq!(late.presented_frame_id, None);
        assert_eq!(
            late.message.as_deref(),
            Some("Native preview surface stopped.")
        );
        assert_eq!(preview_surface_status(&state).await, late);

        let diagnostics = state.diagnostics.lock().await.clone();
        assert_eq!(
            diagnostics.native_preview_iosurface_import_live_count,
            Some(0)
        );
        assert_eq!(diagnostics.preview_transport, PreviewTransport::Unavailable);
        assert_eq!(
            diagnostics.preview_surface_backing,
            PreviewSurfaceBacking::None
        );
        assert!(!diagnostics.preview_frame_polling_suppressed);
    }

    #[tokio::test]
    async fn duplicate_create_restarts_compositor_when_target_fps_changes() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        take_native_preview_host_commands(&state).await;
        let first_compositor = compositor_status(&state).await;

        let duplicate = create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 30,
                source: PreviewSurfaceSource::Screen,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let second_compositor = compositor_status(&state).await;
        let commands = take_native_preview_host_commands(&state).await;
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_ne!(second_compositor.run_id, first_compositor.run_id);
        assert_eq!(second_compositor.target_fps, 30);
        assert_eq!(duplicate.target_fps, 30);
        assert_eq!(
            commands
                .iter()
                .map(|command| command.kind)
                .collect::<Vec<_>>(),
            vec![
                NativePreviewHostCommandKind::Destroy,
                NativePreviewHostCommandKind::Create,
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_duplicate_creates_publish_one_host_create() {
        const REQUEST_COUNT: usize = 8;

        let state = test_state();
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(REQUEST_COUNT + 1));
        let mut requests = Vec::with_capacity(REQUEST_COUNT);
        for _ in 0..REQUEST_COUNT {
            let state = state.clone();
            let barrier = barrier.clone();
            requests.push(tokio::spawn(async move {
                barrier.wait().await;
                create_preview_surface(
                    state,
                    PreviewSurfaceCreateParams {
                        bounds: bounds(800.0, 450.0),
                        target_fps: 60,
                        source: PreviewSurfaceSource::Synthetic,
                        client_surface: None,
                    },
                )
                .await
                .expect("preview surface lifecycle available")
            }));
        }
        barrier.wait().await;

        for request in requests {
            let status = request.await.expect("concurrent create task should finish");
            assert_eq!(status.state, PreviewSurfaceState::Live);
        }

        let compositor = compositor_status(&state).await;
        let commands = take_native_preview_host_commands(&state).await;
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(compositor.state, CompositorState::Live);
        assert_eq!(
            commands
                .iter()
                .filter(|command| command.kind == NativePreviewHostCommandKind::Create)
                .count(),
            1
        );
        assert_eq!(
            commands
                .iter()
                .filter(|command| command.kind == NativePreviewHostCommandKind::Destroy)
                .count(),
            0
        );
        assert_eq!(
            commands
                .iter()
                .filter(|command| command.kind == NativePreviewHostCommandKind::UpdateBounds)
                .count(),
            REQUEST_COUNT - 1
        );
    }

    #[tokio::test]
    async fn update_bounds_preserves_running_surface() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let status = update_preview_surface_bounds(
            &state,
            PreviewSurfaceBoundsParams {
                bounds: bounds(640.0, 360.0),
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let resize_count = state.diagnostics.lock().await.preview_surface_resize_count;
        let surface = state.preview_surface.lock().await;
        let last_command_kind = surface.native_host.last_command_kind();
        let drawable_size = surface
            .native_host
            .bounds()
            .map(|bounds| bounds.drawable_size());
        drop(surface);
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(status.state, PreviewSurfaceState::Live);
        assert_eq!(status.width, 1280);
        assert_eq!(status.height, 720);
        assert_eq!(resize_count, 1);
        assert_eq!(
            last_command_kind,
            Some(NativePreviewHostCommandKind::UpdateBounds)
        );
        assert_eq!(drawable_size, Some((1280.0, 720.0)));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn d3d11_suspend_and_restore_progress_while_bounds_reconcile_is_blocked() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let (gate, release) = ReconcileGate::new();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let update_state = state.clone();
        let update = tokio::spawn(async move {
            let mut entered_tx = Some(entered_tx);
            update_preview_surface_bounds_with_reconcile_hook(
                &update_state,
                PreviewSurfaceBoundsParams {
                    bounds: bounds(800.0, 450.0),
                },
                move |point| {
                    if !matches!(point, PreviewCompositorReconcilePoint::BeforeResize { .. }) {
                        return;
                    }
                    if let Some(entered_tx) = entered_tx.take() {
                        let _ = entered_tx.send(());
                    }
                    gate.park("bounds reconcile before resize");
                },
            )
            .await
        });
        within_gate_timeout("bounds update reaching its resize gate", entered_rx)
            .await
            .expect("bounds update reached external compositor reconcile");

        let suspension = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            suspend_preview_compositor_for_d3d11(&state, 91),
        )
        .await;
        let restored = match suspension {
            Ok(Some(suspension)) => {
                tokio::time::timeout(std::time::Duration::from_secs(3), suspension.restore())
                    .await
                    .is_ok()
            }
            _ => false,
        };

        release.open();
        within_gate_timeout("released bounds update finishing", update)
            .await
            .expect("bounds update task joined")
            .expect("bounds update completed");

        assert!(
            restored,
            "D3D11 finalization and preview restore must not wait behind slow bounds reconcile"
        );
        assert!(compositor_status(&state).await.run_id.is_some());
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn blocked_destroy_cleanup_converges_a_newer_create_and_returns_current_status() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let (blocked_gate, release) = ReconcileGate::new();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let destroy_state = state.clone();
        let destroy = tokio::spawn(async move {
            let mut entered_tx = Some(entered_tx);
            destroy_preview_surface_with_reconcile_hook(&destroy_state, move |point| {
                if !matches!(point, PreviewCompositorReconcilePoint::BeforeStop { .. }) {
                    return;
                }
                let Some(entered_tx) = entered_tx.take() else {
                    return;
                };
                let _ = entered_tx.send(());
                blocked_gate.park("destroy before exact-run stop");
            })
            .await
        });
        within_gate_timeout("destroy reaching its stop gate", entered_rx)
            .await
            .expect("destroy reached exact-run compositor cleanup");

        let recreated = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            create_preview_surface(
                state.clone(),
                PreviewSurfaceCreateParams {
                    bounds: bounds(800.0, 450.0),
                    target_fps: 60,
                    source: PreviewSurfaceSource::Screen,
                    client_surface: None,
                },
            ),
        )
        .await
        .expect("new create must help drain old cleanup")
        .expect("preview surface lifecycle available");
        assert_eq!(recreated.state, PreviewSurfaceState::Live);
        assert_eq!((recreated.width, recreated.height), (1600, 900));

        release.open();
        let superseded_destroy = within_gate_timeout("released destroy finishing", destroy)
            .await
            .expect("destroy task joined")
            .expect("preview surface lifecycle available");
        assert_eq!(superseded_destroy.state, PreviewSurfaceState::Live);
        assert_eq!(
            (superseded_destroy.width, superseded_destroy.height),
            (1600, 900)
        );

        let compositor = compositor_status(&state).await;
        let surface = state.preview_surface.lock().await;
        assert_eq!(surface.status.state, PreviewSurfaceState::Live);
        assert_eq!(surface.run_id, compositor.run_id);
        assert!(
            surface.run_id.is_some(),
            "a live idle surface must own a run"
        );
        assert!(surface.retiring_run_ids.is_empty());
        drop(surface);
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn superseded_destroy_cannot_reset_newer_live_preview_diagnostics() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let (blocked_gate, release) = ReconcileGate::new();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let destroy_state = state.clone();
        let destroy = tokio::spawn(async move {
            let mut entered_tx = Some(entered_tx);
            destroy_preview_surface_with_reconcile_hook(&destroy_state, move |point| {
                if !matches!(
                    point,
                    PreviewCompositorReconcilePoint::BeforeDestroyDiagnostics { .. }
                ) {
                    return;
                }
                let Some(entered_tx) = entered_tx.take() else {
                    return;
                };
                let _ = entered_tx.send(());
                blocked_gate.park("destroy before its diagnostics publication");
            })
            .await
        });
        within_gate_timeout("destroy reaching its diagnostics gate", entered_rx)
            .await
            .expect("destroy reached its diagnostics publication fence");

        let recreated = within_gate_timeout(
            "newer create beside a parked destroy",
            create_preview_surface(
                state.clone(),
                PreviewSurfaceCreateParams {
                    bounds: bounds(800.0, 450.0),
                    target_fps: 60,
                    source: PreviewSurfaceSource::Screen,
                    client_surface: None,
                },
            ),
        )
        .await
        .expect("newer preview create succeeds");
        assert_eq!(recreated.state, PreviewSurfaceState::Live);
        {
            let mut diagnostics = state.diagnostics.lock().await;
            diagnostics.preview_transport = PreviewTransport::ElectronProofSurface;
            diagnostics.preview_target_fps = Some(60.0);
            diagnostics.preview_surface_backing = PreviewSurfaceBacking::ElectronBrowserWindow;
            diagnostics.preview_source_pixels_present = true;
            diagnostics.bottleneck = DiagnosticBottleneck::Preview;
        }

        release.open();
        let stale_reply = within_gate_timeout("released destroy finishing", destroy)
            .await
            .expect("destroy task joined")
            .expect("preview surface lifecycle available");
        assert_eq!(stale_reply.state, PreviewSurfaceState::Live);
        let diagnostics = state.diagnostics.lock().await;
        assert_eq!(
            diagnostics.preview_transport,
            PreviewTransport::ElectronProofSurface
        );
        assert_eq!(diagnostics.preview_target_fps, Some(60.0));
        assert_eq!(
            diagnostics.preview_surface_backing,
            PreviewSurfaceBacking::ElectronBrowserWindow
        );
        assert!(diagnostics.preview_source_pixels_present);
        assert_eq!(diagnostics.bottleneck, DiagnosticBottleneck::Preview);
        drop(diagnostics);

        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn timed_out_preview_retirement_blocks_overlap_then_auto_heals() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let stubborn = replace_current_compositor_worker_with_non_stopping_for_test(&state).await;

        let stopped = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            destroy_preview_surface(&state),
        )
        .await
        .expect("destroy returns after one bounded exact-run stop attempt")
        .expect("preview surface lifecycle available");
        assert_eq!(stopped.state, PreviewSurfaceState::Stopped);
        assert_eq!(
            compositor_status(&state).await.run_id.as_deref(),
            Some(stubborn.run_id.as_str()),
            "a timed-out worker remains the sole global compositor owner"
        );
        {
            let surface = state.preview_surface.lock().await;
            assert!(surface.run_id.is_none());
            assert_eq!(surface.retiring_run_ids, vec![stubborn.run_id.clone()]);
        }

        let recreated = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            create_preview_surface(
                state.clone(),
                PreviewSurfaceCreateParams {
                    bounds: bounds(800.0, 450.0),
                    target_fps: 60,
                    source: PreviewSurfaceSource::Screen,
                    client_surface: None,
                },
            ),
        )
        .await
        .expect("a successor returns without stacking an unbounded stop wait")
        .expect("preview surface lifecycle available");
        assert_eq!(recreated.state, PreviewSurfaceState::Live);
        assert_eq!(
            compositor_status(&state).await.run_id.as_deref(),
            Some(stubborn.run_id.as_str()),
            "the live intent cannot start an overlapping replacement"
        );
        assert!(state.preview_surface.lock().await.run_id.is_none());

        stubborn.release();
        tokio::time::timeout(std::time::Duration::from_secs(4), async {
            loop {
                let compositor = compositor_status(&state).await;
                let surface = state.preview_surface.lock().await;
                let converged = compositor.state == CompositorState::Live
                    && compositor.run_id.is_some()
                    && compositor.run_id.as_deref() != Some(stubborn.run_id.as_str())
                    && surface.run_id == compositor.run_id
                    && surface.retiring_run_ids.is_empty();
                drop(surface);
                if converged {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("process-owned retirement retry restores the latest live intent");

        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn blocked_old_bounds_never_resize_after_a_newer_revision() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let (blocked_gate, release) = ReconcileGate::new();
        let points = Arc::new(StdMutex::new(Vec::new()));
        let captured_points = points.clone();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let update_state = state.clone();
        let old_update = tokio::spawn(async move {
            let mut entered_tx = Some(entered_tx);
            update_preview_surface_bounds_with_reconcile_hook(
                &update_state,
                PreviewSurfaceBoundsParams {
                    bounds: bounds(700.0, 400.0),
                },
                move |point| {
                    captured_points.lock().unwrap().push(point.clone());
                    let PreviewCompositorReconcilePoint::BeforeResize {
                        lifecycle_revision, ..
                    } = point
                    else {
                        return;
                    };
                    let Some(entered_tx) = entered_tx.take() else {
                        return;
                    };
                    let _ = entered_tx.send(lifecycle_revision);
                    blocked_gate.park("old bounds before resize");
                },
            )
            .await
        });
        let old_revision = within_gate_timeout("old bounds reaching its resize gate", entered_rx)
            .await
            .expect("old bounds update reached its resize gate");

        let latest = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            update_preview_surface_bounds(
                &state,
                PreviewSurfaceBoundsParams {
                    bounds: bounds(900.0, 500.0),
                },
            ),
        )
        .await
        .expect("new bounds must not wait behind old external work")
        .expect("preview surface lifecycle available");
        assert_eq!((latest.width, latest.height), (1800, 1000));

        release.open();
        let superseded = within_gate_timeout("released old bounds finishing", old_update)
            .await
            .expect("old bounds task joined")
            .expect("preview surface lifecycle available");
        assert_eq!((superseded.width, superseded.height), (1800, 1000));
        assert!(
            !points.lock().unwrap().iter().any(|point| matches!(
                point,
                PreviewCompositorReconcilePoint::AfterResize {
                    lifecycle_revision,
                    ..
                } if *lifecycle_revision == old_revision
            )),
            "the superseded revision must be rejected before resize"
        );

        let compositor = compositor_status(&state).await;
        assert_eq!((compositor.width, compositor.height), (1800, 1000));
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn superseded_bounds_reply_and_event_never_publish_captured_old_status() {
        let state = test_state_with_event_capacity(256);
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let mut events = state.events.subscribe();

        let (blocked_gate, release) = ReconcileGate::new();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let old_state = state.clone();
        let old_update = tokio::spawn(async move {
            let mut entered_tx = Some(entered_tx);
            update_preview_surface_bounds_with_reconcile_hook(
                &old_state,
                PreviewSurfaceBoundsParams {
                    bounds: bounds(700.0, 400.0),
                },
                move |point| {
                    if !matches!(point, PreviewCompositorReconcilePoint::BeforeResize { .. }) {
                        return;
                    }
                    let Some(entered_tx) = entered_tx.take() else {
                        return;
                    };
                    let _ = entered_tx.send(());
                    blocked_gate.park("old bounds before resize");
                },
            )
            .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(3), entered_rx)
            .await
            .expect("old bounds update must reach its resize gate promptly")
            .expect("old bounds update reached its resize gate");

        let latest = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            update_preview_surface_bounds(
                &state,
                PreviewSurfaceBoundsParams {
                    bounds: bounds(960.0, 540.0),
                },
            ),
        )
        .await;
        release.open();
        let old_reply = tokio::time::timeout(std::time::Duration::from_secs(3), old_update)
            .await
            .expect("released old bounds task must finish promptly")
            .expect("old bounds task joined")
            .expect("preview surface lifecycle available");
        let latest = latest
            .expect("new bounds must not wait behind old external work")
            .expect("preview surface lifecycle available");
        assert_eq!((latest.width, latest.height), (1920, 1080));
        assert_eq!((old_reply.width, old_reply.height), (1920, 1080));

        let mut surface_events = Vec::new();
        while let Ok(event) = events.try_recv() {
            if event.event == "preview.surface.status" {
                surface_events.push(
                    serde_json::from_value::<PreviewSurfaceStatus>(event.payload)
                        .expect("preview status event payload"),
                );
            }
        }
        assert!(!surface_events.is_empty());
        assert!(
            surface_events
                .iter()
                .all(|status| (status.width, status.height) == (1920, 1080)),
            "no late event may publish the superseded 1400x800 status: {surface_events:?}"
        );
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn globally_started_preview_is_adopted_when_newer_bounds_win_before_slot_install() {
        let state = test_state();
        let (blocked_gate, release) = ReconcileGate::new();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let create_state = state.clone();
        let create = tokio::spawn(async move {
            let mut entered_tx = Some(entered_tx);
            create_preview_surface_with_reconcile_hook(
                create_state,
                PreviewSurfaceCreateParams {
                    bounds: bounds(640.0, 360.0),
                    target_fps: 60,
                    source: PreviewSurfaceSource::Synthetic,
                    client_surface: None,
                },
                move |point| {
                    let PreviewCompositorReconcilePoint::AfterStartBeforeAdopt { run_id, .. } =
                        point
                    else {
                        return;
                    };
                    let Some(entered_tx) = entered_tx.take() else {
                        return;
                    };
                    let _ = entered_tx.send(run_id);
                    blocked_gate.park("create after start, before adoption");
                },
            )
            .await
        });
        let globally_started_run =
            within_gate_timeout("create reaching its adoption gate", entered_rx)
                .await
                .expect("preview start published globally before slot adoption");
        assert_eq!(
            compositor_status(&state).await.run_id.as_deref(),
            Some(globally_started_run.as_str())
        );
        {
            let surface = state.preview_surface.lock().await;
            assert_eq!(surface.status.state, PreviewSurfaceState::Live);
            assert!(surface.run_id.is_none());
        }

        let latest = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            update_preview_surface_bounds(
                &state,
                PreviewSurfaceBoundsParams {
                    bounds: bounds(800.0, 450.0),
                },
            ),
        )
        .await
        .expect("new bounds reconciler must adopt the globally installed run")
        .expect("preview surface lifecycle available");
        assert_eq!((latest.width, latest.height), (1600, 900));

        release.open();
        let old_create_reply = within_gate_timeout("released create finishing", create)
            .await
            .expect("create task joined")
            .expect("preview surface lifecycle available");
        assert_eq!(
            (old_create_reply.width, old_create_reply.height),
            (1600, 900)
        );

        let compositor = compositor_status(&state).await;
        let surface = state.preview_surface.lock().await;
        assert_eq!(
            surface.run_id.as_deref(),
            Some(globally_started_run.as_str())
        );
        assert_eq!(surface.run_id, compositor.run_id);
        assert_eq!((compositor.width, compositor.height), (1600, 900));
        drop(surface);
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn d3d11_restore_started_run_can_be_adopted_by_newer_bounds() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let mut suspension = suspend_preview_compositor_for_d3d11(&state, 51)
            .await
            .expect("live preview owns a suspendable compositor");
        suspension.restored = true;
        drop(suspension);

        let (blocked_gate, release) = ReconcileGate::new();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let restore_state = state.clone();
        let restore = tokio::spawn(async move {
            let mut entered_tx = Some(entered_tx);
            restore_suspended_preview_compositor_on_reservation_with_hook(
                &restore_state,
                51,
                move |point| {
                    let PreviewCompositorReconcilePoint::AfterStartBeforeAdopt { run_id, .. } =
                        point
                    else {
                        return;
                    };
                    let Some(entered_tx) = entered_tx.take() else {
                        return;
                    };
                    let _ = entered_tx.send(run_id);
                    blocked_gate.park("restore after start, before adoption");
                },
            )
            .await
        });
        let restore_started_run =
            within_gate_timeout("restore reaching its adoption gate", entered_rx)
                .await
                .expect("D3D11 restore published a global preview run before slot adoption");

        let updated = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            update_preview_surface_bounds(
                &state,
                PreviewSurfaceBoundsParams {
                    bounds: bounds(800.0, 450.0),
                },
            ),
        )
        .await
        .expect("newer bounds adopts the globally started restore run")
        .expect("preview surface lifecycle available");
        assert_eq!((updated.width, updated.height), (1600, 900));
        assert_eq!(
            state.preview_surface.lock().await.run_id.as_deref(),
            Some(restore_started_run.as_str())
        );

        release.open();
        within_gate_timeout("released restore finishing", restore)
            .await
            .expect("restore task joined")
            .expect("the adopted restore run satisfies the reservation");
        assert_eq!(
            compositor_status(&state).await.run_id.as_deref(),
            Some(restore_started_run.as_str()),
            "the older restore continuation must not stop a run adopted by newer bounds"
        );
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_destroy_retires_a_d3d11_restore_started_before_adoption() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let mut suspension = suspend_preview_compositor_for_d3d11(&state, 52)
            .await
            .expect("live preview owns a suspendable compositor");
        suspension.restored = true;
        drop(suspension);

        let (blocked_gate, release) = ReconcileGate::new();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let restore_state = state.clone();
        let restore = tokio::spawn(async move {
            let mut entered_tx = Some(entered_tx);
            restore_suspended_preview_compositor_on_reservation_with_hook(
                &restore_state,
                52,
                move |point| {
                    if !matches!(
                        point,
                        PreviewCompositorReconcilePoint::AfterStartBeforeAdopt { .. }
                    ) {
                        return;
                    }
                    let Some(entered_tx) = entered_tx.take() else {
                        return;
                    };
                    let _ = entered_tx.send(());
                    blocked_gate.park("restore after start, before adoption");
                },
            )
            .await
        });
        within_gate_timeout("restore reaching its adoption gate", entered_rx)
            .await
            .expect("D3D11 restore reached its pre-adoption gap");

        let stopped = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            destroy_preview_surface(&state),
        )
        .await
        .expect("destroy can retire the unadopted global restore run")
        .expect("preview surface lifecycle available");
        assert_eq!(stopped.state, PreviewSurfaceState::Stopped);
        assert!(compositor_status(&state).await.run_id.is_none());

        release.open();
        assert_eq!(
            within_gate_timeout("released restore finishing", restore)
                .await
                .expect("restore task joined"),
            Err(PreviewCompositorRestoreSkip::SurfaceChanged)
        );
        assert!(compositor_status(&state).await.run_id.is_none());
        let surface = state.preview_surface.lock().await;
        assert_eq!(surface.status.state, PreviewSurfaceState::Stopped);
        assert!(surface.run_id.is_none());
        assert!(surface.retiring_run_ids.is_empty());
    }

    #[tokio::test]
    async fn d3d11_preview_suspension_restores_only_its_live_surface() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let original_run = compositor_status(&state).await.run_id.unwrap();

        let suspension = suspend_preview_compositor_for_d3d11(&state, 11)
            .await
            .expect("live preview owns a suspendable compositor");
        assert!(compositor_status(&state).await.run_id.is_none());
        assert!(state.preview_surface.lock().await.run_id.is_none());

        suspension.restore().await;
        let restored_run = compositor_status(&state).await.run_id.unwrap();
        assert_ne!(restored_run, original_run);
        assert_eq!(
            state.preview_surface.lock().await.run_id.as_deref(),
            Some(restored_run.as_str())
        );
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test]
    async fn d3d11_preview_restore_never_replaces_a_newer_compositor_run() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let suspension = suspend_preview_compositor_for_d3d11(&state, 11)
            .await
            .expect("live preview owns a suspendable compositor");
        let newer = start_synthetic_compositor(
            state.clone(),
            CompositorStartParams {
                benchmark: false,
                target_fps: 30,
                width: 640,
                height: 360,
                frame_consumer: CompositorFrameConsumer::RawYuvEncoder,
                stream_output: None,
                source_iso_output: None,
                caption_overlay_on_primary: false,
                caption_overlay_on_aux: false,
                highlight_overlay_on_primary: false,
                highlight_overlay_on_aux: false,
                buddy_overlay_on_primary: false,
                buddy_overlay_on_aux: false,
                chat_overlay_on_primary: false,
                chat_overlay_on_aux: false,
                replay_only: false,
                highlight_overlay_on_program: false,
                buddy_overlay_on_program: false,
                chat_overlay_on_program: false,
            },
        )
        .await;

        suspension.restore().await;
        assert_eq!(compositor_status(&state).await.run_id, newer.run_id);
        assert!(state.preview_surface.lock().await.run_id.is_none());
        stop_compositor(&state).await;
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test]
    async fn newer_d3d11_generation_supersedes_suspended_preview_restoration() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let retired = suspend_preview_compositor_for_d3d11(&state, 21)
            .await
            .expect("the first D3D11 generation suspends CPU preview");
        let current = suspend_preview_compositor_for_d3d11(&state, 22)
            .await
            .expect("a newer D3D11 generation supersedes the reservation");
        assert!(compositor_status(&state).await.run_id.is_none());

        retired.restore().await;
        assert!(compositor_status(&state).await.run_id.is_none());
        assert_eq!(
            state
                .preview_surface
                .lock()
                .await
                .d3d11_compositor_suspension
                .as_ref()
                .map(|reservation| reservation.media_generation),
            Some(22)
        );

        current.restore().await;
        let restored_run = compositor_status(&state).await.run_id.unwrap();
        assert_eq!(
            state.preview_surface.lock().await.run_id.as_deref(),
            Some(restored_run.as_str())
        );
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test]
    async fn lost_d3d11_reservation_still_restores_a_live_preview_surface() {
        // Windows tester: after stop the preview surface sat with no producer
        // because the restore's early return was silent. A lost reservation
        // must now be reported AND the live, idle surface must get a
        // compositor anyway.
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let suspension = suspend_preview_compositor_for_d3d11(&state, 31)
            .await
            .expect("live preview owns a suspendable compositor");
        assert!(compositor_status(&state).await.run_id.is_none());
        // Simulate the reservation being cleared underneath the suspension.
        state
            .preview_surface
            .lock()
            .await
            .d3d11_compositor_suspension = None;

        suspension.restore().await;

        let restored_run = compositor_status(&state)
            .await
            .run_id
            .expect("fallback starts a compositor for the live surface");
        assert_eq!(
            state.preview_surface.lock().await.run_id.as_deref(),
            Some(restored_run.as_str())
        );
        let logs = state.recent_logs(50);
        assert!(
            logs.iter().any(|log| log.level == "warn"
                && log
                    .message
                    .contains("no suspension reservation exists any more")),
            "skip reason must be logged: {logs:?}"
        );
        assert!(
            logs.iter().any(|log| log.level == "info"
                && log
                    .message
                    .contains("Started a replacement CPU preview compositor")),
            "fallback start must be logged: {logs:?}"
        );
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    async fn live_test_surface(state: &AppState) {
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
    }

    /// What the app does by itself once a take ended: its Preview commits the
    /// Studio's scene again.
    async fn commit_the_studio_scene_again(state: &AppState) {
        let sources = crate::protocol::SourceSelection {
            screen_id: None,
            window_id: None,
            camera_id: None,
            microphone_id: None,
            test_pattern: true,
        };
        crate::live_layout::commit_idle_scene_with_layout(
            state,
            &crate::scene::default_scene(),
            crate::protocol::default_layout_settings(),
            None,
            &sources,
        )
        .await
        .expect("the idle scene commits");
    }

    /// The live surface's own run, producing frames for the Preview.
    async fn wait_for_the_idle_preview(state: &AppState) {
        let running = async {
            loop {
                let compositor = compositor_status(state).await;
                let surface_run_id = state.preview_surface.lock().await.run_id.clone();
                if surface_run_id.is_some()
                    && surface_run_id == compositor.run_id
                    && compositor.state == CompositorState::Live
                    && compositor.frame_pipeline.consumer.as_deref() == Some("native-preview")
                    && compositor.frames_rendered > 0
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), running)
            .await
            .expect("the idle Preview's compositor runs again");
    }

    fn assert_no_restore_warning(state: &AppState) {
        let logs = state.recent_logs(50);
        assert!(
            !logs.iter().any(|log| log.level == "warn"
                && (log.message.contains("was not restored on its reservation")
                    || log.message.contains("no proven live compositor"))),
            "a restore that only waits for the capture is no warning: {logs:?}"
        );
    }

    /// W104: at the end of a Windows D3D11 take the monitor restores the
    /// Preview while the take still holds its capture permit. With Clips off
    /// no session follows, and nothing started the Preview's compositor again.
    #[tokio::test]
    async fn the_idle_preview_runs_again_once_a_d3d11_take_lets_go_of_the_capture() {
        let state = test_state();
        live_test_surface(&state).await;
        let take = state.ffmpeg_work.begin_capture_when_available().await;
        let suspension = suspend_preview_compositor_for_d3d11(&state, 61)
            .await
            .expect("live preview owns a suspendable compositor");

        // The Windows monitor's order: restore, then the take is dropped.
        suspension.restore().await;
        assert!(
            compositor_status(&state).await.run_id.is_none(),
            "the take still owns the compositor"
        );
        drop(take);
        commit_the_studio_scene_again(&state).await;

        wait_for_the_idle_preview(&state).await;
        assert_no_restore_warning(&state);
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    async fn assert_no_cpu_compositor(state: &AppState, when: &str) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            compositor_status(state).await.run_id.is_none(),
            "the D3D11 session draws the Preview alone {when}"
        );
    }

    /// The Clips ring that follows a take draws the Preview itself: the CPU
    /// compositor stays out until the ring ends, a resize included.
    #[tokio::test]
    async fn the_idle_preview_waits_for_a_clips_ring_that_follows_the_take() {
        let state = test_state();
        live_test_surface(&state).await;
        let take = state.ffmpeg_work.begin_capture_when_available().await;
        let suspension = suspend_preview_compositor_for_d3d11(&state, 63)
            .await
            .expect("live preview owns a suspendable compositor");
        suspension.restore().await;
        // The ring starts before the ended take lets go of the capture.
        let ring_permit = state.ffmpeg_work.begin_light_capture_when_available().await;
        let ring = suspend_preview_compositor_for_d3d11(&state, 64)
            .await
            .expect("the ring claims the Preview, with no run to suspend");
        drop(take);
        assert_no_cpu_compositor(&state, "after the take").await;
        update_preview_surface_bounds(
            &state,
            PreviewSurfaceBoundsParams {
                bounds: bounds(800.0, 450.0),
            },
        )
        .await
        .expect("preview surface lifecycle available");
        assert_no_cpu_compositor(&state, "after a resize").await;

        ring.restore().await;
        drop(ring_permit);
        wait_for_the_idle_preview(&state).await;
        assert_no_restore_warning(&state);
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    /// A Preview opened, closed and opened again while a Clips ring runs.
    #[tokio::test]
    async fn a_preview_opened_during_a_clips_ring_starts_no_second_compositor() {
        let state = test_state();
        let ring_permit = state.ffmpeg_work.begin_light_capture_when_available().await;
        let ring = suspend_preview_compositor_for_d3d11(&state, 65)
            .await
            .expect("the ring claims a Preview that is still closed");
        live_test_surface(&state).await;
        assert_no_cpu_compositor(&state, "when the Preview opens").await;
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
        live_test_surface(&state).await;
        assert_no_cpu_compositor(&state, "when it opens again").await;

        ring.restore().await;
        drop(ring_permit);
        wait_for_the_idle_preview(&state).await;
        assert_no_restore_warning(&state);
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    /// The Preview was opened again during a take, and the next session
    /// claimed it with no run to suspend: the take's restore is a handover.
    #[tokio::test]
    async fn an_older_restore_leaves_a_newer_claim_alone_and_warns_of_nothing() {
        let state = test_state();
        live_test_surface(&state).await;
        let older = suspend_preview_compositor_for_d3d11(&state, 71)
            .await
            .expect("live preview owns a suspendable compositor");
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
        live_test_surface(&state).await;
        let newer = suspend_preview_compositor_for_d3d11(&state, 72)
            .await
            .expect("the next session claims the Preview");

        older.restore().await;
        assert_no_cpu_compositor(&state, "after the older restore").await;
        assert_eq!(
            state.preview_surface.lock().await.d3d11_preview_generation,
            Some(72)
        );
        assert_no_restore_warning(&state);

        newer.restore().await;
        wait_for_the_idle_preview(&state).await;
        assert_no_restore_warning(&state);
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test]
    async fn a_claim_during_a_restore_is_named_as_the_newer_generation() {
        let state = test_state();
        live_test_surface(&state).await;
        let mut older = suspend_preview_compositor_for_d3d11(&state, 73)
            .await
            .expect("live preview owns a suspendable compositor");
        older.restored = true; // restored by hand below
        let claimed = state.clone();
        let restored =
            restore_suspended_preview_compositor_on_reservation_with_hook(&state, 73, |point| {
                if matches!(point, PreviewCompositorReconcilePoint::BeforeStart { .. }) {
                    claimed
                        .preview_surface
                        .try_lock()
                        .expect("no one holds the surface at this point")
                        .d3d11_preview_generation = Some(74);
                }
            })
            .await;
        assert_eq!(
            restored,
            Err(PreviewCompositorRestoreSkip::GenerationMismatch { reserved: 74 })
        );
        assert_no_cpu_compositor(&state, "after the claim").await;
    }

    /// The session claims the Preview while the idle run is starting, before
    /// the surface holds that run.
    #[tokio::test]
    async fn an_idle_run_that_started_under_a_d3d11_claim_is_stopped() {
        let state = test_state();
        let claimed = state.clone();
        create_preview_surface_with_reconcile_hook(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
            move |point| {
                if matches!(
                    point,
                    PreviewCompositorReconcilePoint::AfterStartBeforeAdopt { .. }
                ) {
                    claimed
                        .preview_surface
                        .try_lock()
                        .expect("no one holds the surface at this point")
                        .d3d11_preview_generation = Some(66);
                }
            },
        )
        .await
        .expect("preview surface lifecycle available");
        assert_no_cpu_compositor(&state, "after the start it overtook").await;
        let surface = state.preview_surface.lock().await;
        assert!(surface.run_id.is_none());
        assert!(surface.retiring_run_ids.is_empty());
    }

    /// A Preview opened during a take has no CPU run to restore.
    #[tokio::test]
    async fn a_preview_opened_during_a_take_runs_once_the_take_ends() {
        let state = test_state();
        let take = state.ffmpeg_work.begin_capture_when_available().await;
        let suspension = suspend_preview_compositor_for_d3d11(&state, 62).await;
        live_test_surface(&state).await;
        assert_no_cpu_compositor(&state, "during the take").await;
        if let Some(suspension) = suspension {
            suspension.restore().await;
        }
        drop(take);
        commit_the_studio_scene_again(&state).await;

        wait_for_the_idle_preview(&state).await;
        assert_no_restore_warning(&state);
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test]
    async fn stale_d3d11_reservation_on_a_destroyed_surface_does_not_start_a_compositor() {
        // The fallback is for a LIVE surface only: a destroyed surface must
        // stay without a compositor, and the skip is still reported.
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(640.0, 360.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let suspension = suspend_preview_compositor_for_d3d11(&state, 41)
            .await
            .expect("live preview owns a suspendable compositor");
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        suspension.restore().await;

        assert!(compositor_status(&state).await.run_id.is_none());
        assert!(state.preview_surface.lock().await.run_id.is_none());
        let logs = state.recent_logs(50);
        assert!(
            logs.iter()
                .any(|log| log.level == "warn" && log.message.contains("generation 41 ended")),
            "skip reason must be logged: {logs:?}"
        );
    }

    #[test]
    fn preview_compositor_restore_skip_codes_are_stable_and_distinct() {
        let skips = [
            PreviewCompositorRestoreSkip::NoReservation,
            PreviewCompositorRestoreSkip::GenerationMismatch { reserved: 9 },
            PreviewCompositorRestoreSkip::SurfaceChanged,
            PreviewCompositorRestoreSkip::CompositorBusy,
            PreviewCompositorRestoreSkip::NoRunId,
            PreviewCompositorRestoreSkip::SurfaceChangedDuringStart,
        ];
        let codes = skips.iter().map(|skip| skip.code()).collect::<Vec<_>>();
        let mut unique = codes.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), codes.len());
        assert!(
            codes
                .iter()
                .all(|code| code.starts_with("preview-compositor-restore-"))
        );
        assert_eq!(
            PreviewCompositorRestoreSkip::GenerationMismatch { reserved: 9 }.message(8),
            "Suspended CPU preview compositor was not restored on its reservation after Windows D3D11 generation 8 ended: D3D11 generation 9 owns the reservation now."
        );
    }

    #[test]
    fn d3d11_presenter_teardown_identity_requires_exact_nonzero_generations() {
        let presenter = crate::protocol::WindowsD3d11PresenterDiagnostics {
            media_generation: 31,
            preview_generation: Some(41),
            ..Default::default()
        };

        assert!(
            validate_windows_d3d11_presenter_teardown_identity(31, 41, Some(41), Some(&presenter))
                .is_ok()
        );
        assert!(
            validate_windows_d3d11_presenter_teardown_identity(0, 41, Some(41), Some(&presenter))
                .is_err()
        );
        assert!(
            validate_windows_d3d11_presenter_teardown_identity(31, 0, Some(41), Some(&presenter))
                .is_err()
        );
        assert!(
            validate_windows_d3d11_presenter_teardown_identity(31, 41, Some(40), Some(&presenter))
                .is_err()
        );
        assert!(
            validate_windows_d3d11_presenter_teardown_identity(30, 41, Some(41), Some(&presenter))
                .is_err()
        );
        assert!(
            validate_windows_d3d11_presenter_teardown_identity(31, 40, Some(40), Some(&presenter))
                .is_err()
        );
    }

    #[test]
    fn d3d11_presenter_update_requires_current_generation_and_configuration_authority() {
        let identity = validate_windows_d3d11_presenter_update_identity(31, Some(41), Some(41))
            .expect("exact nonzero identity is current");
        assert_eq!(identity, (31, 41));
        assert!(
            validate_windows_d3d11_presenter_configuration_authority(identity, Some(identity))
                .is_ok()
        );
        assert!(
            validate_windows_d3d11_presenter_configuration_authority(identity, Some((30, 41)))
                .is_err()
        );
        assert!(validate_windows_d3d11_presenter_configuration_authority(identity, None).is_err());
        assert!(validate_windows_d3d11_presenter_update_identity(0, Some(41), Some(41)).is_err());
        assert!(validate_windows_d3d11_presenter_update_identity(31, Some(0), Some(41)).is_err());
        assert!(validate_windows_d3d11_presenter_update_identity(31, Some(41), Some(42)).is_err());
    }

    #[tokio::test]
    async fn advancing_main_owned_generation_invalidates_old_canonical_presenter() {
        let state = test_state();
        {
            let mut surface = state.preview_surface.lock().await;
            surface.status.state = PreviewSurfaceState::Live;
            surface.status.transport = PreviewTransport::D3d11SharedTexture;
            surface.status.backing = PreviewSurfaceBacking::DirectcompositionSwapChain;
            surface.status.frame_polling_suppressed = true;
            surface.status.source_pixels_present = true;
            surface.main_owned_generation = Some(41);
            surface.d3d11_presenter_configuration = Some((31, 41));
            surface.status.windows_d3d11_presenter =
                Some(crate::protocol::WindowsD3d11PresenterDiagnostics {
                    media_generation: 31,
                    preview_generation: Some(41),
                    source_live: true,
                    first_present_succeeded: true,
                    ..Default::default()
                });
        }

        let params = MainOwnedPreviewSurfaceBoundsParams {
            bounds: MainOwnedPreviewSurfaceBounds {
                bounds: bounds(1280.0, 720.0),
                order_above_window_handle: None,
                physical_placement: None,
            },
            generation: 42,
        };
        #[cfg(target_os = "windows")]
        let status = {
            let mut surface = state.preview_surface.lock().await;
            apply_validated_main_owned_preview_surface_bounds(&mut surface, params)
        }
        .expect("a newer validated preview generation replaces the old one");
        #[cfg(not(target_os = "windows"))]
        let status = apply_main_owned_preview_surface_bounds(&state, params)
            .await
            .expect("a newer trusted preview generation replaces the old one");

        let presenter = status
            .windows_d3d11_presenter
            .expect("retired presenter diagnostics remain explicit");
        assert!(!presenter.source_live);
        assert!(!presenter.first_present_succeeded);
        assert_eq!(
            presenter.fallback_reason.as_deref(),
            Some("windows-d3d11-preview-generation-superseded")
        );
        assert_eq!(status.transport, PreviewTransport::ElectronProofSurface);
        assert_eq!(status.backing, PreviewSurfaceBacking::ElectronBrowserWindow);
        assert!(!status.frame_polling_suppressed);
        assert!(!status.source_pixels_present);
        assert_eq!(
            state
                .preview_surface
                .lock()
                .await
                .d3d11_presenter_configuration,
            None
        );
        // The non-Windows path exercises the complete reconciliation route,
        // which starts the Electron-proof fallback compositor. Retire it
        // explicitly so dropping this test's Tokio runtime can never wait on
        // a still-live blocking render worker.
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    #[tokio::test]
    async fn d3d11_presenter_teardown_rejects_stale_identity_without_emitting() {
        let state = test_state();
        let mut events = state.events.subscribe();
        let presenter = crate::protocol::WindowsD3d11PresenterDiagnostics {
            media_generation: 31,
            preview_generation: Some(41),
            source_live: true,
            first_present_succeeded: true,
            ..Default::default()
        };
        {
            let mut surface = state.preview_surface.lock().await;
            surface.status.state = PreviewSurfaceState::Live;
            surface.main_owned_generation = Some(41);
            surface.status.windows_d3d11_presenter = Some(presenter);
        }
        let before = state.preview_surface.lock().await.status.clone();

        let error =
            teardown_windows_d3d11_presenter_status(&state, 30, 41, "retired-media-generation")
                .await
                .unwrap_err();

        assert!(error.contains("stale Windows D3D11 presenter teardown"));
        assert_eq!(state.preview_surface.lock().await.status, before);
        assert!(matches!(
            events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }

    #[tokio::test]
    async fn d3d11_presenter_teardown_preserves_exact_nonzero_identity() {
        let state = test_state();
        {
            let mut surface = state.preview_surface.lock().await;
            surface.status.state = PreviewSurfaceState::Live;
            surface.main_owned_generation = Some(41);
            surface.d3d11_presenter_configuration = Some((31, 41));
            surface.status.windows_d3d11_presenter =
                Some(crate::protocol::WindowsD3d11PresenterDiagnostics {
                    media_generation: 31,
                    preview_generation: Some(41),
                    source_live: true,
                    first_present_succeeded: true,
                    ..Default::default()
                });
        }

        let status =
            teardown_windows_d3d11_presenter_status(&state, 31, 41, "exact-generation-stopped")
                .await
                .expect("the exact current presenter may be torn down");
        let diagnostics = status
            .windows_d3d11_presenter
            .expect("teardown preserves the presenter identity");

        assert_eq!(diagnostics.media_generation, 31);
        assert_eq!(diagnostics.preview_generation, Some(41));
        assert!(!diagnostics.source_live);
        assert!(!diagnostics.first_present_succeeded);
        assert_eq!(
            diagnostics.fallback_reason.as_deref(),
            Some("exact-generation-stopped")
        );
        assert_eq!(
            state
                .preview_surface
                .lock()
                .await
                .d3d11_presenter_configuration,
            None
        );
    }

    #[tokio::test]
    async fn destroyed_surface_rejects_late_exact_presenter_teardown() {
        let state = test_state();
        {
            let mut surface = state.preview_surface.lock().await;
            surface.status.state = PreviewSurfaceState::Live;
            surface.status.transport = PreviewTransport::D3d11SharedTexture;
            surface.status.backing = PreviewSurfaceBacking::DirectcompositionSwapChain;
            surface.main_owned_generation = Some(41);
            surface.d3d11_presenter_configuration = Some((31, 41));
            surface.status.windows_d3d11_presenter =
                Some(crate::protocol::WindowsD3d11PresenterDiagnostics {
                    media_generation: 31,
                    preview_generation: Some(41),
                    source_live: true,
                    first_present_succeeded: true,
                    ..Default::default()
                });
        }

        let destroyed = destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
        assert_eq!(destroyed.state, PreviewSurfaceState::Stopped);
        assert_eq!(destroyed.transport, PreviewTransport::Unavailable);
        assert_eq!(destroyed.backing, PreviewSurfaceBacking::None);

        let error =
            teardown_windows_d3d11_presenter_status(&state, 31, 41, "late-monitor-teardown")
                .await
                .unwrap_err();
        assert!(
            error.contains("requires an active preview surface"),
            "{error}"
        );
        assert_eq!(state.preview_surface.lock().await.status, destroyed);
    }

    #[tokio::test]
    async fn destroy_surface_does_not_stop_newer_recording_compositor() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(960.0, 540.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let recording_status = start_synthetic_compositor(
            state.clone(),
            CompositorStartParams {
                benchmark: false,
                target_fps: 30,
                width: 640,
                height: 360,
                frame_consumer: CompositorFrameConsumer::RawYuvEncoder,
                stream_output: None,
                source_iso_output: None,
                caption_overlay_on_primary: false,
                caption_overlay_on_aux: false,
                highlight_overlay_on_primary: false,
                highlight_overlay_on_aux: false,
                buddy_overlay_on_primary: false,
                buddy_overlay_on_aux: false,
                chat_overlay_on_primary: false,
                chat_overlay_on_aux: false,
                replay_only: false,
                highlight_overlay_on_program: false,
                buddy_overlay_on_program: false,
                chat_overlay_on_program: false,
            },
        )
        .await;

        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
        let status = compositor_status(&state).await;
        stop_compositor(&state).await;

        assert_eq!(status.state, CompositorState::Live);
        assert_eq!(status.run_id, recording_status.run_id);
        assert_eq!(status.width, 640);
        assert_eq!(status.height, 360);
    }

    async fn wait_for_frame_dimensions_after(
        state: &AppState,
        width: u32,
        height: u32,
        after_sequence: Option<u64>,
    ) -> Result<CompositorFrameEvidence, String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let latest = compositor_latest_frame_evidence(state).await;
            if let Some(evidence) = latest
                && evidence.width == width
                && evidence.height == height
                && after_sequence.is_none_or(|sequence| evidence.sequence > sequence)
            {
                return Ok(evidence);
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!(
                    "compositor never published a {width}x{height} frame after sequence {after_sequence:?} (latest: {latest:?})"
                ));
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn bounds_update_reshapes_the_live_preview_compositor() {
        // The stale-orientation preview bug: the render loop latched its
        // spawn-time dimensions, so an off-air canvas flip (orientation
        // toggle) resized the surface bounds and the compositor STATUS while
        // frames kept publishing at the OLD size until the next recording
        // start rebuilt the pipeline. The loop must reshape mid-stream.
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(160.0, 90.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let verification = async {
            let initial = wait_for_frame_dimensions_after(&state, 320, 180, None).await?;
            let initial_status = compositor_status(&state).await;

            update_preview_surface_bounds(
                &state,
                PreviewSurfaceBoundsParams {
                    bounds: bounds(90.0, 160.0),
                },
            )
            .await
            .expect("preview surface lifecycle available");
            let portrait =
                wait_for_frame_dimensions_after(&state, 180, 320, Some(initial.sequence)).await?;

            // The owner's 2026-07-14 regression was this reverse direction:
            // horizontal mode returned while the compositor kept publishing
            // the previous portrait canvas inside the landscape preview.
            update_preview_surface_bounds(
                &state,
                PreviewSurfaceBoundsParams {
                    bounds: bounds(160.0, 90.0),
                },
            )
            .await
            .expect("preview surface lifecycle available");
            let landscape =
                wait_for_frame_dimensions_after(&state, 320, 180, Some(portrait.sequence)).await?;
            let final_status = compositor_status(&state).await;
            Ok::<_, String>((initial_status, portrait, landscape, final_status))
        }
        .await;
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        let (initial_status, portrait, landscape, final_status) =
            verification.expect("preview compositor should follow both orientation changes");
        assert_eq!(portrait.width, 180);
        assert_eq!(portrait.height, 320);
        assert_eq!(landscape.width, 320);
        assert_eq!(landscape.height, 180);
        assert_eq!(final_status.run_id, initial_status.run_id);
        assert_eq!(final_status.width, 320);
        assert_eq!(final_status.height, 180);
    }

    #[tokio::test]
    async fn update_bounds_does_not_resize_newer_recording_compositor() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(160.0, 90.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        wait_for_frame_dimensions_after(&state, 320, 180, None)
            .await
            .expect("preview compositor should publish before ownership changes");
        let preview_run_id = compositor_status(&state)
            .await
            .run_id
            .expect("preview compositor run id");

        let recording_status = start_synthetic_compositor(
            state.clone(),
            CompositorStartParams {
                benchmark: false,
                target_fps: 30,
                width: 160,
                height: 90,
                frame_consumer: CompositorFrameConsumer::RawYuvEncoder,
                stream_output: None,
                source_iso_output: None,
                caption_overlay_on_primary: false,
                caption_overlay_on_aux: false,
                highlight_overlay_on_primary: false,
                highlight_overlay_on_aux: false,
                buddy_overlay_on_primary: false,
                buddy_overlay_on_aux: false,
                chat_overlay_on_primary: false,
                chat_overlay_on_aux: false,
                replay_only: false,
                highlight_overlay_on_program: false,
                buddy_overlay_on_program: false,
                chat_overlay_on_program: false,
            },
        )
        .await;

        update_preview_surface_bounds(
            &state,
            PreviewSurfaceBoundsParams {
                bounds: bounds(90.0, 160.0),
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let stale_run_resize =
            resize_preview_compositor_if_run_id(&state, &preview_run_id, 90, 160).await;
        let recording_run_resize = resize_preview_compositor_if_run_id(
            &state,
            recording_status
                .run_id
                .as_deref()
                .expect("recording run id"),
            90,
            160,
        )
        .await;
        let status = compositor_status(&state).await;
        stop_compositor(&state).await;

        assert_ne!(
            recording_status.run_id.as_deref(),
            Some(preview_run_id.as_str())
        );
        assert!(stale_run_resize.is_none());
        assert!(recording_run_resize.is_none());
        assert_eq!(status.run_id, recording_status.run_id);
        assert_eq!(status.width, 160);
        assert_eq!(status.height, 90);
    }

    #[tokio::test]
    async fn leased_preview_run_survives_reconcile_and_returns_to_the_surface() {
        use crate::compositor::{
            CompositorArmParams, arm_compositor_for_capture, compositor_capture_lease_run_id,
            release_compositor_capture_lease,
        };

        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(160.0, 90.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let preview_frame = wait_for_frame_dimensions_after(&state, 320, 180, None)
            .await
            .expect("preview compositor publishes at the surface size");
        let preview_run_id = compositor_status(&state)
            .await
            .run_id
            .expect("preview compositor run id");
        assert_eq!(
            state.preview_surface.lock().await.run_id.as_deref(),
            Some(preview_run_id.as_str())
        );

        // Capture admission is held for the whole take, exactly as start_session does.
        let capture = state.ffmpeg_work.begin_capture_when_available().await;
        let armed = arm_compositor_for_capture(
            &state,
            "session-lease",
            CompositorArmParams {
                benchmark: false,
                target_fps: 30,
                lease: crate::compositor::CompositorLeaseKind::Capture,
                width: 640,
                height: 360,
                frame_consumer: CompositorFrameConsumer::VideoToolboxEncoder,
                replay_only: false,
                caption_overlay_on_primary: false,
                caption_overlay_on_aux: false,
                highlight_overlay_on_primary: false,
                highlight_overlay_on_aux: false,
                buddy_overlay_on_primary: false,
                buddy_overlay_on_aux: false,
                chat_overlay_on_primary: false,
                chat_overlay_on_aux: false,
                highlight_overlay_on_program: false,
                buddy_overlay_on_program: false,
                chat_overlay_on_program: false,
            },
        )
        .await
        .expect("live preview run arms in place");
        assert_eq!(armed.run_id.as_deref(), Some(preview_run_id.as_str()));
        assert_eq!(
            state.preview_surface.lock().await.run_id,
            None,
            "the surface stops tracking a leased run"
        );
        wait_for_frame_dimensions_after(&state, 640, 360, Some(preview_frame.sequence))
            .await
            .expect("the armed run renders the capture canvas");

        // A bounds update mid-take reconciles without touching the leased run.
        update_preview_surface_bounds(
            &state,
            PreviewSurfaceBoundsParams {
                bounds: bounds(90.0, 160.0),
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let during = compositor_status(&state).await;
        assert_eq!(during.run_id.as_deref(), Some(preview_run_id.as_str()));
        assert_eq!(during.state, CompositorState::Live);
        assert_eq!(
            (during.width, during.height, during.target_fps),
            (640, 360, 30)
        );
        assert_eq!(
            compositor_capture_lease_run_id(&state).await.as_deref(),
            Some(preview_run_id.as_str())
        );
        assert!(
            state
                .preview_surface
                .lock()
                .await
                .retiring_run_ids
                .is_empty(),
            "reconcile must not queue the leased run for retirement"
        );

        drop(capture);
        let released = release_compositor_capture_lease(&state, "session-lease")
            .await
            .expect("release restores the live surface");
        assert_eq!(released.run_id.as_deref(), Some(preview_run_id.as_str()));
        assert_eq!(
            released.frame_pipeline.consumer.as_deref(),
            Some("native-preview")
        );
        assert_eq!(
            (released.width, released.height, released.target_fps),
            (180, 320, 60)
        );
        assert_eq!(
            state.preview_surface.lock().await.run_id.as_deref(),
            Some(preview_run_id.as_str()),
            "the reconciler re-adopts the same run id"
        );
        wait_for_frame_dimensions_after(&state, 180, 320, Some(preview_frame.sequence))
            .await
            .expect("the released run renders at the latest surface size");
        assert!(compositor_capture_lease_run_id(&state).await.is_none());

        // Ordinary preview ownership is back: a later bounds update resizes the run.
        update_preview_surface_bounds(
            &state,
            PreviewSurfaceBoundsParams {
                bounds: bounds(200.0, 100.0),
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let after = compositor_status(&state).await;
        assert_eq!(after.run_id.as_deref(), Some(preview_run_id.as_str()));
        assert_eq!((after.width, after.height), (400, 200));
        stop_compositor(&state).await;
    }

    /// Plan 205 (S1, D1): the idle run starts with the program's flags from
    /// the stored layout, not with every overlay off: the owner's stream-only
    /// Buddy is on the primary from the first frame, as is the highlight.
    #[tokio::test]
    async fn the_idle_preview_run_starts_with_the_programs_flags() {
        let state = test_state();
        let mut layout = crate::overlay_layout::OverlayLayout::default();
        layout.buddy.show_on_stream = true;
        crate::overlay_layout::save_overlay_layout(&state.database, &layout).expect("layout saves");
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(160.0, 90.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        wait_for_frame_dimensions_after(&state, 320, 180, None)
            .await
            .expect("preview compositor publishes at the surface size");
        let config = crate::compositor::loop_config_for_test(&state)
            .await
            .expect("the preview run is live");
        assert_eq!(
            config.frame_consumer,
            CompositorFrameConsumer::NativePreview
        );
        assert!(config.buddy_overlay_on_primary, "{config:?}");
        assert!(config.highlight_overlay_on_primary, "{config:?}");
        assert!(!config.buddy_overlay_on_aux && !config.highlight_overlay_on_aux);
        assert!(
            !config.caption_overlay_on_primary,
            "captions exist only in a session"
        );
        stop_compositor(&state).await;
    }

    /// Plan 205 (S1): a lease release returns the run to the program of the
    /// layout as stored NOW. A layout saved while the capture holds the run
    /// is left to the session's plan (the idle rule never reaches a leased
    /// run), and the release reads it fresh instead of restoring the flags
    /// captured at arm time.
    #[tokio::test]
    async fn a_lease_release_restores_the_flags_of_the_layout_saved_during_the_session() {
        use crate::compositor::{
            CompositorArmParams, arm_compositor_for_capture, loop_config_for_test,
            release_compositor_capture_lease,
        };

        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(160.0, 90.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let preview_frame = wait_for_frame_dimensions_after(&state, 320, 180, None)
            .await
            .expect("preview compositor publishes at the surface size");
        let idle = loop_config_for_test(&state).await.expect("live run");
        assert!(!idle.buddy_overlay_on_primary, "the shipped Buddy is off");

        // A record-only session arms the run; its plan drops a stream-only
        // Buddy whatever the idle rule says.
        let capture = state.ffmpeg_work.begin_capture_when_available().await;
        arm_compositor_for_capture(
            &state,
            "session-layout",
            CompositorArmParams {
                benchmark: false,
                target_fps: 30,
                lease: crate::compositor::CompositorLeaseKind::Capture,
                width: 640,
                height: 360,
                frame_consumer: CompositorFrameConsumer::VideoToolboxEncoder,
                replay_only: false,
                caption_overlay_on_primary: false,
                caption_overlay_on_aux: false,
                highlight_overlay_on_primary: true,
                highlight_overlay_on_aux: false,
                buddy_overlay_on_primary: false,
                buddy_overlay_on_aux: false,
                chat_overlay_on_primary: false,
                chat_overlay_on_aux: false,
                highlight_overlay_on_program: true,
                buddy_overlay_on_program: false,
                chat_overlay_on_program: false,
            },
        )
        .await
        .expect("live preview run arms in place");
        wait_for_frame_dimensions_after(&state, 640, 360, Some(preview_frame.sequence))
            .await
            .expect("the armed run renders the capture canvas");

        // The layout saved during the session: Buddy stream only. With the
        // session not yet in `state.recording` (the start window) the idle
        // rule is refused; with it there, the session re-plans by its shape.
        let mut layout = crate::overlay_layout::OverlayLayout::default();
        layout.buddy.show_on_stream = true;
        crate::overlay_layout::set_overlay_layout(&state, layout)
            .await
            .expect("layout saves");
        let held = loop_config_for_test(&state).await.expect("leased run");
        assert!(!held.buddy_overlay_on_primary, "{held:?}");
        let mut session = crate::recording::test_active_recording_stub("session-layout");
        session.overlay_session_shape = Some(crate::overlay_layout::OverlaySessionShape {
            record_enabled: true,
            stream_enabled: false,
            aux_leg: crate::overlay_layout::OverlayAuxLeg::None,
        });
        *state.recording.lock().await = Some(session);
        crate::overlay_layout::set_overlay_layout(&state, layout)
            .await
            .expect("layout saves");
        let replanned = loop_config_for_test(&state).await.expect("leased run");
        assert!(
            !replanned.buddy_overlay_on_primary,
            "a record-only session still drops a stream-only Buddy: {replanned:?}"
        );
        drop(state.recording.lock().await.take());

        drop(capture);
        let released = release_compositor_capture_lease(&state, "session-layout")
            .await
            .expect("release restores the live surface");
        assert_eq!(
            released.frame_pipeline.consumer.as_deref(),
            Some("native-preview")
        );
        let restored = loop_config_for_test(&state).await.expect("live run");
        assert!(
            restored.buddy_overlay_on_primary,
            "the idle run follows the layout saved during the session: {restored:?}"
        );
        assert!(restored.highlight_overlay_on_primary);
        assert!(!restored.buddy_overlay_on_aux);
        assert_eq!(
            restored.frame_consumer,
            CompositorFrameConsumer::NativePreview
        );
        wait_for_frame_dimensions_after(&state, 320, 180, Some(preview_frame.sequence))
            .await
            .expect("the released run renders at the surface size");
        stop_compositor(&state).await;
    }

    #[tokio::test]
    async fn preview_surface_does_not_take_compositor_during_capture_startup() {
        let state = test_state();
        let _capture = state.ffmpeg_work.begin_capture_when_available().await;
        let recording_status = start_synthetic_compositor(
            state.clone(),
            CompositorStartParams {
                benchmark: false,
                target_fps: 30,
                width: 640,
                height: 360,
                frame_consumer: CompositorFrameConsumer::RawYuvEncoder,
                stream_output: None,
                source_iso_output: None,
                caption_overlay_on_primary: false,
                caption_overlay_on_aux: false,
                highlight_overlay_on_primary: false,
                highlight_overlay_on_aux: false,
                buddy_overlay_on_primary: false,
                buddy_overlay_on_aux: false,
                chat_overlay_on_primary: false,
                chat_overlay_on_aux: false,
                replay_only: false,
                highlight_overlay_on_program: false,
                buddy_overlay_on_program: false,
                chat_overlay_on_program: false,
            },
        )
        .await;

        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(960.0, 540.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        update_preview_surface_bounds(
            &state,
            PreviewSurfaceBoundsParams {
                bounds: bounds(1280.0, 720.0),
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let status = compositor_status(&state).await;
        let preview_run_id = state.preview_surface.lock().await.run_id.clone();
        stop_compositor(&state).await;

        assert_eq!(status.state, CompositorState::Live);
        assert_eq!(status.run_id, recording_status.run_id);
        assert_eq!(status.width, 640);
        assert_eq!(status.height, 360);
        assert_eq!(preview_run_id, None);
    }

    #[tokio::test]
    async fn untaken_native_host_commands_stay_bounded() {
        // Between takes every bounds change queued one more command, for as
        // long as nothing took them.
        let state = test_state();
        for cycle in 0..40 {
            create_preview_surface(
                state.clone(),
                PreviewSurfaceCreateParams {
                    bounds: bounds(800.0, 450.0),
                    target_fps: 60,
                    source: PreviewSurfaceSource::Synthetic,
                    client_surface: None,
                },
            )
            .await
            .expect("preview surface lifecycle available");
            for step in 0..50 {
                update_preview_surface_bounds(
                    &state,
                    PreviewSurfaceBoundsParams {
                        bounds: bounds(640.0 + (step + cycle) as f64, 360.0),
                    },
                )
                .await
                .expect("preview surface lifecycle available");
            }
            if cycle < 39 {
                destroy_preview_surface(&state)
                    .await
                    .expect("preview surface lifecycle available");
            }
        }
        let status = preview_surface_status(&state).await;
        assert!(status.pending_host_command_count <= MAX_PENDING_HOST_COMMANDS as u64);
        // The bounds the last change asked for, as a taker would see them.
        let last_bounds = {
            let reference = test_state();
            create_preview_surface(
                reference.clone(),
                PreviewSurfaceCreateParams {
                    bounds: bounds(800.0, 450.0),
                    target_fps: 60,
                    source: PreviewSurfaceSource::Synthetic,
                    client_surface: None,
                },
            )
            .await
            .expect("preview surface lifecycle available");
            update_preview_surface_bounds(
                &reference,
                PreviewSurfaceBoundsParams {
                    bounds: bounds(640.0 + (49 + 39) as f64, 360.0),
                },
            )
            .await
            .expect("preview surface lifecycle available");
            let taken = take_native_preview_host_commands(&reference).await;
            destroy_preview_surface(&reference)
                .await
                .expect("preview surface lifecycle available");
            taken.last().and_then(|command| command.bounds.clone())
        };
        let commands = take_native_preview_host_commands(&state).await;
        let kinds: Vec<_> = commands.iter().map(|command| command.kind).collect();
        // Whole cycles only: the queue starts with a Create, the live
        // surface's Create comes after the last Destroy, and its latest
        // bounds are last.
        assert_eq!(kinds.first(), Some(&NativePreviewHostCommandKind::Create));
        assert_eq!(
            kinds.last(),
            Some(&NativePreviewHostCommandKind::UpdateBounds)
        );
        let last_create = kinds
            .iter()
            .rposition(|kind| *kind == NativePreviewHostCommandKind::Create);
        let last_destroy = kinds
            .iter()
            .rposition(|kind| *kind == NativePreviewHostCommandKind::Destroy);
        assert!(last_create > last_destroy);
        assert_eq!(
            commands.last().and_then(|command| command.bounds.clone()),
            last_bounds
        );
        // Each Destroy follows its own Create.
        let mut open = false;
        for kind in &kinds {
            match kind {
                NativePreviewHostCommandKind::Create => {
                    assert!(!open);
                    open = true;
                }
                NativePreviewHostCommandKind::Destroy => {
                    assert!(open);
                    open = false;
                }
                NativePreviewHostCommandKind::UpdateBounds => assert!(open),
            }
        }
    }

    #[tokio::test]
    async fn native_host_commands_drain_in_lifecycle_order() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        update_preview_surface_bounds(
            &state,
            PreviewSurfaceBoundsParams {
                bounds: bounds(640.0, 360.0),
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let destroyed = destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(destroyed.pending_host_command_count, 3);

        let commands = take_native_preview_host_commands(&state).await;

        let kinds = commands
            .iter()
            .map(|command| command.kind)
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            vec![
                NativePreviewHostCommandKind::Create,
                NativePreviewHostCommandKind::UpdateBounds,
                NativePreviewHostCommandKind::Destroy,
            ]
        );
        assert_eq!(
            preview_surface_status(&state)
                .await
                .pending_host_command_count,
            0
        );
        assert!(commands[0].bounds.is_some());
        assert!(commands[1].bounds.is_some());
        assert_eq!(commands[2].bounds, None);
        assert!(take_native_preview_host_commands(&state).await.is_empty());
    }

    /// A Preview that presents slowly says so while the compositor holds an
    /// unchanged picture too: with a live source on screen that is nearly
    /// always. A hold that spoke for the presenter's own times hid a real stall
    /// from Health (the Mac check of #3312: 150 ms pauses for ten seconds, and
    /// not a word). This runs the real compositor loop.
    /// Only macOS holds a picture of a live source; elsewhere every tick
    /// publishes one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_slow_presenter_is_reported_while_pictures_are_held() {
        const SCREEN: &str = "screen:screencapturekit:slow-presenter";
        let state = test_state();
        let video = crate::protocol::VideoSettings {
            preset: crate::protocol::VideoPreset::Custom,
            width: 64,
            height: 36,
            fps: 60,
            bitrate_kbps: 1_000,
        };
        crate::preview_screen::test_install_live_screen_generation(&state, SCREEN, 7, 1, &video)
            .await;
        let picture = vec![200; (video.width * video.height * 4) as usize];
        assert!(
            crate::preview_screen::test_publish_screen_bgra(&state, 2, picture, Instant::now())
                .await
        );
        crate::compositor::test_show_live_screen(&state, SCREEN, &video).await;
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(64.0, 36.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Screen,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        // Wait until the loop goes on ticking without a new picture.
        let newest = async || {
            let store = crate::compositor::compositor_frame_store(&state).await;
            let store = store.lock().unwrap_or_else(|p| p.into_inner());
            store.latest().map(|frame| frame.sequence)
        };
        let holds = cfg!(target_os = "macos");
        let holding = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let before = newest().await;
                tokio::time::sleep(Duration::from_millis(250)).await;
                if before.is_some() && (newest().await == before) == holds {
                    break;
                }
            }
        })
        .await;
        assert!(holding.is_ok(), "the loop never settled");

        // The compositor writes its own times every two seconds, so one report
        // may be overwritten before it is read: never all of them.
        let mut said = Vec::new();
        for frame_id in 1..=5 {
            let status = update_preview_surface_present(&state, slow_report(frame_id)).await;
            assert_eq!(status.interval_p95_ms, Some(181.0));
            let stats = state.diagnostics.lock().await;
            said.push((
                stats.preview_render_frame_time_p95_ms,
                stats.preview_present_fps,
            ));
        }
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
        assert!(
            said.contains(&(Some(181.0), Some(6.0))),
            "Health never heard of the slow presenter: {said:?}"
        );
    }

    fn slow_report(presented_frame_id: u64) -> PreviewSurfacePresentParams {
        PreviewSurfacePresentParams {
            transport: Some(PreviewTransport::NativeSurface),
            backing: Some(PreviewSurfaceBacking::CaMetalLayer),
            presented_frame_id: Some(1_000_000 + presented_frame_id),
            compositor_frame_lag: Some(0),
            dropped_frames: 0,
            input_to_present_latency_ms: Some(20),
            input_to_present_latency_p50_ms: Some(20),
            input_to_present_latency_p95_ms: Some(20),
            input_to_present_latency_p99_ms: Some(20),
            present_fps: Some(6.0),
            interval_p95_ms: Some(181.0),
            interval_p99_ms: Some(190.0),
            native_preview_main_scene_mismatch_count: None,
            native_preview_main_scene_mismatch_age_ms: None,
            native_preview_main_last_skipped_scene_revision: None,
            native_preview_main_last_skipped_frame_scene_revision: None,
            native_preview_iosurface_import_live_count: None,
            native_preview_iosurface_import_peak_count: None,
            native_preview_iosurface_import_ceiling: None,
            message: None,
            frame_polling_suppressed: false,
            source_pixels_present: true,
        }
    }

    #[tokio::test]
    async fn present_metrics_update_surface_status_and_diagnostics() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let status = update_preview_surface_present(
            &state,
            PreviewSurfacePresentParams {
                transport: Some(PreviewTransport::NativeSurface),
                backing: Some(PreviewSurfaceBacking::CaMetalLayer),
                presented_frame_id: Some(42),
                compositor_frame_lag: Some(1),
                dropped_frames: 3,
                input_to_present_latency_ms: Some(37),
                input_to_present_latency_p50_ms: Some(31),
                input_to_present_latency_p95_ms: Some(48),
                input_to_present_latency_p99_ms: Some(73),
                present_fps: Some(58.5),
                interval_p95_ms: Some(19.0),
                interval_p99_ms: Some(24.0),
                native_preview_main_scene_mismatch_count: None,
                native_preview_main_scene_mismatch_age_ms: None,
                native_preview_main_last_skipped_scene_revision: None,
                native_preview_main_last_skipped_frame_scene_revision: None,
                native_preview_iosurface_import_live_count: None,
                native_preview_iosurface_import_peak_count: None,
                native_preview_iosurface_import_ceiling: None,
                message: None,
                frame_polling_suppressed: true,
                source_pixels_present: false,
            },
        )
        .await;

        let diagnostics = state.diagnostics.lock().await.clone();
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(status.transport, PreviewTransport::NativeSurface);
        assert_eq!(status.backing, PreviewSurfaceBacking::CaMetalLayer);
        assert_eq!(status.presented_frame_id, Some(42));
        assert_eq!(status.compositor_frame_lag, Some(1));
        assert_eq!(status.dropped_frames, 3);
        assert_eq!(status.input_to_present_latency_ms, Some(37));
        assert_eq!(status.input_to_present_latency_p50_ms, Some(31));
        assert_eq!(status.input_to_present_latency_p95_ms, Some(48));
        assert_eq!(status.input_to_present_latency_p99_ms, Some(73));
        assert_eq!(status.present_fps, Some(58.5));
        assert!(status.frame_polling_suppressed);
        assert!(!status.source_pixels_present);
        assert_eq!(
            diagnostics.preview_transport,
            PreviewTransport::NativeSurface
        );
        assert_eq!(
            diagnostics.preview_surface_backing,
            PreviewSurfaceBacking::CaMetalLayer
        );
        assert_eq!(diagnostics.preview_present_fps, Some(58.5));
        assert_eq!(diagnostics.preview_input_to_present_latency_ms, Some(37));
        assert_eq!(
            diagnostics.preview_input_to_present_latency_p50_ms,
            Some(31)
        );
        assert_eq!(
            diagnostics.preview_input_to_present_latency_p95_ms,
            Some(48)
        );
        assert_eq!(
            diagnostics.preview_input_to_present_latency_p99_ms,
            Some(73)
        );
        assert!(diagnostics.preview_frame_polling_suppressed);
        assert!(!diagnostics.preview_source_pixels_present);
        assert_eq!(diagnostics.preview_compositor_frame_lag, Some(1));
        assert_eq!(diagnostics.preview_dropped_frames, 3);
        assert_eq!(diagnostics.preview_render_frame_time_p95_ms, Some(19.0));
        assert_eq!(diagnostics.preview_render_frame_time_p99_ms, Some(24.0));
    }

    /// Plan 272: the 1 s gaps of a held picture are not slow frames, and stay
    /// in the presenter's window for a few seconds after the picture moves.
    #[tokio::test]
    async fn a_held_pictures_present_gaps_never_read_as_slow_frames() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 30,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        let quiet = PreviewSurfacePresentParams {
            present_fps: Some(1.0),
            interval_p95_ms: Some(1033.0),
            interval_p99_ms: Some(1040.0),
            ..native_presenter_report(1)
        };
        let set_compositor_rate = async || {
            let mut stats = state.diagnostics.lock().await;
            stats.preview_present_fps = Some(30.0);
            stats.preview_render_frame_time_p95_ms = Some(0.1);
            stats.preview_render_frame_time_p99_ms = Some(0.2);
        };
        let shown = async || {
            let stats = state.diagnostics.lock().await;
            (
                stats.preview_present_fps,
                stats.preview_render_frame_time_p95_ms,
                stats.preview_render_frame_time_p99_ms,
            )
        };

        set_compositor_rate().await;
        state.preview_surface.lock().await.unchanged_picture_held_at = Some(Instant::now());
        let status = update_preview_surface_present(&state, quiet.clone()).await;
        assert_eq!(
            status.present_fps,
            Some(1.0),
            "the surface says what it did"
        );
        assert_eq!(shown().await, (Some(30.0), Some(0.1), Some(0.2)));

        // The same gaps with no hold behind them are slow frames.
        state.preview_surface.lock().await.unchanged_picture_held_at = None;
        update_preview_surface_present(&state, quiet).await;
        assert_eq!(shown().await, (Some(1.0), Some(1033.0), Some(1040.0)));

        // A closed surface takes its hold with it.
        state.preview_surface.lock().await.unchanged_picture_held_at = Some(Instant::now());
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
        assert_eq!(
            state.preview_surface.lock().await.unchanged_picture_held_at,
            None
        );
    }

    #[tokio::test]
    async fn native_host_activation_marks_cametal_layer_after_presented_frame() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let status = activate_native_preview_host(
            &state,
            NativePreviewHostActivation::cametal_layer_presented(12),
        )
        .await;

        let diagnostics = state.diagnostics.lock().await.clone();
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(status.transport, PreviewTransport::NativeSurface);
        assert_eq!(status.backing, PreviewSurfaceBacking::CaMetalLayer);
        assert_eq!(status.presented_frame_id, Some(12));
        assert_eq!(status.frames_rendered, 12);
        assert!(status.frame_polling_suppressed);
        assert!(status.source_pixels_present);
        assert!(
            status
                .message
                .as_deref()
                .is_some_and(|message| message.contains("CAMetalLayer"))
        );
        assert_eq!(
            diagnostics.preview_transport,
            PreviewTransport::NativeSurface
        );
        assert_eq!(
            diagnostics.preview_surface_backing,
            PreviewSurfaceBacking::CaMetalLayer
        );
        assert!(diagnostics.preview_frame_polling_suppressed);
        assert!(diagnostics.preview_source_pixels_present);
    }

    #[tokio::test]
    async fn native_host_activation_does_not_rewind_presented_frame_id() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        activate_native_preview_host(
            &state,
            NativePreviewHostActivation::cametal_layer_presented(12),
        )
        .await;

        let status = activate_native_preview_host(
            &state,
            NativePreviewHostActivation::cametal_layer_presented(10),
        )
        .await;
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(status.presented_frame_id, Some(12));
        assert!(status.frames_rendered >= 12);
    }

    #[tokio::test]
    async fn native_host_activation_is_ignored_when_surface_is_not_live() {
        let state = test_state();

        let status = activate_native_preview_host(
            &state,
            NativePreviewHostActivation::cametal_layer_presented(12),
        )
        .await;

        assert_eq!(status.transport, PreviewTransport::Unavailable);
        assert_eq!(status.backing, PreviewSurfaceBacking::None);
        assert_eq!(status.presented_frame_id, None);

        let diagnostics = state.diagnostics.lock().await;
        assert_eq!(diagnostics.preview_transport, PreviewTransport::Unavailable);
        assert_eq!(
            diagnostics.preview_surface_backing,
            PreviewSurfaceBacking::None
        );
    }

    #[tokio::test]
    async fn native_surface_claim_waits_for_presented_frame_id() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        let status = update_preview_surface_present(
            &state,
            PreviewSurfacePresentParams {
                transport: Some(PreviewTransport::NativeSurface),
                backing: Some(PreviewSurfaceBacking::CaMetalLayer),
                presented_frame_id: None,
                compositor_frame_lag: None,
                dropped_frames: 0,
                input_to_present_latency_ms: Some(37),
                input_to_present_latency_p50_ms: Some(31),
                input_to_present_latency_p95_ms: Some(48),
                input_to_present_latency_p99_ms: Some(73),
                present_fps: Some(58.5),
                interval_p95_ms: Some(19.0),
                interval_p99_ms: Some(24.0),
                native_preview_main_scene_mismatch_count: None,
                native_preview_main_scene_mismatch_age_ms: None,
                native_preview_main_last_skipped_scene_revision: None,
                native_preview_main_last_skipped_frame_scene_revision: None,
                native_preview_iosurface_import_live_count: None,
                native_preview_iosurface_import_peak_count: None,
                native_preview_iosurface_import_ceiling: None,
                message: None,
                frame_polling_suppressed: false,
                source_pixels_present: false,
            },
        )
        .await;

        let diagnostics = state.diagnostics.lock().await.clone();
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(status.transport, PreviewTransport::ElectronProofSurface);
        assert_eq!(status.backing, PreviewSurfaceBacking::ElectronBrowserWindow);
        assert_eq!(status.presented_frame_id, None);
        assert!(
            status
                .message
                .as_deref()
                .is_some_and(|message| message.contains("first presented compositor frame"))
        );
        assert_eq!(
            diagnostics.preview_transport,
            PreviewTransport::ElectronProofSurface
        );
        assert_eq!(
            diagnostics.preview_surface_backing,
            PreviewSurfaceBacking::ElectronBrowserWindow
        );
    }

    #[tokio::test]
    async fn native_surface_claim_stays_live_after_first_presented_frame() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");

        update_preview_surface_present(
            &state,
            PreviewSurfacePresentParams {
                transport: Some(PreviewTransport::NativeSurface),
                backing: Some(PreviewSurfaceBacking::CaMetalLayer),
                presented_frame_id: Some(42),
                compositor_frame_lag: Some(0),
                dropped_frames: 0,
                input_to_present_latency_ms: Some(37),
                input_to_present_latency_p50_ms: Some(31),
                input_to_present_latency_p95_ms: Some(48),
                input_to_present_latency_p99_ms: Some(73),
                present_fps: Some(58.5),
                interval_p95_ms: Some(19.0),
                interval_p99_ms: Some(24.0),
                native_preview_main_scene_mismatch_count: None,
                native_preview_main_scene_mismatch_age_ms: None,
                native_preview_main_last_skipped_scene_revision: None,
                native_preview_main_last_skipped_frame_scene_revision: None,
                native_preview_iosurface_import_live_count: None,
                native_preview_iosurface_import_peak_count: None,
                native_preview_iosurface_import_ceiling: None,
                message: None,
                frame_polling_suppressed: false,
                source_pixels_present: false,
            },
        )
        .await;

        let status = update_preview_surface_present(
            &state,
            PreviewSurfacePresentParams {
                transport: Some(PreviewTransport::NativeSurface),
                backing: Some(PreviewSurfaceBacking::CaMetalLayer),
                presented_frame_id: None,
                compositor_frame_lag: Some(0),
                dropped_frames: 1,
                input_to_present_latency_ms: Some(20),
                input_to_present_latency_p50_ms: Some(18),
                input_to_present_latency_p95_ms: Some(24),
                input_to_present_latency_p99_ms: Some(30),
                present_fps: Some(60.0),
                interval_p95_ms: Some(17.0),
                interval_p99_ms: Some(18.0),
                native_preview_main_scene_mismatch_count: None,
                native_preview_main_scene_mismatch_age_ms: None,
                native_preview_main_last_skipped_scene_revision: None,
                native_preview_main_last_skipped_frame_scene_revision: None,
                native_preview_iosurface_import_live_count: None,
                native_preview_iosurface_import_peak_count: None,
                native_preview_iosurface_import_ceiling: None,
                message: None,
                frame_polling_suppressed: false,
                source_pixels_present: false,
            },
        )
        .await;

        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(status.transport, PreviewTransport::NativeSurface);
        assert_eq!(status.backing, PreviewSurfaceBacking::CaMetalLayer);
        assert_eq!(status.presented_frame_id, Some(42));
        assert_eq!(status.dropped_frames, 1);
        assert_eq!(status.input_to_present_latency_ms, Some(20));
    }

    #[tokio::test]
    async fn stale_present_update_does_not_rewind_surface_metrics() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        update_preview_surface_present(
            &state,
            PreviewSurfacePresentParams {
                transport: Some(PreviewTransport::NativeSurface),
                backing: Some(PreviewSurfaceBacking::CaMetalLayer),
                presented_frame_id: Some(42),
                compositor_frame_lag: Some(1),
                dropped_frames: 3,
                input_to_present_latency_ms: Some(37),
                input_to_present_latency_p50_ms: Some(31),
                input_to_present_latency_p95_ms: Some(48),
                input_to_present_latency_p99_ms: Some(73),
                present_fps: Some(58.5),
                interval_p95_ms: Some(19.0),
                interval_p99_ms: Some(24.0),
                native_preview_main_scene_mismatch_count: None,
                native_preview_main_scene_mismatch_age_ms: None,
                native_preview_main_last_skipped_scene_revision: None,
                native_preview_main_last_skipped_frame_scene_revision: None,
                native_preview_iosurface_import_live_count: None,
                native_preview_iosurface_import_peak_count: None,
                native_preview_iosurface_import_ceiling: None,
                message: None,
                frame_polling_suppressed: false,
                source_pixels_present: false,
            },
        )
        .await;

        let stale = update_preview_surface_present(
            &state,
            PreviewSurfacePresentParams {
                transport: Some(PreviewTransport::ElectronProofSurface),
                backing: Some(PreviewSurfaceBacking::ElectronBrowserWindow),
                presented_frame_id: Some(40),
                compositor_frame_lag: Some(9),
                dropped_frames: 1,
                input_to_present_latency_ms: Some(120),
                input_to_present_latency_p50_ms: Some(110),
                input_to_present_latency_p95_ms: Some(130),
                input_to_present_latency_p99_ms: Some(150),
                present_fps: Some(12.0),
                interval_p95_ms: Some(80.0),
                interval_p99_ms: Some(100.0),
                native_preview_main_scene_mismatch_count: None,
                native_preview_main_scene_mismatch_age_ms: None,
                native_preview_main_last_skipped_scene_revision: None,
                native_preview_main_last_skipped_frame_scene_revision: None,
                native_preview_iosurface_import_live_count: None,
                native_preview_iosurface_import_peak_count: None,
                native_preview_iosurface_import_ceiling: None,
                message: None,
                frame_polling_suppressed: false,
                source_pixels_present: false,
            },
        )
        .await;

        let diagnostics = state.diagnostics.lock().await.clone();
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(stale.transport, PreviewTransport::NativeSurface);
        assert_eq!(stale.backing, PreviewSurfaceBacking::CaMetalLayer);
        assert_eq!(stale.presented_frame_id, Some(42));
        assert_eq!(stale.compositor_frame_lag, Some(1));
        assert_eq!(stale.dropped_frames, 3);
        assert_eq!(stale.input_to_present_latency_ms, Some(37));
        assert_eq!(stale.input_to_present_latency_p95_ms, Some(48));
        assert_eq!(stale.present_fps, Some(58.5));
        assert_eq!(
            diagnostics.preview_surface_backing,
            PreviewSurfaceBacking::CaMetalLayer
        );
        assert_eq!(diagnostics.preview_compositor_frame_lag, Some(1));
        assert_eq!(diagnostics.preview_dropped_frames, 3);
        assert_eq!(diagnostics.preview_input_to_present_latency_ms, Some(37));
        assert_eq!(
            diagnostics.preview_input_to_present_latency_p95_ms,
            Some(48)
        );
    }

    /// The compositor and the presenter both report drops. Each used to write
    /// its own total over the other's, so the count jumped back up every two
    /// seconds and the stream status read old drops as new ones.
    #[tokio::test]
    async fn an_old_preview_drop_never_counts_again() {
        let state = test_state();
        let compositor_window = async |new_drops: u64| {
            let mut diagnostics = state.diagnostics.lock().await;
            *diagnostics = crate::diagnostics::apply_compositor_stats(
                diagnostics.clone(),
                30,
                PreviewTransport::NativeSurface,
                PreviewSurfaceBacking::CaMetalLayer,
                crate::protocol::CompositorBackend::Metal,
                None,
                Default::default(),
                30.0,
                12,
                0,
                0.0,
                new_drops,
                4.0,
                8.0,
                12.0,
            );
            diagnostics.preview_dropped_frames
        };
        let open_surface = async || {
            create_preview_surface(
                state.clone(),
                PreviewSurfaceCreateParams {
                    bounds: bounds(800.0, 450.0),
                    target_fps: 60,
                    source: PreviewSurfaceSource::Synthetic,
                    client_surface: None,
                },
            )
            .await
            .expect("preview surface lifecycle available");
        };
        let present_report = async |presenter_total: u64| {
            update_preview_surface_present(&state, drops_report(presenter_total)).await;
            state.diagnostics.lock().await.preview_dropped_frames
        };

        // One tick skipped at the start, then nothing for a while.
        open_surface().await;
        assert_eq!(compositor_window(1).await, 1);
        for _ in 0..3 {
            assert_eq!(present_report(0).await, 1);
            assert_eq!(compositor_window(0).await, 1);
        }
        // Each side's new drops add up.
        assert_eq!(present_report(5).await, 6);
        assert_eq!(compositor_window(1).await, 7);
        // Reports run side by side: a late one with an older total, and the
        // newer one again after it, add nothing.
        assert_eq!(present_report(2).await, 7);
        assert_eq!(present_report(5).await, 7);
        // A new session's diagnostics start at zero, whatever came before.
        *state.diagnostics.lock().await = crate::diagnostics::idle_diagnostics();
        assert_eq!(present_report(5).await, 0);
        assert_eq!(present_report(6).await, 1);

        // A new surface counts from zero, also when its first report has
        // exactly as many drops as the last surface ended with.
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
        open_surface().await;
        assert_eq!(present_report(6).await, 6);
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");
    }

    fn drops_report(dropped_frames: u64) -> PreviewSurfacePresentParams {
        PreviewSurfacePresentParams {
            transport: None,
            backing: None,
            presented_frame_id: None,
            compositor_frame_lag: None,
            dropped_frames,
            input_to_present_latency_ms: None,
            input_to_present_latency_p50_ms: None,
            input_to_present_latency_p95_ms: None,
            input_to_present_latency_p99_ms: None,
            present_fps: None,
            interval_p95_ms: None,
            interval_p99_ms: None,
            native_preview_main_scene_mismatch_count: None,
            native_preview_main_scene_mismatch_age_ms: None,
            native_preview_main_last_skipped_scene_revision: None,
            native_preview_main_last_skipped_frame_scene_revision: None,
            native_preview_iosurface_import_live_count: None,
            native_preview_iosurface_import_peak_count: None,
            native_preview_iosurface_import_ceiling: None,
            message: None,
            frame_polling_suppressed: false,
            source_pixels_present: false,
        }
    }

    #[tokio::test]
    async fn fresh_present_update_keeps_preview_drop_count_monotonic() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        update_preview_surface_present(
            &state,
            PreviewSurfacePresentParams {
                transport: Some(PreviewTransport::ElectronProofSurface),
                backing: Some(PreviewSurfaceBacking::ElectronBrowserWindow),
                presented_frame_id: Some(42),
                compositor_frame_lag: Some(1),
                dropped_frames: 7,
                input_to_present_latency_ms: Some(37),
                input_to_present_latency_p50_ms: Some(31),
                input_to_present_latency_p95_ms: Some(48),
                input_to_present_latency_p99_ms: Some(73),
                present_fps: Some(58.5),
                interval_p95_ms: Some(19.0),
                interval_p99_ms: Some(24.0),
                native_preview_main_scene_mismatch_count: None,
                native_preview_main_scene_mismatch_age_ms: None,
                native_preview_main_last_skipped_scene_revision: None,
                native_preview_main_last_skipped_frame_scene_revision: None,
                native_preview_iosurface_import_live_count: None,
                native_preview_iosurface_import_peak_count: None,
                native_preview_iosurface_import_ceiling: None,
                message: None,
                frame_polling_suppressed: false,
                source_pixels_present: false,
            },
        )
        .await;

        let status = update_preview_surface_present(
            &state,
            PreviewSurfacePresentParams {
                transport: Some(PreviewTransport::ElectronProofSurface),
                backing: Some(PreviewSurfaceBacking::ElectronBrowserWindow),
                presented_frame_id: Some(43),
                compositor_frame_lag: Some(0),
                dropped_frames: 2,
                input_to_present_latency_ms: Some(20),
                input_to_present_latency_p50_ms: Some(18),
                input_to_present_latency_p95_ms: Some(24),
                input_to_present_latency_p99_ms: Some(30),
                present_fps: Some(60.0),
                interval_p95_ms: Some(17.0),
                interval_p99_ms: Some(18.0),
                native_preview_main_scene_mismatch_count: None,
                native_preview_main_scene_mismatch_age_ms: None,
                native_preview_main_last_skipped_scene_revision: None,
                native_preview_main_last_skipped_frame_scene_revision: None,
                native_preview_iosurface_import_live_count: None,
                native_preview_iosurface_import_peak_count: None,
                native_preview_iosurface_import_ceiling: None,
                message: None,
                frame_polling_suppressed: false,
                source_pixels_present: false,
            },
        )
        .await;

        let diagnostics = state.diagnostics.lock().await.clone();
        destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(status.presented_frame_id, Some(43));
        assert_eq!(status.compositor_frame_lag, Some(0));
        assert_eq!(status.dropped_frames, 7);
        assert_eq!(status.input_to_present_latency_ms, Some(20));
        assert_eq!(diagnostics.preview_dropped_frames, 7);
        assert_eq!(diagnostics.preview_input_to_present_latency_ms, Some(20));
    }

    #[tokio::test]
    async fn destroy_surface_clears_only_the_preview_bottleneck() {
        // A compositor's last diagnostic sample can report dropped Preview
        // frames just before closing. Once its run stops, no later compositor
        // sample arrives to clear that classification for Health.
        for bottleneck in [
            DiagnosticBottleneck::Preview,
            DiagnosticBottleneck::None,
            DiagnosticBottleneck::Capture,
            DiagnosticBottleneck::Render,
            DiagnosticBottleneck::Encoder,
            DiagnosticBottleneck::Audio,
            DiagnosticBottleneck::Device,
            DiagnosticBottleneck::Unknown,
        ] {
            let state = test_state();
            let mut events = state.events.subscribe();
            {
                let mut diagnostics = state.diagnostics.lock().await;
                diagnostics.bottleneck = bottleneck.clone();
                diagnostics.preview_transport = PreviewTransport::ElectronProofSurface;
                diagnostics.preview_dropped_frames = 3;
            }

            let status = destroy_preview_surface(&state)
                .await
                .expect("preview surface lifecycle available");
            assert_eq!(status.state, PreviewSurfaceState::Stopped);
            let expected = if bottleneck == DiagnosticBottleneck::Preview {
                DiagnosticBottleneck::None
            } else {
                bottleneck
            };
            let diagnostics = state.diagnostics.lock().await;
            assert_eq!(diagnostics.bottleneck, expected);
            assert_eq!(diagnostics.preview_dropped_frames, 0);
            assert_eq!(diagnostics.preview_transport, PreviewTransport::Unavailable);
            drop(diagnostics);

            // The live Health page consumes the event, not just the stored
            // diagnostics returned by a later diagnostics.stats request.
            let mut published = None;
            while let Ok(event) = events.try_recv() {
                if event.event == "diagnostics.stats" {
                    published = Some(event.payload);
                }
            }
            assert_eq!(
                published.expect("destroy publishes diagnostics")["bottleneck"],
                serde_json::to_value(expected).expect("bottleneck serializes")
            );
        }
    }

    #[tokio::test]
    async fn destroy_surface_stops_native_transport() {
        let state = test_state();
        create_preview_surface(
            state.clone(),
            PreviewSurfaceCreateParams {
                bounds: bounds(800.0, 450.0),
                target_fps: 60,
                source: PreviewSurfaceSource::Synthetic,
                client_surface: None,
            },
        )
        .await
        .expect("preview surface lifecycle available");
        update_preview_surface_present(
            &state,
            PreviewSurfacePresentParams {
                transport: Some(PreviewTransport::ElectronProofSurface),
                backing: Some(PreviewSurfaceBacking::ElectronBrowserWindow),
                presented_frame_id: Some(42),
                compositor_frame_lag: Some(1),
                dropped_frames: 3,
                input_to_present_latency_ms: Some(37),
                input_to_present_latency_p50_ms: Some(31),
                input_to_present_latency_p95_ms: Some(48),
                input_to_present_latency_p99_ms: Some(73),
                present_fps: Some(58.5),
                interval_p95_ms: Some(19.0),
                interval_p99_ms: Some(24.0),
                native_preview_main_scene_mismatch_count: None,
                native_preview_main_scene_mismatch_age_ms: None,
                native_preview_main_last_skipped_scene_revision: None,
                native_preview_main_last_skipped_frame_scene_revision: None,
                native_preview_iosurface_import_live_count: None,
                native_preview_iosurface_import_peak_count: None,
                native_preview_iosurface_import_ceiling: None,
                message: None,
                frame_polling_suppressed: false,
                source_pixels_present: false,
            },
        )
        .await;

        let status = destroy_preview_surface(&state)
            .await
            .expect("preview surface lifecycle available");

        assert_eq!(status.state, PreviewSurfaceState::Stopped);
        assert_eq!(status.transport, PreviewTransport::Unavailable);
        assert_eq!(status.backing, PreviewSurfaceBacking::None);
        assert_eq!(status.started_at, None);
        assert_eq!(status.native_preview_iosurface_import_live_count, None);
        assert_eq!(status.native_preview_iosurface_import_peak_count, None);
        assert_eq!(status.native_preview_iosurface_import_ceiling, None);
        let surface = state.preview_surface.lock().await;
        assert_eq!(
            surface.native_host.last_command_kind(),
            Some(NativePreviewHostCommandKind::Destroy)
        );
        assert_eq!(surface.native_host.bounds(), None);
        drop(surface);

        let diagnostics = state.diagnostics.lock().await;
        assert_eq!(diagnostics.preview_transport, PreviewTransport::Unavailable);
        assert_eq!(
            diagnostics.preview_surface_backing,
            PreviewSurfaceBacking::None
        );
        assert_eq!(diagnostics.preview_present_fps, None);
        assert_eq!(diagnostics.preview_input_to_present_latency_p95_ms, None);
        assert_eq!(diagnostics.preview_input_to_present_latency_p99_ms, None);
        assert_eq!(diagnostics.preview_compositor_frame_lag, None);
        assert!(!diagnostics.preview_frame_polling_suppressed);
        assert!(!diagnostics.preview_source_pixels_present);
        assert_eq!(diagnostics.preview_render_frame_time_p95_ms, None);
        assert_eq!(diagnostics.preview_dropped_frames, 0);
    }

    #[test]
    fn linux_proof_surface_message_names_cpu_preview_never_native() {
        for source in [
            PreviewSurfaceSource::Camera,
            PreviewSurfaceSource::Screen,
            PreviewSurfaceSource::Window,
            PreviewSurfaceSource::Synthetic,
        ] {
            let linux = proof_surface_running_message(&source, false, true, None);
            assert!(linux.starts_with("Linux CPU preview"), "{linux}");
            assert!(linux.contains("not a native surface"), "{linux}");
            assert!(!linux.to_lowercase().contains("cametal"), "{linux}");
            let other = proof_surface_running_message(&source, false, false, None);
            assert!(other.contains("Electron proof"), "{other}");
            assert!(!other.starts_with("Linux"), "{other}");
        }
        assert_eq!(
            proof_surface_running_message(&PreviewSurfaceSource::Screen, false, false, None),
            "Electron proof screen preview surface running."
        );
        assert!(
            proof_surface_running_message(&PreviewSurfaceSource::Screen, true, true, None)
                .contains("while recording")
        );
    }

    fn compositor_source(
        kind: CompositorSceneSourceKind,
        visible: bool,
    ) -> CompositorSceneSourceStatus {
        CompositorSceneSourceStatus {
            id: format!("{kind:?}"),
            name: "src".to_string(),
            kind,
            state: "referenced".to_string(),
            device_id: None,
            visible,
            transform: crate::protocol::SceneTransform {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
                crop_left: 0.0,
                crop_top: 0.0,
                crop_right: 0.0,
                crop_bottom: 0.0,
            },
            fit: crate::protocol::CompositorSceneSourceFit::Cover,
            mirror: false,
            shape: None,
            image_path: None,
            file_revision: None,
            width: None,
            height: None,
            message: None,
        }
    }

    #[test]
    fn preview_surface_source_maps_visible_screen_before_camera() {
        assert_eq!(
            preview_surface_source_from_compositor_sources(&[
                compositor_source(CompositorSceneSourceKind::TestPattern, true),
                compositor_source(CompositorSceneSourceKind::Camera, true),
                compositor_source(CompositorSceneSourceKind::Screen, true),
            ]),
            Some(PreviewSurfaceSource::Screen)
        );
        assert_eq!(
            preview_surface_source_from_compositor_sources(&[compositor_source(
                CompositorSceneSourceKind::Window,
                true
            )]),
            Some(PreviewSurfaceSource::Window)
        );
        assert_eq!(
            preview_surface_source_from_compositor_sources(&[
                compositor_source(CompositorSceneSourceKind::Screen, false),
                compositor_source(CompositorSceneSourceKind::Camera, true),
            ]),
            Some(PreviewSurfaceSource::Camera)
        );
        assert_eq!(
            preview_surface_source_from_compositor_sources(&[compositor_source(
                CompositorSceneSourceKind::TestPattern,
                true
            )]),
            None
        );
    }

    #[test]
    fn portal_proof_compositor_starts_only_for_visible_portal_layers() {
        let transform = crate::protocol::SceneTransform {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            crop_left: 0.0,
            crop_top: 0.0,
            crop_right: 0.0,
            crop_bottom: 0.0,
        };
        let scene = |kind: SceneSourceKind, device_id: Option<&str>, visible: bool| Scene {
            id: "t".into(),
            name: "t".into(),
            sources: vec![crate::protocol::SceneSource {
                id: "s".into(),
                name: "s".into(),
                kind,
                device_id: device_id.map(str::to_string),
                transform: transform.clone(),
                default_transform: transform.clone(),
                visible,
                locked: false,
            }],
            outputs: vec![],
            background: None,
        };
        assert!(scene_needs_portal_proof_compositor(&scene(
            SceneSourceKind::Screen,
            Some(crate::linux_portal_capture::PORTAL_MONITOR_SOURCE_ID),
            true
        )));
        assert!(scene_needs_portal_proof_compositor(&scene(
            SceneSourceKind::Window,
            Some(crate::linux_portal_capture::PORTAL_WINDOW_SOURCE_ID),
            true
        )));
        assert!(!scene_needs_portal_proof_compositor(&scene(
            SceneSourceKind::Screen,
            Some("screen:screencapturekit:1"),
            true
        )));
        assert!(!scene_needs_portal_proof_compositor(&scene(
            SceneSourceKind::Screen,
            Some(crate::linux_portal_capture::PORTAL_MONITOR_SOURCE_ID),
            false
        )));
        assert!(!scene_needs_portal_proof_compositor(&scene(
            SceneSourceKind::Camera,
            Some("camera:B"),
            true
        )));
    }
}
