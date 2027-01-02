use std::fmt;
#[cfg(any(target_os = "windows", test))]
use std::time::Duration;

use crate::windows_d3d11_device::{DxgiAdapterLuid, WindowsDxgiOutputSelection};

const MAX_POINTER_SHAPE_BYTES: usize = 1024 * 1024;
const MAX_DUPLICATION_RECOVERY_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11CaptureBackend {
    DesktopDuplication,
    WindowsGraphicsCaptureMonitor,
}

impl WindowsD3d11CaptureBackend {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::DesktopDuplication => "desktop-duplication",
            Self::WindowsGraphicsCaptureMonitor => "windows-graphics-capture-monitor",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11CursorMode {
    Embedded,
    Separate,
    ExcludedWgc,
    /// Windows Graphics Capture draws the cursor into the frame itself. Used
    /// when Desktop Duplication cannot run on the session's GPU (issue #906).
    EmbeddedWgc,
    DisabledFallback,
}

impl WindowsD3d11CursorMode {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Embedded => "embedded",
            Self::Separate => "separate",
            Self::ExcludedWgc => "excluded-wgc",
            Self::EmbeddedWgc => "embedded-wgc",
            Self::DisabledFallback => "disabled-fallback",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11CursorPixelsSource {
    DesktopSurface,
    DuplicationPointerShape,
    ExcludedByWindowsGraphicsCapture,
    WindowsGraphicsCaptureSurface,
    LegacyFallback,
}

impl WindowsD3d11CursorPixelsSource {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::DesktopSurface => "desktop-surface",
            Self::DuplicationPointerShape => "duplication-pointer-shape",
            Self::ExcludedByWindowsGraphicsCapture => "excluded-by-wgc",
            Self::WindowsGraphicsCaptureSurface => "wgc-surface",
            Self::LegacyFallback => "legacy-fallback",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11CaptureFallbackReason {
    InvalidScreenId,
    AdapterMismatch,
    OutputUnavailable,
    DesktopDuplicationUnavailable,
    /// `IDXGIOutput1::DuplicateOutput` answered `DXGI_ERROR_UNSUPPORTED` on a
    /// host with more than one hardware GPU. The likely cause is hybrid
    /// graphics (the output is enumerated under the session's adapter while
    /// another GPU drives it), but the HRESULT does not prove it: Windows also
    /// returns it for desktop modes Desktop Duplication does not support.
    DesktopDuplicationCrossAdapter,
    DesktopDuplicationAccessLost,
    DeviceLost,
    ProtectedContent,
    RemoteDesktopUnsupported,
    WgcUnavailable,
    WgcDirect3dInteropUnavailable,
    WgcCursorControlUnavailable,
    WgcCursorExclusionUnconfirmed,
    WgcFramePoolUnavailable,
    TextureContractMismatch,
    RotationNormalizationUnavailable,
    PointerShapeInvalid,
    RecoveryExhausted,
}

impl WindowsD3d11CaptureFallbackReason {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidScreenId => "d3d11-capture-invalid-screen-id",
            Self::AdapterMismatch => "d3d11-capture-adapter-mismatch",
            Self::OutputUnavailable => "d3d11-capture-output-unavailable",
            Self::DesktopDuplicationUnavailable => "d3d11-capture-desktop-duplication-unavailable",
            Self::DesktopDuplicationCrossAdapter => {
                "d3d11-capture-desktop-duplication-cross-adapter"
            }
            Self::DesktopDuplicationAccessLost => "d3d11-capture-desktop-duplication-access-lost",
            Self::DeviceLost => "d3d11-capture-device-lost",
            Self::ProtectedContent => "d3d11-capture-protected-content",
            Self::RemoteDesktopUnsupported => "d3d11-capture-remote-desktop-unsupported",
            Self::WgcUnavailable => "d3d11-capture-wgc-unavailable",
            Self::WgcDirect3dInteropUnavailable => "d3d11-capture-wgc-direct3d-interop-unavailable",
            Self::WgcCursorControlUnavailable => "d3d11-capture-wgc-cursor-control-unavailable",
            Self::WgcCursorExclusionUnconfirmed => "d3d11-capture-wgc-cursor-exclusion-unconfirmed",
            Self::WgcFramePoolUnavailable => "d3d11-capture-wgc-frame-pool-unavailable",
            Self::TextureContractMismatch => "d3d11-capture-texture-contract-mismatch",
            Self::RotationNormalizationUnavailable => {
                "d3d11-capture-rotation-normalization-unavailable"
            }
            Self::PointerShapeInvalid => "d3d11-capture-pointer-shape-invalid",
            Self::RecoveryExhausted => "d3d11-capture-recovery-exhausted",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowsD3d11CaptureError {
    pub(crate) reason: WindowsD3d11CaptureFallbackReason,
    pub(crate) detail: String,
}

impl WindowsD3d11CaptureError {
    fn new(reason: WindowsD3d11CaptureFallbackReason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for WindowsD3d11CaptureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.reason.as_str(), self.detail)
    }
}

impl std::error::Error for WindowsD3d11CaptureError {}

/// `DXGI_ERROR_UNSUPPORTED`, which `IDXGIOutput1::DuplicateOutput` returns
/// when it does not support the current desktop mode or scenario, including
/// a calling device whose adapter does not drive the output.
pub(crate) const DXGI_ERROR_UNSUPPORTED_HRESULT: u32 = 0x887A_0004;

/// Names why `DuplicateOutput` failed at creation. This is a heuristic.
/// `DXGI_ERROR_UNSUPPORTED` on a host with two or more hardware adapters is
/// most likely the hybrid-graphics case (issue #906: a ThinkPad lists its
/// panel under the MX550, most likely because the Iris Xe scans it out), but
/// the HRESULT does not say which GPU drives the panel, and an unsupported
/// desktop mode returns the same code. Either way Windows Graphics Capture is
/// worth trying, and a WGC failure is still reported. On a single-GPU host
/// the same HRESULT stays a plain unavailability.
pub(crate) const fn duplication_create_fallback_reason(
    hresult: u32,
    hardware_adapters: usize,
) -> WindowsD3d11CaptureFallbackReason {
    if hresult == DXGI_ERROR_UNSUPPORTED_HRESULT && hardware_adapters >= 2 {
        WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter
    } else {
        WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WindowsD3d11WgcCursorExclusionProbe {
    pub(crate) graphics_capture_supported: bool,
    pub(crate) direct3d_interop_supported: bool,
    pub(crate) same_adapter: bool,
    pub(crate) cursor_control_supported: bool,
    pub(crate) cursor_disable_set_succeeded: bool,
    pub(crate) cursor_disable_readback_confirmed: bool,
}

impl WindowsD3d11WgcCursorExclusionProbe {
    pub(crate) const fn confirmed(self) -> bool {
        self.graphics_capture_supported
            && self.direct3d_interop_supported
            && self.same_adapter
            && self.cursor_control_supported
            && self.cursor_disable_set_succeeded
            && self.cursor_disable_readback_confirmed
    }

    fn rejection_reason(self) -> WindowsD3d11CaptureFallbackReason {
        if !self.graphics_capture_supported {
            WindowsD3d11CaptureFallbackReason::WgcUnavailable
        } else if !self.direct3d_interop_supported || !self.same_adapter {
            WindowsD3d11CaptureFallbackReason::WgcDirect3dInteropUnavailable
        } else if !self.cursor_control_supported {
            WindowsD3d11CaptureFallbackReason::WgcCursorControlUnavailable
        } else {
            WindowsD3d11CaptureFallbackReason::WgcCursorExclusionUnconfirmed
        }
    }
}

/// The capture the worker opened for a plan, before the worker wraps it in
/// its runtime state.
#[derive(Debug)]
pub(crate) enum WindowsD3d11OpenedCapture<D, W> {
    DesktopDuplication(D),
    WindowsGraphicsCapture(W),
}

/// Opens the capture `plan` names and returns the plan that actually opened
/// beside it, which the session then reports and records as its capture
/// authority. A Desktop Duplication plan whose creation fails with the
/// cross-adapter reason (issue #906) is retried through Windows Graphics
/// Capture with [`WindowsD3d11CapturePlan::wgc_cursor_embedded_fallback`];
/// if WGC cannot open either, the error names both failures. Any other
/// duplication failure is returned as it is. The openers are parameters so
/// the routing is tested without a GPU.
pub(crate) fn open_capture_for_plan<D, W>(
    plan: WindowsD3d11CapturePlan,
    open_duplication: impl FnOnce(WindowsD3d11CapturePlan) -> Result<D, WindowsD3d11CaptureError>,
    open_wgc: impl FnOnce(WindowsD3d11CapturePlan) -> Result<W, WindowsD3d11CaptureError>,
) -> Result<(WindowsD3d11CapturePlan, WindowsD3d11OpenedCapture<D, W>), WindowsD3d11CaptureError> {
    if plan.backend == WindowsD3d11CaptureBackend::WindowsGraphicsCaptureMonitor {
        return open_wgc(plan).map(|capture| {
            (
                plan,
                WindowsD3d11OpenedCapture::WindowsGraphicsCapture(capture),
            )
        });
    }
    let error = match open_duplication(plan) {
        Ok(capture) => return Ok((plan, WindowsD3d11OpenedCapture::DesktopDuplication(capture))),
        Err(error) => error,
    };
    let Some(fallback_plan) = plan.wgc_cursor_embedded_fallback(&error) else {
        return Err(error);
    };
    tracing::warn!(
        "Desktop Duplication could not open output {} on adapter {}: {error}; capturing it through Windows Graphics Capture with the cursor drawn by Windows",
        plan.selection.output_index,
        plan.selection.adapter_luid
    );
    open_wgc(fallback_plan)
        .map(|capture| {
            (
                fallback_plan,
                WindowsD3d11OpenedCapture::WindowsGraphicsCapture(capture),
            )
        })
        .map_err(|wgc_error| WindowsD3d11CaptureError {
            reason: wgc_error.reason,
            detail: format!(
                "{error}; Windows Graphics Capture could not replace it: {}",
                wgc_error.detail
            ),
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11CapturePlan {
    pub(crate) selection: WindowsDxgiOutputSelection,
    pub(crate) generation: u64,
    pub(crate) backend: WindowsD3d11CaptureBackend,
    pub(crate) cursor_requested: bool,
    pub(crate) cursor_mode: Option<WindowsD3d11CursorMode>,
    pub(crate) cursor_pixels_source: Option<WindowsD3d11CursorPixelsSource>,
    pub(crate) cursor_exclusion_guaranteed: bool,
    /// Set when this plan replaced a Desktop Duplication plan that could not
    /// open, naming why. `None` for the backend the session asked for.
    pub(crate) duplication_fallback: Option<WindowsD3d11CaptureFallbackReason>,
}

impl WindowsD3d11CapturePlan {
    /// The plan the capture worker opens instead when Desktop Duplication
    /// cannot run on the session's adapter: the same monitor through Windows
    /// Graphics Capture on the same D3D11 device, with the cursor drawn by
    /// WGC. WGC captures through the desktop compositor, so the GPU driving
    /// the panel does not matter, and the compositor and encoder keep their
    /// adapter. Only the cross-adapter reason routes here; any other
    /// duplication failure stays a failure, so a host that cannot duplicate
    /// for another reason still falls back by name.
    pub(crate) fn wgc_cursor_embedded_fallback(
        self,
        error: &WindowsD3d11CaptureError,
    ) -> Option<Self> {
        if self.backend != WindowsD3d11CaptureBackend::DesktopDuplication
            || error.reason != WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter
        {
            return None;
        }
        Some(Self::wgc_cursor_embedded(
            self.selection,
            self.generation,
            self.cursor_requested,
            error.reason,
        ))
    }

    /// The monitor through Windows Graphics Capture with the cursor drawn by
    /// WGC, in place of a Desktop Duplication that `reason` rules out.
    const fn wgc_cursor_embedded(
        selection: WindowsDxgiOutputSelection,
        generation: u64,
        cursor_requested: bool,
        reason: WindowsD3d11CaptureFallbackReason,
    ) -> Self {
        Self {
            selection,
            generation,
            backend: WindowsD3d11CaptureBackend::WindowsGraphicsCaptureMonitor,
            cursor_requested,
            cursor_mode: Some(WindowsD3d11CursorMode::EmbeddedWgc),
            cursor_pixels_source: Some(
                WindowsD3d11CursorPixelsSource::WindowsGraphicsCaptureSurface,
            ),
            cursor_exclusion_guaranteed: false,
            duplication_fallback: Some(reason),
        }
    }

    /// True for the WGC plan that embeds the cursor instead of excluding it.
    pub(crate) fn is_wgc_cursor_embedded(&self) -> bool {
        self.backend == WindowsD3d11CaptureBackend::WindowsGraphicsCaptureMonitor
            && self.cursor_mode == Some(WindowsD3d11CursorMode::EmbeddedWgc)
            && !self.cursor_exclusion_guaranteed
    }

    /// True for the WGC plan whose cursor exclusion was confirmed before
    /// StartCapture.
    pub(crate) fn is_wgc_cursor_excluded(&self) -> bool {
        self.backend == WindowsD3d11CaptureBackend::WindowsGraphicsCaptureMonitor
            && !self.cursor_requested
            && self.cursor_exclusion_guaranteed
            && self.cursor_mode == Some(WindowsD3d11CursorMode::ExcludedWgc)
    }

    #[cfg(test)]
    pub(crate) fn resolve(
        screen_id: &str,
        capture_cursor: bool,
        session_adapter_luid: DxgiAdapterLuid,
        generation: u64,
        wgc_probe: WindowsD3d11WgcCursorExclusionProbe,
    ) -> Result<Self, WindowsD3d11CaptureError> {
        let selection = WindowsDxgiOutputSelection::resolve(screen_id).map_err(|error| {
            WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::InvalidScreenId,
                error.to_string(),
            )
        })?;
        Self::for_selection(
            selection,
            capture_cursor,
            session_adapter_luid,
            generation,
            wgc_probe,
        )
    }

    pub(crate) fn for_selection(
        selection: WindowsDxgiOutputSelection,
        capture_cursor: bool,
        session_adapter_luid: DxgiAdapterLuid,
        generation: u64,
        wgc_probe: WindowsD3d11WgcCursorExclusionProbe,
    ) -> Result<Self, WindowsD3d11CaptureError> {
        if generation == 0 {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::DeviceLost,
                "capture generation zero is reserved",
            ));
        }
        if selection.adapter_luid != session_adapter_luid {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::AdapterMismatch,
                format!(
                    "screen adapter {} does not match session adapter {}",
                    selection.adapter_luid, session_adapter_luid
                ),
            ));
        }
        if capture_cursor && selection.crosses_adapters() {
            // #3619: the media device is not on the monitor's adapter, so
            // Desktop Duplication can't run there. The same route as a
            // hybrid laptop's (issue #906), known before anything opens.
            return Ok(Self::wgc_cursor_embedded(
                selection,
                generation,
                true,
                WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter,
            ));
        }
        if capture_cursor {
            return Ok(Self {
                selection,
                generation,
                backend: WindowsD3d11CaptureBackend::DesktopDuplication,
                cursor_requested: true,
                cursor_mode: None,
                cursor_pixels_source: None,
                cursor_exclusion_guaranteed: false,
                duplication_fallback: None,
            });
        }
        if !wgc_probe.confirmed() {
            let reason = wgc_probe.rejection_reason();
            return Err(WindowsD3d11CaptureError::new(
                reason,
                "cursor-disabled D3D11 capture requires confirmed WGC monitor cursor exclusion before StartCapture",
            ));
        }
        Ok(Self {
            selection,
            generation,
            backend: WindowsD3d11CaptureBackend::WindowsGraphicsCaptureMonitor,
            cursor_requested: false,
            cursor_mode: Some(WindowsD3d11CursorMode::ExcludedWgc),
            cursor_pixels_source: Some(
                WindowsD3d11CursorPixelsSource::ExcludedByWindowsGraphicsCapture,
            ),
            cursor_exclusion_guaranteed: true,
            duplication_fallback: None,
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WindowsD3d11CaptureDiagnostics {
    pub(crate) generation: u64,
    pub(crate) adapter_luid: u64,
    pub(crate) output_index: u32,
    pub(crate) capture_backend: Option<WindowsD3d11CaptureBackend>,
    pub(crate) cursor_mode: Option<WindowsD3d11CursorMode>,
    pub(crate) cursor_requested: bool,
    pub(crate) cursor_pixels_source: Option<WindowsD3d11CursorPixelsSource>,
    pub(crate) cursor_exclusion_guaranteed: bool,
    pub(crate) acquired_frames: u64,
    pub(crate) published_frames: u64,
    pub(crate) pointer_only_frames: u64,
    pub(crate) coalesced_acquisitions: u64,
    pub(crate) latest_wins_replacements: u64,
    pub(crate) pool_pressure_drops: u64,
    pub(crate) acquisition_timeouts: u64,
    pub(crate) capture_readback_frames: u64,
    /// Frames for which Desktop Duplication masked OS-protected pixels.
    pub(crate) protected_content_masked_frames: u64,
    pub(crate) pointer_shape_uploads: u64,
    pub(crate) pointer_composited_frames: u64,
    pub(crate) wgc_frame_callbacks: u64,
    pub(crate) wgc_frames_drained: u64,
    pub(crate) access_lost_events: u64,
    pub(crate) display_change_events: u64,
    pub(crate) duplication_recreates: u64,
    pub(crate) device_resets: u64,
    pub(crate) timestamp_corrections: u64,
    pub(crate) fallback_reason: Option<WindowsD3d11CaptureFallbackReason>,
    /// Why the running backend is not the Desktop Duplication the session
    /// asked for, while the D3D11 path stays live. `None` when the session's
    /// own backend opened.
    pub(crate) duplication_fallback_reason: Option<WindowsD3d11CaptureFallbackReason>,
}

impl WindowsD3d11CaptureDiagnostics {
    pub(crate) fn for_plan(plan: WindowsD3d11CapturePlan) -> Self {
        Self {
            generation: plan.generation,
            adapter_luid: plan.selection.adapter_luid.as_u64(),
            output_index: plan.selection.output_index,
            capture_backend: Some(plan.backend),
            cursor_mode: plan.cursor_mode,
            cursor_requested: plan.cursor_requested,
            cursor_pixels_source: plan.cursor_pixels_source,
            cursor_exclusion_guaranteed: plan.cursor_exclusion_guaranteed,
            duplication_fallback_reason: plan.duplication_fallback,
            ..Self::default()
        }
    }

    pub(crate) fn set_fallback(&mut self, reason: WindowsD3d11CaptureFallbackReason) {
        self.capture_backend = None;
        self.fallback_reason = Some(reason);
        self.cursor_mode =
            (!self.cursor_requested).then_some(WindowsD3d11CursorMode::DisabledFallback);
        self.cursor_pixels_source =
            (!self.cursor_requested).then_some(WindowsD3d11CursorPixelsSource::LegacyFallback);
        self.cursor_exclusion_guaranteed = false;
    }

    pub(crate) fn record_decision(&mut self, decision: WindowsD3d11CaptureDecision) {
        self.cursor_mode = Some(decision.cursor_mode);
        self.cursor_pixels_source = Some(decision.cursor_pixels_source);
        if decision.publish {
            self.published_frames = self.published_frames.saturating_add(1);
        } else {
            self.coalesced_acquisitions = self.coalesced_acquisitions.saturating_add(1);
        }
        if decision.content_change == Some(WindowsD3d11CaptureContentChange::PointerOnly) {
            self.pointer_only_frames = self.pointer_only_frames.saturating_add(1);
        }
        if decision.composite_pointer {
            self.pointer_composited_frames = self.pointer_composited_frames.saturating_add(1);
        }
        if decision.timestamp_corrected {
            self.timestamp_corrections = self.timestamp_corrections.saturating_add(1);
        }
        if decision.protected_content_masked {
            self.protected_content_masked_frames =
                self.protected_content_masked_frames.saturating_add(1);
        }
    }
}

#[derive(Debug)]
pub(crate) struct WindowsD3d11LatestWinsSlot<T> {
    pending: Option<T>,
    published: u64,
    replacements: u64,
    consumed: u64,
}

impl<T> Default for WindowsD3d11LatestWinsSlot<T> {
    fn default() -> Self {
        Self {
            pending: None,
            published: 0,
            replacements: 0,
            consumed: 0,
        }
    }
}

impl<T> WindowsD3d11LatestWinsSlot<T> {
    pub(crate) fn publish(&mut self, item: T) -> Option<T> {
        self.published = self.published.saturating_add(1);
        let replaced = self.pending.replace(item);
        if replaced.is_some() {
            self.replacements = self.replacements.saturating_add(1);
        }
        replaced
    }

    pub(crate) fn take_latest(&mut self) -> Option<T> {
        let item = self.pending.take();
        if item.is_some() {
            self.consumed = self.consumed.saturating_add(1);
        }
        item
    }

    pub(crate) const fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) const fn published_count(&self) -> u64 {
        self.published
    }

    pub(crate) const fn replacement_count(&self) -> u64 {
        self.replacements
    }

    pub(crate) const fn consumed_count(&self) -> u64 {
        self.consumed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11QpcClock {
    frequency: u64,
    anchor_ticks: i64,
    anchor_micros: u64,
}

impl WindowsD3d11QpcClock {
    pub(crate) fn new(
        frequency: u64,
        anchor_ticks: i64,
        anchor_micros: u64,
    ) -> Result<Self, WindowsD3d11CaptureError> {
        if frequency == 0 {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::DeviceLost,
                "QPC frequency must be non-zero",
            ));
        }
        Ok(Self {
            frequency,
            anchor_ticks,
            anchor_micros,
        })
    }

    pub(crate) fn to_micros(self, ticks: i64) -> Result<u64, WindowsD3d11CaptureError> {
        let delta_ticks = i128::from(ticks) - i128::from(self.anchor_ticks);
        let magnitude_micros = delta_ticks
            .unsigned_abs()
            .checked_mul(1_000_000)
            .and_then(|value| value.checked_div(u128::from(self.frequency)))
            .ok_or_else(|| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::DeviceLost,
                    "QPC timestamp conversion overflowed",
                )
            })?;
        let magnitude_micros = u64::try_from(magnitude_micros).map_err(|error| {
            WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::DeviceLost,
                format!("QPC timestamp is outside the supported range: {error}"),
            )
        })?;
        if delta_ticks < 0 {
            self.anchor_micros
                .checked_sub(magnitude_micros)
                .ok_or_else(|| {
                    WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::DeviceLost,
                        "QPC timestamp predates the session clock origin",
                    )
                })
        } else {
            self.anchor_micros
                .checked_add(magnitude_micros)
                .ok_or_else(|| {
                    WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::DeviceLost,
                        "QPC timestamp exceeds the session clock range",
                    )
                })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WindowsD3d11CaptureTimeline {
    sequence: u64,
    last_qpc_timestamp: i64,
}

impl WindowsD3d11CaptureTimeline {
    const fn new() -> Self {
        Self {
            sequence: 0,
            last_qpc_timestamp: 0,
        }
    }

    fn next(&mut self, candidate_qpc: i64) -> (u64, i64, bool) {
        self.sequence = self.sequence.saturating_add(1);
        let corrected = self.sequence > 1 && candidate_qpc <= self.last_qpc_timestamp;
        let timestamp = if corrected {
            self.last_qpc_timestamp.saturating_add(1)
        } else {
            candidate_qpc.max(1)
        };
        self.last_qpc_timestamp = timestamp;
        (self.sequence, timestamp, corrected)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11PointerObservation {
    pub(crate) visible: bool,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) shape_revision: u64,
}

impl WindowsD3d11PointerObservation {
    const fn effective_visual_changed(self, previous: Option<Self>) -> bool {
        let Some(previous) = previous else {
            return self.visible;
        };
        if self.visible != previous.visible {
            return true;
        }
        self.visible
            && (self.x != previous.x
                || self.y != previous.y
                || self.shape_revision != previous.shape_revision)
    }
}

/// The pointer Desktop Duplication last reported (#3417). Windows fills in
/// `PointerPosition` only for a mouse update (`LastMouseUpdateTime` is not
/// zero). On every other frame it is blank, which reads as a hidden pointer:
/// a pointer that is not moving must keep its last reported state.
///
/// While a Windows Graphics Capture session runs on the display, Windows paints
/// the pointer into the desktop image instead. It says so with a mouse update
/// that hides the pointer, and shows it again, with its shape, when the session
/// ends, so the pointer is never drawn twice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WindowsD3d11PointerTracker {
    visible: bool,
    x: i32,
    y: i32,
}

impl WindowsD3d11PointerTracker {
    /// `shape_revision` is 0 until Windows has sent a shape. Such a pointer
    /// cannot be drawn, so it counts as hidden.
    pub(crate) fn observe(
        &mut self,
        last_mouse_update_qpc: i64,
        reported_visible: bool,
        reported_position: WindowsD3d11Point,
        shape_revision: u64,
    ) -> WindowsD3d11PointerObservation {
        if last_mouse_update_qpc != 0 {
            *self = Self {
                visible: reported_visible,
                x: reported_position.x,
                y: reported_position.y,
            };
        }
        WindowsD3d11PointerObservation {
            visible: self.visible && shape_revision > 0,
            x: self.x,
            y: self.y,
            shape_revision,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11DuplicationObservation {
    pub(crate) last_present_qpc: i64,
    pub(crate) last_mouse_update_qpc: i64,
    pub(crate) accumulated_frames: u32,
    pub(crate) desktop_surface_acquired: bool,
    pub(crate) pointer: WindowsD3d11PointerObservation,
    pub(crate) protected_content_masked_out: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11CaptureContentChange {
    Desktop,
    PointerOnly,
    WindowsGraphicsCaptureFrame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11CaptureDecision {
    pub(crate) publish: bool,
    pub(crate) sequence: Option<u64>,
    pub(crate) qpc_timestamp: Option<i64>,
    /// When Windows presented the desktop this frame shows, whatever the
    /// pointer did since. `None` before the first desktop.
    pub(crate) desktop_qpc: Option<i64>,
    pub(crate) liveness_qpc: i64,
    pub(crate) content_change: Option<WindowsD3d11CaptureContentChange>,
    pub(crate) cursor_mode: WindowsD3d11CursorMode,
    pub(crate) cursor_pixels_source: WindowsD3d11CursorPixelsSource,
    pub(crate) composite_pointer: bool,
    pub(crate) clear_previous_pointer: bool,
    pub(crate) use_cached_uncomposited_desktop: bool,
    pub(crate) timestamp_corrected: bool,
    pub(crate) protected_content_masked: bool,
}

impl WindowsD3d11CaptureDecision {
    /// Every frame of a separate pointer, one that draws none included: the
    /// compositor keeps the clean desktop a later pointer-only frame starts
    /// from. Skipped while the pointer was hidden, that copy went old, and the
    /// returning pointer brought back a desktop no longer on the screen.
    pub(crate) fn passes_the_pointer_compositor(&self) -> bool {
        self.publish && self.cursor_mode == WindowsD3d11CursorMode::Separate
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11CaptureTimestampKind {
    QueryPerformanceCounter,
    SystemRelativeHundredNanoseconds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11CaptureSubmissionMetadata {
    pub(crate) generation: u64,
    pub(crate) adapter_luid: u64,
    pub(crate) output_index: u32,
    pub(crate) capture_backend: WindowsD3d11CaptureBackend,
    pub(crate) sequence: u64,
    pub(crate) source_timestamp: i64,
    /// When the desktop pixels were presented, on `timestamp_kind`'s clock.
    /// `source_timestamp` also counts pointer moves, so a frame dated after a
    /// Show can still hold the desktop from before it: Hide screen judges
    /// this date (plan 210 D8). `None` is undated.
    pub(crate) desktop_timestamp: Option<i64>,
    pub(crate) timestamp_kind: WindowsD3d11CaptureTimestampKind,
    pub(crate) accumulated_frames: u32,
    pub(crate) content_change: WindowsD3d11CaptureContentChange,
    pub(crate) rotation: WindowsD3d11OutputRotation,
    pub(crate) cursor_mode: WindowsD3d11CursorMode,
    pub(crate) cursor_pixels_source: WindowsD3d11CursorPixelsSource,
    pub(crate) cursor_requested: bool,
    pub(crate) cursor_exclusion_guaranteed: bool,
    pub(crate) pointer_shape_revision: u64,
}

impl WindowsD3d11CaptureSubmissionMetadata {
    pub(crate) fn desktop_duplication(
        plan: WindowsD3d11CapturePlan,
        decision: WindowsD3d11CaptureDecision,
        observation: WindowsD3d11DuplicationObservation,
        rotation: WindowsD3d11OutputRotation,
    ) -> Option<Self> {
        Some(Self {
            generation: plan.generation,
            adapter_luid: plan.selection.adapter_luid.as_u64(),
            output_index: plan.selection.output_index,
            capture_backend: WindowsD3d11CaptureBackend::DesktopDuplication,
            sequence: decision.sequence?,
            source_timestamp: decision.qpc_timestamp?,
            desktop_timestamp: decision.desktop_qpc,
            timestamp_kind: WindowsD3d11CaptureTimestampKind::QueryPerformanceCounter,
            accumulated_frames: observation.accumulated_frames,
            content_change: decision.content_change?,
            rotation,
            cursor_mode: decision.cursor_mode,
            cursor_pixels_source: decision.cursor_pixels_source,
            cursor_requested: plan.cursor_requested,
            cursor_exclusion_guaranteed: false,
            pointer_shape_revision: observation.pointer.shape_revision,
        })
    }

    pub(crate) fn windows_graphics_capture(
        plan: WindowsD3d11CapturePlan,
        sequence: u64,
        system_relative_hundred_nanoseconds: i64,
        rotation: WindowsD3d11OutputRotation,
    ) -> Result<Self, WindowsD3d11CaptureError> {
        // Two WGC plans are truthful: the cursor-excluded plan whose
        // exclusion was confirmed before StartCapture, and the cursor-embedded
        // plan that replaced a Desktop Duplication the GPU refused. Anything
        // else would claim a cursor state the capture did not establish.
        let (cursor_mode, cursor_pixels_source) = if plan.is_wgc_cursor_excluded() {
            (
                WindowsD3d11CursorMode::ExcludedWgc,
                WindowsD3d11CursorPixelsSource::ExcludedByWindowsGraphicsCapture,
            )
        } else if plan.is_wgc_cursor_embedded() {
            (
                WindowsD3d11CursorMode::EmbeddedWgc,
                WindowsD3d11CursorPixelsSource::WindowsGraphicsCaptureSurface,
            )
        } else {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::WgcCursorExclusionUnconfirmed,
                "WGC submission metadata requires a confirmed cursor-excluded or cursor-embedded monitor plan",
            ));
        };
        if sequence == 0 || system_relative_hundred_nanoseconds <= 0 {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::WgcUnavailable,
                "WGC submission sequence and source timestamp must be positive",
            ));
        }
        Ok(Self {
            generation: plan.generation,
            adapter_luid: plan.selection.adapter_luid.as_u64(),
            output_index: plan.selection.output_index,
            capture_backend: plan.backend,
            sequence,
            source_timestamp: system_relative_hundred_nanoseconds,
            // Windows composes and dates the whole picture at once.
            desktop_timestamp: Some(system_relative_hundred_nanoseconds),
            timestamp_kind: WindowsD3d11CaptureTimestampKind::SystemRelativeHundredNanoseconds,
            accumulated_frames: 1,
            content_change: WindowsD3d11CaptureContentChange::WindowsGraphicsCaptureFrame,
            rotation,
            cursor_mode,
            cursor_pixels_source,
            cursor_requested: plan.cursor_requested,
            cursor_exclusion_guaranteed: plan.cursor_exclusion_guaranteed,
            pointer_shape_revision: 0,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11DesktopDuplicationState {
    generation: u64,
    capture_cursor: bool,
    cursor_mode: WindowsD3d11CursorMode,
    previous_pointer: Option<WindowsD3d11PointerObservation>,
    has_uncomposited_desktop: bool,
    /// The present the last acquired desktop came with, published or not: a
    /// later pointer-only frame draws on that desktop.
    desktop_qpc: Option<i64>,
    timeline: WindowsD3d11CaptureTimeline,
}

impl WindowsD3d11DesktopDuplicationState {
    pub(crate) fn new(
        generation: u64,
        capture_cursor: bool,
    ) -> Result<Self, WindowsD3d11CaptureError> {
        if generation == 0 {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::DeviceLost,
                "Desktop Duplication state requires a non-zero generation",
            ));
        }
        Ok(Self {
            generation,
            capture_cursor,
            cursor_mode: WindowsD3d11CursorMode::Embedded,
            previous_pointer: None,
            has_uncomposited_desktop: false,
            desktop_qpc: None,
            timeline: WindowsD3d11CaptureTimeline::new(),
        })
    }

    pub(crate) fn reset_for_generation(
        &mut self,
        generation: u64,
    ) -> Result<(), WindowsD3d11CaptureError> {
        *self = Self::new(generation, self.capture_cursor)?;
        Ok(())
    }

    pub(crate) fn observe(
        &mut self,
        observation: WindowsD3d11DuplicationObservation,
    ) -> Result<WindowsD3d11CaptureDecision, WindowsD3d11CaptureError> {
        // Desktop Duplication already masks protected pixels in the returned
        // texture. The remaining desktop pixels are still valid to record, so
        // retain the hardware capture path and surface the condition through
        // diagnostics instead of failing the whole session into CPU fallback.
        let desktop_changed = observation.last_present_qpc > 0;
        if desktop_changed && !observation.desktop_surface_acquired {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable,
                "Desktop Duplication reported a present without an acquired desktop texture",
            ));
        }
        let pointer_changed = observation
            .pointer
            .effective_visual_changed(self.previous_pointer);
        let previous_pointer_visible = self.previous_pointer.is_some_and(|pointer| pointer.visible);

        let (publish, content_change, use_cached_uncomposited_desktop) = if desktop_changed {
            (true, Some(WindowsD3d11CaptureContentChange::Desktop), false)
        } else if self.capture_cursor
            && self.cursor_mode == WindowsD3d11CursorMode::Separate
            && pointer_changed
            && self.has_uncomposited_desktop
        {
            (
                true,
                Some(WindowsD3d11CaptureContentChange::PointerOnly),
                true,
            )
        } else {
            (false, None, false)
        };

        if desktop_changed {
            self.desktop_qpc = Some(observation.last_present_qpc);
            self.cursor_mode = if self.capture_cursor && observation.pointer.visible {
                WindowsD3d11CursorMode::Separate
            } else if self.capture_cursor && self.cursor_mode == WindowsD3d11CursorMode::Separate {
                // A visible-to-hidden transition still has to remove the
                // previously composited pointer from the cached clean desktop.
                WindowsD3d11CursorMode::Separate
            } else {
                WindowsD3d11CursorMode::Embedded
            };
            self.has_uncomposited_desktop = self.cursor_mode == WindowsD3d11CursorMode::Separate;
        }

        let cursor_pixels_source = if self.cursor_mode == WindowsD3d11CursorMode::Separate {
            WindowsD3d11CursorPixelsSource::DuplicationPointerShape
        } else {
            WindowsD3d11CursorPixelsSource::DesktopSurface
        };
        let composite_pointer = publish
            && self.capture_cursor
            && self.cursor_mode == WindowsD3d11CursorMode::Separate
            && observation.pointer.visible;
        let clear_previous_pointer = publish
            && self.cursor_mode == WindowsD3d11CursorMode::Separate
            && previous_pointer_visible
            && !observation.pointer.visible;
        self.previous_pointer = Some(observation.pointer);

        let liveness_qpc = observation
            .last_present_qpc
            .max(observation.last_mouse_update_qpc);
        let (sequence, qpc_timestamp, timestamp_corrected) = if publish {
            let candidate = match content_change {
                Some(WindowsD3d11CaptureContentChange::PointerOnly) => {
                    observation.last_mouse_update_qpc
                }
                _ => observation
                    .last_present_qpc
                    .max(observation.last_mouse_update_qpc),
            };
            let (sequence, timestamp, corrected) = self.timeline.next(candidate);
            (Some(sequence), Some(timestamp), corrected)
        } else {
            (None, None, false)
        };
        Ok(WindowsD3d11CaptureDecision {
            publish,
            sequence,
            qpc_timestamp,
            desktop_qpc: self.desktop_qpc,
            liveness_qpc,
            content_change,
            cursor_mode: self.cursor_mode,
            cursor_pixels_source,
            composite_pointer,
            clear_previous_pointer,
            use_cached_uncomposited_desktop,
            timestamp_corrected,
            protected_content_masked: observation.protected_content_masked_out,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11PointerShapeKind {
    Color,
    Monochrome,
    MaskedColor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11PointerBlendOperation {
    Alpha,
    AndThenXor { plane_height: u32 },
    MaskedColorXor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11PointerShapeDescriptor {
    pub(crate) kind: WindowsD3d11PointerShapeKind,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pitch: u32,
    pub(crate) hotspot_x: i32,
    pub(crate) hotspot_y: i32,
}

impl WindowsD3d11PointerShapeDescriptor {
    pub(crate) fn validate(
        self,
        byte_len: usize,
    ) -> Result<WindowsD3d11PointerBlendOperation, WindowsD3d11CaptureError> {
        if self.width == 0 || self.height == 0 || self.pitch == 0 {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::PointerShapeInvalid,
                "pointer shape dimensions and pitch must be non-zero",
            ));
        }
        if byte_len > MAX_POINTER_SHAPE_BYTES {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::PointerShapeInvalid,
                "pointer shape exceeds the bounded one-MiB upload limit",
            ));
        }
        let required = usize::try_from(self.pitch)
            .ok()
            .and_then(|pitch| {
                usize::try_from(self.height)
                    .ok()
                    .and_then(|height| pitch.checked_mul(height))
            })
            .ok_or_else(|| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::PointerShapeInvalid,
                    "pointer shape byte count overflowed",
                )
            })?;
        if byte_len < required {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::PointerShapeInvalid,
                format!("pointer shape requires {required} bytes but received {byte_len}"),
            ));
        }
        match self.kind {
            WindowsD3d11PointerShapeKind::Color => Ok(WindowsD3d11PointerBlendOperation::Alpha),
            WindowsD3d11PointerShapeKind::MaskedColor => {
                Ok(WindowsD3d11PointerBlendOperation::MaskedColorXor)
            }
            WindowsD3d11PointerShapeKind::Monochrome => {
                if !self.height.is_multiple_of(2) {
                    return Err(WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::PointerShapeInvalid,
                        "monochrome pointer height must contain equal AND/XOR mask planes",
                    ));
                }
                Ok(WindowsD3d11PointerBlendOperation::AndThenXor {
                    plane_height: self.height / 2,
                })
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11OutputRotation {
    Identity,
    Rotate90,
    Rotate180,
    Rotate270,
}

pub(crate) const fn windows_d3d11_rotation_requires_fallback(
    rotation: WindowsD3d11OutputRotation,
) -> bool {
    !matches!(rotation, WindowsD3d11OutputRotation::Identity)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11Point {
    pub(crate) x: i32,
    pub(crate) y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11DuplicationEvent {
    FrameAcquired,
    Timeout,
    AccessLost,
    DisplayChanged,
    DeviceLost,
    Recreated,
    RecreateFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsD3d11DuplicationRecoveryAction {
    Continue,
    RecreateDuplication,
    EndGeneration,
    FallBack(WindowsD3d11CaptureFallbackReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsD3d11DuplicationRecoveryPhase {
    Running,
    Recreating { attempts: u32 },
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11DuplicationRecoveryState {
    generation: u64,
    phase: WindowsD3d11DuplicationRecoveryPhase,
}

impl WindowsD3d11DuplicationRecoveryState {
    pub(crate) fn new(generation: u64) -> Result<Self, WindowsD3d11CaptureError> {
        if generation == 0 {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::DeviceLost,
                "duplication recovery generation zero is reserved",
            ));
        }
        Ok(Self {
            generation,
            phase: WindowsD3d11DuplicationRecoveryPhase::Running,
        })
    }

    pub(crate) fn observe(
        &mut self,
        event: WindowsD3d11DuplicationEvent,
    ) -> WindowsD3d11DuplicationRecoveryAction {
        match (self.phase, event) {
            (
                WindowsD3d11DuplicationRecoveryPhase::Running,
                WindowsD3d11DuplicationEvent::FrameAcquired | WindowsD3d11DuplicationEvent::Timeout,
            ) => WindowsD3d11DuplicationRecoveryAction::Continue,
            (
                WindowsD3d11DuplicationRecoveryPhase::Running,
                WindowsD3d11DuplicationEvent::AccessLost
                | WindowsD3d11DuplicationEvent::DisplayChanged,
            ) => {
                self.phase = WindowsD3d11DuplicationRecoveryPhase::Recreating { attempts: 1 };
                WindowsD3d11DuplicationRecoveryAction::RecreateDuplication
            }
            (
                WindowsD3d11DuplicationRecoveryPhase::Recreating { .. },
                WindowsD3d11DuplicationEvent::Recreated,
            ) => {
                self.phase = WindowsD3d11DuplicationRecoveryPhase::Running;
                WindowsD3d11DuplicationRecoveryAction::Continue
            }
            (
                WindowsD3d11DuplicationRecoveryPhase::Recreating { attempts },
                WindowsD3d11DuplicationEvent::RecreateFailed,
            ) if attempts < MAX_DUPLICATION_RECOVERY_ATTEMPTS => {
                self.phase = WindowsD3d11DuplicationRecoveryPhase::Recreating {
                    attempts: attempts + 1,
                };
                WindowsD3d11DuplicationRecoveryAction::RecreateDuplication
            }
            (
                WindowsD3d11DuplicationRecoveryPhase::Recreating { .. },
                WindowsD3d11DuplicationEvent::RecreateFailed,
            ) => {
                self.phase = WindowsD3d11DuplicationRecoveryPhase::Ended;
                WindowsD3d11DuplicationRecoveryAction::FallBack(
                    WindowsD3d11CaptureFallbackReason::RecoveryExhausted,
                )
            }
            (_, WindowsD3d11DuplicationEvent::DeviceLost) => {
                self.phase = WindowsD3d11DuplicationRecoveryPhase::Ended;
                WindowsD3d11DuplicationRecoveryAction::EndGeneration
            }
            (WindowsD3d11DuplicationRecoveryPhase::Ended, _) => {
                WindowsD3d11DuplicationRecoveryAction::FallBack(
                    WindowsD3d11CaptureFallbackReason::DeviceLost,
                )
            }
            (
                WindowsD3d11DuplicationRecoveryPhase::Recreating { .. },
                WindowsD3d11DuplicationEvent::FrameAcquired
                | WindowsD3d11DuplicationEvent::Timeout
                | WindowsD3d11DuplicationEvent::AccessLost
                | WindowsD3d11DuplicationEvent::DisplayChanged,
            ) => WindowsD3d11DuplicationRecoveryAction::RecreateDuplication,
            (
                WindowsD3d11DuplicationRecoveryPhase::Running,
                WindowsD3d11DuplicationEvent::Recreated
                | WindowsD3d11DuplicationEvent::RecreateFailed,
            ) => WindowsD3d11DuplicationRecoveryAction::Continue,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsD3d11DuplicationFramePhase {
    Idle,
    Acquired { desktop_changed: bool },
    Copied,
    Released,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsD3d11DuplicationFrameContract {
    phase: WindowsD3d11DuplicationFramePhase,
}

impl WindowsD3d11DuplicationFrameContract {
    pub(crate) const fn new() -> Self {
        Self {
            phase: WindowsD3d11DuplicationFramePhase::Idle,
        }
    }

    pub(crate) fn acquired(
        &mut self,
        desktop_changed: bool,
    ) -> Result<(), WindowsD3d11CaptureError> {
        if self.phase != WindowsD3d11DuplicationFramePhase::Idle {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable,
                "Desktop Duplication frame was acquired twice",
            ));
        }
        self.phase = WindowsD3d11DuplicationFramePhase::Acquired { desktop_changed };
        Ok(())
    }

    pub(crate) fn copied(&mut self) -> Result<(), WindowsD3d11CaptureError> {
        if !matches!(
            self.phase,
            WindowsD3d11DuplicationFramePhase::Acquired { .. }
        ) {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::TextureContractMismatch,
                "desktop texture copy did not follow acquisition",
            ));
        }
        self.phase = WindowsD3d11DuplicationFramePhase::Copied;
        Ok(())
    }

    pub(crate) fn released(&mut self) -> Result<(), WindowsD3d11CaptureError> {
        match self.phase {
            WindowsD3d11DuplicationFramePhase::Copied
            | WindowsD3d11DuplicationFramePhase::Acquired {
                desktop_changed: false,
            } => {
                self.phase = WindowsD3d11DuplicationFramePhase::Released;
                Ok(())
            }
            WindowsD3d11DuplicationFramePhase::Acquired {
                desktop_changed: true,
            } => Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::TextureContractMismatch,
                "ReleaseFrame cannot precede the GPU copy for changed desktop pixels",
            )),
            _ => Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable,
                "Desktop Duplication frame release was out of order",
            )),
        }
    }
}

/// How many pictures Windows Graphics Capture has announced. Its callback runs
/// on a thread of Windows' own; the capture owner waits here for the next one.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Default)]
struct FrameArrivals {
    count: std::sync::Mutex<u64>,
    arrived: std::sync::Condvar,
}

#[cfg(any(target_os = "windows", test))]
impl FrameArrivals {
    fn note(&self) {
        let mut count = self
            .count
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *count = count.saturating_add(1);
        self.arrived.notify_all();
    }

    /// The count, at once when it is past `seen` already, else as soon as a
    /// picture arrives, or unchanged after `timeout`.
    fn wait_past(&self, seen: u64, timeout: std::time::Duration) -> u64 {
        let count = self
            .count
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *self
            .arrived
            .wait_timeout_while(count, timeout, |count| *count <= seen)
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .0
    }
}

/// How soon a waiting capture asks Desktop Duplication again.
#[cfg(any(target_os = "windows", test))]
const ASK_AGAIN_AFTER: Duration = Duration::from_micros(500);

/// Asks for a picture until there is an answer or `wait` is over; `ask` says
/// `None` while there is no picture yet, and must not wait itself. A wait
/// inside `AcquireNextFrame` holds the device's multithread lock all along,
/// and the compose and the encoder, which share the device, then wait with
/// it: on a screen with nothing new, three composes in ten began up to 4.9 ms
/// late. Between two asks the lock is free.
#[cfg(any(target_os = "windows", test))]
fn ask_for_a_picture<T>(
    wait: Duration,
    mut ask: impl FnMut() -> Option<T>,
    waited: impl Fn() -> Duration,
    mut pause: impl FnMut(Duration),
) -> Option<T> {
    loop {
        // Read before the ask, so the last one is made when the wait is over.
        let left = wait.saturating_sub(waited());
        let answer = ask();
        if answer.is_some() || left.is_zero() {
            return answer;
        }
        // The ask may have taken a while itself.
        pause(wait.saturating_sub(waited()).min(ASK_AGAIN_AFTER));
    }
}

#[cfg(target_os = "windows")]
mod runtime {
    use super::*;
    use std::marker::PhantomData;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    use crate::windows_d3d11_device::WindowsD3d11Device;
    use crate::windows_displays::{CaptureHold, OpenedBy, ScreenLookupError, ScreenWatch};
    use windows::Foundation::{IClosable, TimeSpan, TypedEventHandler};
    use windows::Graphics::Capture::{
        Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
        GraphicsCaptureSession,
    };
    use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
    use windows::Graphics::DirectX::DirectXPixelFormat;
    use windows::Graphics::SizeInt32;
    use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D};
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_ROTATE90,
        DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_ACCESS_LOST,
        DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_NOT_FOUND,
        DXGI_ERROR_UNSUPPORTED, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
        DXGI_OUTDUPL_POINTER_SHAPE_INFO, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR,
        DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
        IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, IDXGIOutput1,
        IDXGIOutputDuplication, IDXGIResource,
    };
    use windows::Win32::Graphics::Gdi::HMONITOR;
    use windows::Win32::System::WinRT::Direct3D11::{
        CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
    };
    use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
    use windows::core::{IInspectable, Interface, factory};

    struct WindowsD3d11OutputBinding {
        output: IDXGIOutput1,
        monitor: HMONITOR,
        /// Keeps the capture on the chosen monitor from here on.
        watch: ScreenWatch,
        rotation: WindowsD3d11OutputRotation,
        width: u32,
        height: u32,
    }

    fn bind_selected_output(
        device: &WindowsD3d11Device,
        selection: WindowsDxgiOutputSelection,
    ) -> Result<WindowsD3d11OutputBinding, WindowsD3d11CaptureError> {
        if device.adapter_luid() != selection.adapter_luid {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::AdapterMismatch,
                format!(
                    "capture adapter {} does not match media adapter {}",
                    selection.adapter_luid,
                    device.adapter_luid()
                ),
            ));
        }
        let dxgi_device: IDXGIDevice = device.raw_device().cast().map_err(|error| {
            WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable,
                format!("D3D11 device does not expose IDXGIDevice: {error}"),
            )
        })?;
        // SAFETY: the adapter remains owned by the returned COM wrapper and
        // all calls stay on the D3D11 media thread.
        let adapter: IDXGIAdapter = unsafe { dxgi_device.GetAdapter() }.map_err(|error| {
            WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::OutputUnavailable,
                format!("IDXGIDevice::GetAdapter failed: {error}"),
            )
        })?;
        let adapter1: IDXGIAdapter1 = adapter.cast().map_err(|error| {
            WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::OutputUnavailable,
                format!("selected adapter does not expose IDXGIAdapter1: {error}"),
            )
        })?;
        // SAFETY: descriptor storage is returned by DXGI.
        let descriptor = unsafe { adapter1.GetDesc1() }.map_err(|error| {
            WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::OutputUnavailable,
                format!("IDXGIAdapter1::GetDesc1 failed: {error}"),
            )
        })?;
        let actual_luid = (u64::from(descriptor.AdapterLuid.HighPart as u32) << 32)
            | u64::from(descriptor.AdapterLuid.LowPart);
        if actual_luid != selection.adapter_luid.as_u64() {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::AdapterMismatch,
                "the D3D11 device's DXGI adapter LUID changed during capture binding",
            ));
        }
        let display = crate::windows_displays::lookup(selection.screen).map_err(screen_gone)?;
        if display.adapter_luid != selection.monitor_adapter_luid.as_u64() {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::AdapterMismatch,
                "the chosen monitor is on another graphics adapter now",
            ));
        }
        let adapter = if selection.crosses_adapters() {
            hardware_adapter(selection.monitor_adapter_luid)?
        } else {
            adapter
        };
        // SAFETY: the monitor's output index is enumerated on the adapter
        // that drives it; not-found remains a named capability failure.
        let output = unsafe { adapter.EnumOutputs(display.output_index) }.map_err(|error| {
            let reason = if error.code() == DXGI_ERROR_NOT_FOUND {
                WindowsD3d11CaptureFallbackReason::OutputUnavailable
            } else {
                WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable
            };
            WindowsD3d11CaptureError::new(
                reason,
                format!(
                    "DXGI output {} was unavailable: {error}",
                    display.output_index
                ),
            )
        })?;
        // SAFETY: the output descriptor is copied while the output is alive.
        let output_descriptor = unsafe { output.GetDesc() }.map_err(|error| {
            WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::OutputUnavailable,
                format!("IDXGIOutput::GetDesc failed: {error}"),
            )
        })?;
        // This adapter was opened with the session and can list its outputs in
        // an older order: the output must be the monitor's own.
        if output_descriptor.Monitor.0 as isize != display.monitor
            || crate::screen_capture::utf16_z(&output_descriptor.DeviceName).as_deref()
                != Some(display.gdi_name.as_str())
        {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::OutputUnavailable,
                "the adapter's output is not the chosen monitor's",
            ));
        }
        if !output_descriptor.AttachedToDesktop.as_bool() {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::OutputUnavailable,
                "selected DXGI output is not attached to the desktop",
            ));
        }
        // Native pixels, matching the WGC item and duplication textures; the
        // DPI-unaware desktop rectangle is logical on a scaled display.
        let (Some(width), Some(height)) =
            crate::screen_capture::windows_dxgi_output_native_dimensions(&output_descriptor)
        else {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::OutputUnavailable,
                "selected DXGI output has invalid desktop bounds",
            ));
        };
        let rotation = if output_descriptor.Rotation == DXGI_MODE_ROTATION_IDENTITY {
            WindowsD3d11OutputRotation::Identity
        } else if output_descriptor.Rotation == DXGI_MODE_ROTATION_ROTATE90 {
            WindowsD3d11OutputRotation::Rotate90
        } else if output_descriptor.Rotation == DXGI_MODE_ROTATION_ROTATE180 {
            WindowsD3d11OutputRotation::Rotate180
        } else if output_descriptor.Rotation == DXGI_MODE_ROTATION_ROTATE270 {
            WindowsD3d11OutputRotation::Rotate270
        } else {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::OutputUnavailable,
                "selected DXGI output reported an unsupported rotation",
            ));
        };
        Ok(WindowsD3d11OutputBinding {
            output: output.cast().map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable,
                    format!("selected output does not expose IDXGIOutput1: {error}"),
                )
            })?,
            monitor: output_descriptor.Monitor,
            watch: ScreenWatch::new(selection.screen, display, OpenedBy::Monitor),
            rotation,
            width,
            height,
        })
    }

    /// Ends this capture for good: the session then draws the Preview's
    /// pictures, whose capture opens again on the chosen monitor.
    fn screen_moved() -> WindowsD3d11CaptureError {
        WindowsD3d11CaptureError::new(
            WindowsD3d11CaptureFallbackReason::OutputUnavailable,
            crate::windows_graphics_capture::ScreenMoved.to_string(),
        )
    }

    /// An error ends this capture for the whole session, so none of its
    /// pictures can stand while nobody knows whose they are.
    fn on_the_chosen_monitor(hold: CaptureHold) -> Result<(), WindowsD3d11CaptureError> {
        match hold {
            CaptureHold::Publish => Ok(()),
            CaptureHold::Moved => Err(screen_moved()),
            CaptureHold::Stop(error) => Err(screen_gone(error)),
        }
    }

    fn screen_gone(error: ScreenLookupError) -> WindowsD3d11CaptureError {
        WindowsD3d11CaptureError::new(
            WindowsD3d11CaptureFallbackReason::OutputUnavailable,
            error.to_string(),
        )
    }

    struct AcquiredDuplicationFrame<'a> {
        duplication: &'a IDXGIOutputDuplication,
        active: bool,
        contract: WindowsD3d11DuplicationFrameContract,
    }

    impl<'a> AcquiredDuplicationFrame<'a> {
        fn new(
            duplication: &'a IDXGIOutputDuplication,
            desktop_changed: bool,
        ) -> Result<Self, WindowsD3d11CaptureError> {
            let mut contract = WindowsD3d11DuplicationFrameContract::new();
            contract.acquired(desktop_changed)?;
            Ok(Self {
                duplication,
                active: true,
                contract,
            })
        }

        fn mark_copied(&mut self) -> Result<(), WindowsD3d11CaptureError> {
            self.contract.copied()
        }

        fn release(mut self) -> Result<(), WindowsD3d11CaptureError> {
            self.contract.released()?;
            // SAFETY: this guard owns the one outstanding frame for this
            // duplication object. The GPU copy was enqueued before this call.
            let result = unsafe { self.duplication.ReleaseFrame() }.map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::DesktopDuplicationAccessLost,
                    format!("IDXGIOutputDuplication::ReleaseFrame failed: {error}"),
                )
            });
            self.active = false;
            result
        }
    }

    impl Drop for AcquiredDuplicationFrame<'_> {
        fn drop(&mut self) {
            if self.active {
                // SAFETY: fail-closed cleanup for an early-return path. A
                // changed desktop cannot be published because mark_copied was
                // not reached, but the DXGI frame must still be released.
                let _ = unsafe { self.duplication.ReleaseFrame() };
            }
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct WindowsD3d11PointerShapeUpdate {
        pub(crate) descriptor: WindowsD3d11PointerShapeDescriptor,
        pub(crate) bytes: Vec<u8>,
        pub(crate) blend: WindowsD3d11PointerBlendOperation,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct WindowsD3d11RuntimeAcquisition {
        pub(crate) observation: WindowsD3d11DuplicationObservation,
        /// The pointer's current shape, on every acquisition and not only the
        /// one it came with: that one may never be published (#3417).
        pub(crate) pointer_shape: Option<Arc<WindowsD3d11PointerShapeUpdate>>,
        pub(crate) rotation: WindowsD3d11OutputRotation,
        pub(crate) copied_before_release: bool,
    }

    pub(crate) struct WindowsD3d11DesktopDuplicationCapture {
        selection: WindowsDxgiOutputSelection,
        watch: ScreenWatch,
        duplication: IDXGIOutputDuplication,
        rotation: WindowsD3d11OutputRotation,
        diagnostics: WindowsD3d11CaptureDiagnostics,
        pointer: WindowsD3d11PointerTracker,
        /// The last shape Windows sent, kept until it sends another.
        pointer_shape: Option<Arc<WindowsD3d11PointerShapeUpdate>>,
        pointer_shape_revision: u64,
        // Keep every DXGI/D3D owner confined to the media thread even though
        // windows-rs wrappers themselves implement Send/Sync.
        _thread_affinity: PhantomData<Rc<()>>,
    }

    impl fmt::Debug for WindowsD3d11DesktopDuplicationCapture {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter
                .debug_struct("WindowsD3d11DesktopDuplicationCapture")
                .field("selection", &self.selection)
                .field("rotation", &self.rotation)
                .field("diagnostics", &self.diagnostics)
                .finish_non_exhaustive()
        }
    }

    impl WindowsD3d11DesktopDuplicationCapture {
        pub(crate) fn create(
            device: &WindowsD3d11Device,
            plan: WindowsD3d11CapturePlan,
        ) -> Result<Self, WindowsD3d11CaptureError> {
            if plan.backend != WindowsD3d11CaptureBackend::DesktopDuplication {
                return Err(WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable,
                    "Desktop Duplication runtime received a WGC capture plan",
                ));
            }
            let binding = bind_selected_output(device, plan.selection)?;
            if windows_d3d11_rotation_requires_fallback(binding.rotation) {
                return Err(WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::RotationNormalizationUnavailable,
                    format!(
                        "selected output uses {:?} rotation; production D3D11 capture cannot claim live until same-GPU desktop rotation normalization is available",
                        binding.rotation
                    ),
                ));
            }
            // SAFETY: DuplicateOutput receives the same adapter's D3D11
            // device, and the result remains on this media thread.
            let duplication = unsafe { binding.output.DuplicateOutput(device.raw_device()) }
                .map_err(|error| {
                    let refused = error.code() == windows::Win32::Foundation::E_ACCESSDENIED;
                    let mut mapped = map_duplication_create_error(error);
                    if refused {
                        mapped.detail = format!(
                            "{} [{}]",
                            mapped.detail,
                            duplication_refusal_diagnostics(plan.selection)
                        );
                    }
                    mapped
                })?;
            Ok(Self {
                selection: plan.selection,
                watch: binding.watch,
                duplication,
                rotation: binding.rotation,
                diagnostics: WindowsD3d11CaptureDiagnostics::for_plan(plan),
                pointer: WindowsD3d11PointerTracker::default(),
                pointer_shape: None,
                pointer_shape_revision: 0,
                _thread_affinity: PhantomData,
            })
        }

        pub(crate) fn recreate(
            &mut self,
            device: &WindowsD3d11Device,
        ) -> Result<(), WindowsD3d11CaptureError> {
            let binding = bind_selected_output(device, self.selection)?;
            if windows_d3d11_rotation_requires_fallback(binding.rotation) {
                return Err(WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::RotationNormalizationUnavailable,
                    format!(
                        "display recreation observed {:?} rotation; retire this D3D11 generation before fallback",
                        binding.rotation
                    ),
                ));
            }
            // SAFETY: same-adapter recreation stays on the media thread.
            self.duplication = unsafe { binding.output.DuplicateOutput(device.raw_device()) }
                .map_err(map_duplication_create_error)?;
            self.watch = binding.watch;
            self.rotation = binding.rotation;
            self.pointer = WindowsD3d11PointerTracker::default();
            self.pointer_shape = None;
            self.pointer_shape_revision = 0;
            self.diagnostics.duplication_recreates =
                self.diagnostics.duplication_recreates.saturating_add(1);
            Ok(())
        }

        pub(crate) fn acquire_into(
            &mut self,
            device: &WindowsD3d11Device,
            destination: &ID3D11Texture2D,
            timeout_ms: u32,
        ) -> Result<Option<WindowsD3d11RuntimeAcquisition>, WindowsD3d11CaptureError> {
            if device.adapter_luid() != self.selection.adapter_luid {
                return Err(WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::AdapterMismatch,
                    "capture destination device no longer matches the selected adapter",
                ));
            }
            let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource: Option<IDXGIResource> = None;
            let asked_at = Instant::now();
            let acquired = super::ask_for_a_picture(
                Duration::from_millis(u64::from(timeout_ms)),
                // SAFETY: output pointers are initialized and valid for this
                // call.
                || match unsafe {
                    self.duplication
                        .AcquireNextFrame(0, &mut frame_info, &mut resource)
                } {
                    Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => None,
                    answer => Some(answer),
                },
                || asked_at.elapsed(),
                std::thread::sleep,
            );
            match acquired {
                Some(Ok(())) => {}
                None => {
                    self.diagnostics.acquisition_timeouts =
                        self.diagnostics.acquisition_timeouts.saturating_add(1);
                    // No picture: a pulled monitor sends none, so ask anyway.
                    return on_the_chosen_monitor(self.watch.hold()).map(|()| None);
                }
                Some(Err(error)) if error.code() == DXGI_ERROR_ACCESS_LOST => {
                    self.diagnostics.access_lost_events =
                        self.diagnostics.access_lost_events.saturating_add(1);
                    on_the_chosen_monitor(self.watch.hold())?;
                    return Err(WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::DesktopDuplicationAccessLost,
                        format!("Desktop Duplication access was lost: {error}"),
                    ));
                }
                Some(Err(error))
                    if error.code() == DXGI_ERROR_DEVICE_REMOVED
                        || error.code() == DXGI_ERROR_DEVICE_RESET =>
                {
                    self.diagnostics.device_resets =
                        self.diagnostics.device_resets.saturating_add(1);
                    return Err(WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::DeviceLost,
                        format!("D3D11 device was removed during capture: {error}"),
                    ));
                }
                Some(Err(error)) => {
                    return Err(WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable,
                        format!("AcquireNextFrame failed: {error}"),
                    ));
                }
            }
            self.diagnostics.acquired_frames = self.diagnostics.acquired_frames.saturating_add(1);
            let desktop_changed = frame_info.LastPresentTime > 0;
            // Judged before a pixel is copied: the output can be another
            // monitor's after a display change.
            let hold = self.watch.hold();
            let mut guard = AcquiredDuplicationFrame::new(
                &self.duplication,
                desktop_changed && hold == CaptureHold::Publish,
            )?;
            on_the_chosen_monitor(hold)?;
            if desktop_changed {
                let resource = resource.ok_or_else(|| {
                    WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable,
                        "AcquireNextFrame returned no desktop resource for changed pixels",
                    )
                })?;
                let source: ID3D11Texture2D = resource.cast().map_err(|error| {
                    WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::TextureContractMismatch,
                        format!("acquired desktop resource is not a D3D11 texture: {error}"),
                    )
                })?;
                validate_copy_contract(&source, destination)?;
                // SAFETY: both textures belong to this device/adapter and have
                // matching default-resource descriptors. This is a GPU copy;
                // no Map, ReadFromSubresource, or staging resource is used.
                unsafe {
                    device
                        .immediate_context()
                        .CopyResource(destination, &source);
                }
                guard.mark_copied()?;
            }
            if let Some(shape) =
                read_pointer_shape(&self.duplication, frame_info.PointerShapeBufferSize)?
            {
                self.pointer_shape = Some(Arc::new(shape));
                self.pointer_shape_revision = next_pointer_shape_revision();
                self.diagnostics.pointer_shape_uploads =
                    self.diagnostics.pointer_shape_uploads.saturating_add(1);
            }
            let observation = WindowsD3d11DuplicationObservation {
                last_present_qpc: frame_info.LastPresentTime,
                last_mouse_update_qpc: frame_info.LastMouseUpdateTime,
                accumulated_frames: frame_info.AccumulatedFrames,
                desktop_surface_acquired: true,
                pointer: self.pointer.observe(
                    frame_info.LastMouseUpdateTime,
                    frame_info.PointerPosition.Visible.as_bool(),
                    WindowsD3d11Point {
                        x: frame_info.PointerPosition.Position.x,
                        y: frame_info.PointerPosition.Position.y,
                    },
                    self.pointer_shape_revision,
                ),
                protected_content_masked_out: frame_info.ProtectedContentMaskedOut.as_bool(),
            };
            guard.release()?;
            Ok(Some(WindowsD3d11RuntimeAcquisition {
                observation,
                pointer_shape: self.pointer_shape.clone(),
                rotation: self.rotation,
                copied_before_release: desktop_changed,
            }))
        }

        pub(crate) const fn diagnostics(&self) -> WindowsD3d11CaptureDiagnostics {
            self.diagnostics
        }

        pub(crate) fn record_decision(&mut self, decision: WindowsD3d11CaptureDecision) {
            self.diagnostics.record_decision(decision);
        }
    }

    fn validate_copy_contract(
        source: &ID3D11Texture2D,
        destination: &ID3D11Texture2D,
    ) -> Result<(), WindowsD3d11CaptureError> {
        let mut source_desc = D3D11_TEXTURE2D_DESC::default();
        let mut destination_desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: descriptors point to initialized local storage.
        unsafe {
            source.GetDesc(&mut source_desc);
            destination.GetDesc(&mut destination_desc);
        }
        if source_desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
            || destination_desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
            || source_desc.Width != destination_desc.Width
            || source_desc.Height != destination_desc.Height
            || source_desc.ArraySize != 1
            || destination_desc.ArraySize != 1
        {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::TextureContractMismatch,
                format!(
                    "capture copy requires matching single-slice BGRA textures (source={}x{}, destination={}x{})",
                    source_desc.Width,
                    source_desc.Height,
                    destination_desc.Width,
                    destination_desc.Height
                ),
            ));
        }
        Ok(())
    }

    /// Unique across capture owners: a compositor outlives them, and must
    /// never take a new owner's first shape for one it already holds.
    fn next_pointer_shape_revision() -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    fn read_pointer_shape(
        duplication: &IDXGIOutputDuplication,
        byte_count: u32,
    ) -> Result<Option<WindowsD3d11PointerShapeUpdate>, WindowsD3d11CaptureError> {
        if byte_count == 0 {
            return Ok(None);
        }
        let byte_count_usize = usize::try_from(byte_count).map_err(|error| {
            WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::PointerShapeInvalid,
                format!("pointer shape byte count could not be represented: {error}"),
            )
        })?;
        if byte_count_usize > MAX_POINTER_SHAPE_BYTES {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::PointerShapeInvalid,
                "Desktop Duplication pointer shape exceeded the bounded upload size",
            ));
        }
        let mut bytes = vec![0_u8; byte_count_usize];
        let mut required = 0_u32;
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        // SAFETY: the bounded vector is writable for byte_count bytes and all
        // output metadata points to initialized local storage.
        unsafe {
            duplication.GetFramePointerShape(
                byte_count,
                bytes.as_mut_ptr().cast(),
                &mut required,
                &mut info,
            )
        }
        .map_err(|error| {
            WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::PointerShapeInvalid,
                format!("GetFramePointerShape failed: {error}"),
            )
        })?;
        let required_usize = usize::try_from(required).map_err(|error| {
            WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::PointerShapeInvalid,
                format!("pointer shape result size could not be represented: {error}"),
            )
        })?;
        if required_usize > bytes.len() {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::PointerShapeInvalid,
                "GetFramePointerShape required more than the advertised bounded buffer",
            ));
        }
        bytes.truncate(required_usize);
        let kind = if info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32 {
            WindowsD3d11PointerShapeKind::Color
        } else if info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32 {
            WindowsD3d11PointerShapeKind::Monochrome
        } else if info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32 {
            WindowsD3d11PointerShapeKind::MaskedColor
        } else {
            return Err(WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::PointerShapeInvalid,
                format!(
                    "Desktop Duplication returned unknown pointer shape type {}",
                    info.Type
                ),
            ));
        };
        let descriptor = WindowsD3d11PointerShapeDescriptor {
            kind,
            width: info.Width,
            height: info.Height,
            pitch: info.Pitch,
            hotspot_x: info.HotSpot.x,
            hotspot_y: info.HotSpot.y,
        };
        let blend = descriptor.validate(bytes.len())?;
        Ok(Some(WindowsD3d11PointerShapeUpdate {
            descriptor,
            bytes,
            blend,
        }))
    }

    /// Hardware DXGI adapters on this host, in DXGI's order (software adapters
    /// such as the Microsoft Basic Render Driver are left out). Empty when
    /// DXGI cannot be asked, which keeps a `DXGI_ERROR_UNSUPPORTED` a plain
    /// unavailability.
    fn dxgi_hardware_adapters() -> Vec<(DxgiAdapterLuid, IDXGIAdapter1)> {
        // SAFETY: DXGI returns an owned COM interface.
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
            return Vec::new();
        };
        let mut adapters = Vec::new();
        let mut index = 0u32;
        loop {
            // SAFETY: the index is bounded by DXGI's not-found answer.
            let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
                break;
            };
            index = index.saturating_add(1);
            // SAFETY: the adapter interface is valid for the call.
            if let Ok(description) = unsafe { adapter.GetDesc1() }
                && description.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) == 0
            {
                let luid = (u64::from(description.AdapterLuid.HighPart as u32) << 32)
                    | u64::from(description.AdapterLuid.LowPart);
                adapters.push((DxgiAdapterLuid::from_u64(luid), adapter));
            }
        }
        adapters
    }

    /// The hardware adapters' LUIDs, in DXGI's order.
    pub(crate) fn dxgi_hardware_adapter_luids() -> Vec<DxgiAdapterLuid> {
        dxgi_hardware_adapters()
            .into_iter()
            .map(|(luid, _)| luid)
            .collect()
    }

    fn hardware_adapter(luid: DxgiAdapterLuid) -> Result<IDXGIAdapter, WindowsD3d11CaptureError> {
        let adapter = dxgi_hardware_adapters()
            .into_iter()
            .find_map(|(candidate, adapter)| (candidate == luid).then_some(adapter))
            .ok_or_else(|| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::OutputUnavailable,
                    format!("the monitor's DXGI adapter {luid} was not found"),
                )
            })?;
        adapter.cast().map_err(|error| {
            WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::OutputUnavailable,
                format!("DXGI adapter {luid} does not expose IDXGIAdapter: {error}"),
            )
        })
    }

    /// Where an E_ACCESSDENIED from DuplicateOutput comes from, as far as the
    /// process can tell: the same request from a fresh factory, output and
    /// device. Windows refuses Desktop Duplication to every process while
    /// the display is off or the session is locked (issue #1088, measured
    /// on a UHD 620 laptop, where FFmpeg's ddagrab is refused alike), so a
    /// refusal the fresh objects repeat names that; one they do not repeat
    /// lies in the media device or output.
    fn duplication_refusal_diagnostics(selection: WindowsDxgiOutputSelection) -> String {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
        };
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

        fn fresh_duplicate(selection: WindowsDxgiOutputSelection) -> Result<(), i32> {
            let attempt = || -> windows::core::Result<()> {
                let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }?;
                let mut index = 0;
                let adapter = loop {
                    let adapter = unsafe { factory.EnumAdapters1(index) }?;
                    let descriptor = unsafe { adapter.GetDesc1() }?;
                    let luid = (u64::from(descriptor.AdapterLuid.HighPart as u32) << 32)
                        | u64::from(descriptor.AdapterLuid.LowPart);
                    if luid == selection.adapter_luid.as_u64() {
                        break adapter;
                    }
                    index += 1;
                };
                let output: IDXGIOutput1 =
                    unsafe { adapter.EnumOutputs(selection.output_index) }?.cast()?;
                let adapter: IDXGIAdapter = adapter.cast()?;
                let mut device: Option<ID3D11Device> = None;
                unsafe {
                    D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        None,
                    )
                }?;
                let device = device.ok_or_else(|| {
                    windows::core::Error::from_hresult(windows::Win32::Foundation::E_POINTER)
                })?;
                let _duplication = unsafe { output.DuplicateOutput(&device) }?;
                Ok(())
            };
            attempt().map_err(|error| error.code().0)
        }

        match fresh_duplicate(selection) {
            Ok(()) => "a fresh factory, output and device were allowed, so the refusal lies in the media device or output".to_string(),
            Err(code) => format!(
                "a fresh factory, output and device were refused too ({code:#010x}): Windows refuses Desktop Duplication to every process while the display is off or the session is locked"
            ),
        }
    }

    /// Turns a `DuplicateOutput` creation failure into a named capture error.
    /// `DXGI_ERROR_UNSUPPORTED` is classified by the host's hardware adapter
    /// count (see [`duplication_create_fallback_reason`]); access lost and
    /// device removal or reset keep their own reasons; anything else is a
    /// plain Desktop Duplication unavailability.
    fn map_duplication_create_error(error: windows::core::Error) -> WindowsD3d11CaptureError {
        if error.code() == DXGI_ERROR_UNSUPPORTED {
            let hardware_adapters = dxgi_hardware_adapters().len();
            let reason =
                duplication_create_fallback_reason(error.code().0 as u32, hardware_adapters);
            let detail = match reason {
                WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter => format!(
                    "IDXGIOutput1::DuplicateOutput failed: {error}; this host has {hardware_adapters} hardware GPUs, so another GPU most likely drives this output (hybrid graphics), though an unsupported desktop mode returns the same error"
                ),
                _ => format!(
                    "IDXGIOutput1::DuplicateOutput failed: {error}; this host reports {hardware_adapters} hardware GPU(s), so Desktop Duplication does not support the current desktop mode or scenario"
                ),
            };
            return WindowsD3d11CaptureError::new(reason, detail);
        }
        let reason = if error.code() == DXGI_ERROR_ACCESS_LOST {
            WindowsD3d11CaptureFallbackReason::DesktopDuplicationAccessLost
        } else if error.code() == DXGI_ERROR_DEVICE_REMOVED
            || error.code() == DXGI_ERROR_DEVICE_RESET
        {
            WindowsD3d11CaptureFallbackReason::DeviceLost
        } else {
            WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable
        };
        WindowsD3d11CaptureError::new(
            reason,
            format!("IDXGIOutput1::DuplicateOutput failed: {error}"),
        )
    }

    pub(crate) struct WindowsD3d11WgcMonitorCapture {
        selection: WindowsDxgiOutputSelection,
        watch: ScreenWatch,
        rotation: WindowsD3d11OutputRotation,
        item: GraphicsCaptureItem,
        frame_pool: Direct3D11CaptureFramePool,
        session: GraphicsCaptureSession,
        frame_arrived_token: i64,
        item_closed_token: Option<i64>,
        arrivals: Arc<FrameArrivals>,
        drained_callback_count: u64,
        diagnostics: WindowsD3d11CaptureDiagnostics,
        _thread_affinity: PhantomData<Rc<()>>,
    }

    impl fmt::Debug for WindowsD3d11WgcMonitorCapture {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter
                .debug_struct("WindowsD3d11WgcMonitorCapture")
                .field("selection", &self.selection)
                .field("rotation", &self.rotation)
                .field("diagnostics", &self.diagnostics)
                .finish_non_exhaustive()
        }
    }

    /// 8 ms: under the frame time of a 60 Hz or 120 Hz display, so neither
    /// loses a picture to it, while a 240 Hz display delivers only half of
    /// what a take of at most 60 fps would throw away.
    const WGC_MONITOR_MIN_UPDATE_INTERVAL_100NS: i64 = 80_000;

    impl WindowsD3d11WgcMonitorCapture {
        pub(crate) fn create(
            device: &WindowsD3d11Device,
            plan: WindowsD3d11CapturePlan,
        ) -> Result<Self, WindowsD3d11CaptureError> {
            // WGC serves two plans: the cursor-excluded plan the session asks
            // for with the cursor off, and the cursor-embedded plan that
            // replaces a Desktop Duplication the session's GPU refused.
            let cursor_embedded = plan.is_wgc_cursor_embedded();
            if !cursor_embedded && !plan.is_wgc_cursor_excluded() {
                return Err(WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcCursorExclusionUnconfirmed,
                    "WGC monitor capture requires a cursor-excluded or cursor-embedded plan",
                ));
            }
            if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
                return Err(WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcUnavailable,
                    "Windows Graphics Capture is not supported on this host",
                ));
            }
            let binding = bind_selected_output(device, plan.selection)?;
            let item_factory: IGraphicsCaptureItemInterop =
                factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(|error| {
                    WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::WgcUnavailable,
                        format!("GraphicsCaptureItem activation factory is unavailable: {error}"),
                    )
                })?;
            // SAFETY: HMONITOR comes from the exact selected DXGI output and
            // remains valid while display-change recovery owns this session.
            let item: GraphicsCaptureItem =
                unsafe { item_factory.CreateForMonitor(binding.monitor) }.map_err(|error| {
                    WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::WgcUnavailable,
                        format!("CreateForMonitor failed: {error}"),
                    )
                })?;
            let dxgi_device: IDXGIDevice = device.raw_device().cast().map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcDirect3dInteropUnavailable,
                    format!("D3D11 device does not expose IDXGIDevice: {error}"),
                )
            })?;
            // SAFETY: the WinRT device wraps the same DXGI device; no shared
            // handle or second adapter/device is created.
            let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
                .map_err(|error| {
                    WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::WgcDirect3dInteropUnavailable,
                        format!("D3D11 WinRT interop failed: {error}"),
                    )
                })?;
            let direct3d_device: IDirect3DDevice = inspectable.cast().map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcDirect3dInteropUnavailable,
                    format!("WinRT D3D device cast failed: {error}"),
                )
            })?;
            let item_size = item.Size().map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcUnavailable,
                    format!("GraphicsCaptureItem::Size failed: {error}"),
                )
            })?;
            if item_size.Width <= 0 || item_size.Height <= 0 {
                return Err(WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::OutputUnavailable,
                    "WGC monitor item returned invalid dimensions",
                ));
            }
            let expected_size = SizeInt32 {
                Width: i32::try_from(binding.width).unwrap_or(i32::MAX),
                Height: i32::try_from(binding.height).unwrap_or(i32::MAX),
            };
            if item_size != expected_size {
                return Err(WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::OutputUnavailable,
                    format!(
                        "WGC monitor dimensions {}x{} do not match DXGI output {}x{}",
                        item_size.Width, item_size.Height, binding.width, binding.height
                    ),
                ));
            }
            let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &direct3d_device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                item_size,
            )
            .map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcFramePoolUnavailable,
                    format!("CreateFreeThreaded frame pool failed: {error}"),
                )
            })?;
            let session = frame_pool.CreateCaptureSession(&item).map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcUnavailable,
                    format!("CreateCaptureSession failed: {error}"),
                )
            })?;
            session
                .SetIsCursorCaptureEnabled(cursor_embedded)
                .map_err(|error| {
                    WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::WgcCursorControlUnavailable,
                        format!("setting IsCursorCaptureEnabled={cursor_embedded} failed: {error}"),
                    )
                })?;
            let cursor_enabled = session.IsCursorCaptureEnabled().map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcCursorControlUnavailable,
                    format!("reading IsCursorCaptureEnabled failed: {error}"),
                )
            })?;
            if cursor_enabled != cursor_embedded {
                return Err(if cursor_embedded {
                    WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::WgcCursorControlUnavailable,
                        "WGC cursor-enable property read back false before StartCapture",
                    )
                } else {
                    WindowsD3d11CaptureError::new(
                        WindowsD3d11CaptureFallbackReason::WgcCursorExclusionUnconfirmed,
                        "WGC cursor-disable property read back true before StartCapture",
                    )
                });
            }
            // Without this, Windows draws its yellow capture border on the
            // display, where any Desktop Duplication of it records the border.
            // A missing property on older Windows 10 is not fatal.
            if let Err(reason) = crate::windows_graphics_capture::turn_off_capture_border(&session)
            {
                tracing::warn!(
                    reason = %reason,
                    "WGC monitor capture keeps the yellow capture border; other captures of this display may record it"
                );
            }
            // Windows holds a capture to one picture per 16.7 ms unless told
            // otherwise. On a 60 Hz display that drops every picture that comes
            // a hair early: a 60 fps take got 46 new ones a second (#3619).
            // Windows before the property keeps its own pace.
            let _ = session.SetMinUpdateInterval(TimeSpan {
                Duration: WGC_MONITOR_MIN_UPDATE_INTERVAL_100NS,
            });
            let arrivals = Arc::new(FrameArrivals::default());
            let arrived = arrivals.clone();
            let handler = TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
                move |_sender, _args| {
                    arrived.note();
                    Ok(())
                },
            );
            let frame_arrived_token = frame_pool.FrameArrived(&handler).map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcFramePoolUnavailable,
                    format!("registering WGC FrameArrived callback failed: {error}"),
                )
            })?;
            // B7: Windows closes a capture item when its display or window goes
            // away. The pool then delivers nothing more and raises no error,
            // so mark the session's capture disturbed: its quality check keeps
            // the plain freeze rule. A failed registration only loses that.
            let item_closed_token = item
                .Closed(
                    &TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(|_item, _args| {
                        crate::diagnostics::mark_session_capture_disturbed();
                        Ok(())
                    }),
                )
                .ok();
            // Cursor exclusion was set and read back before this call. No GPU
            // work occurs in FrameArrived; the media thread drains frames.
            session.StartCapture().map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcUnavailable,
                    format!("GraphicsCaptureSession::StartCapture failed: {error}"),
                )
            })?;
            Ok(Self {
                selection: plan.selection,
                watch: binding.watch,
                rotation: binding.rotation,
                item,
                frame_pool,
                session,
                frame_arrived_token,
                item_closed_token,
                arrivals,
                drained_callback_count: 0,
                diagnostics: WindowsD3d11CaptureDiagnostics::for_plan(plan),
                _thread_affinity: PhantomData,
            })
        }

        pub(crate) fn copy_latest_into(
            &mut self,
            device: &WindowsD3d11Device,
            destination: &ID3D11Texture2D,
            timeout_ms: u32,
        ) -> Result<Option<i64>, WindowsD3d11CaptureError> {
            if device.adapter_luid() != self.selection.adapter_luid {
                return Err(WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::AdapterMismatch,
                    "WGC frame destination no longer matches the selected adapter",
                ));
            }
            // Desktop Duplication's `AcquireNextFrame` waits the same way: a
            // request made just before the refresh would find nothing, and
            // the next one two pictures (#3615).
            let callback_count = self.arrivals.wait_past(
                self.drained_callback_count,
                std::time::Duration::from_millis(u64::from(timeout_ms)),
            );
            self.diagnostics.wgc_frame_callbacks = callback_count;
            if callback_count == self.drained_callback_count {
                // No picture: a pulled monitor sends none, so ask anyway.
                return on_the_chosen_monitor(self.watch.hold()).map(|()| None);
            }
            let mut latest: Option<Direct3D11CaptureFrame> = None;
            let pending_callbacks = callback_count.saturating_sub(self.drained_callback_count);
            for _ in 0..pending_callbacks {
                let frame = match self.frame_pool.TryGetNextFrame() {
                    Ok(frame) => frame,
                    Err(_) => break,
                };
                if let Some(previous) = latest.replace(frame) {
                    let _ = previous.Close();
                    self.diagnostics.wgc_frames_drained =
                        self.diagnostics.wgc_frames_drained.saturating_add(1);
                    self.diagnostics.latest_wins_replacements =
                        self.diagnostics.latest_wins_replacements.saturating_add(1);
                }
            }
            self.drained_callback_count = callback_count;
            let Some(frame) = latest else {
                return Ok(None);
            };
            if let Err(error) = on_the_chosen_monitor(self.watch.hold()) {
                let _ = frame.Close();
                return Err(error);
            }
            let timestamp = frame.SystemRelativeTime().map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcUnavailable,
                    format!("WGC frame timestamp was unavailable: {error}"),
                )
            })?;
            let surface = frame.Surface().map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcDirect3dInteropUnavailable,
                    format!("WGC frame surface was unavailable: {error}"),
                )
            })?;
            let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcDirect3dInteropUnavailable,
                    format!("WGC surface does not expose DXGI interface access: {error}"),
                )
            })?;
            // SAFETY: the interface access object returns the frame's own
            // D3D11 texture, which is copied on the media thread before Close.
            let source: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcDirect3dInteropUnavailable,
                    format!("WGC surface does not expose ID3D11Texture2D: {error}"),
                )
            })?;
            validate_copy_contract(&source, destination)?;
            // SAFETY: same-device matching BGRA textures; GPU-only copy.
            unsafe {
                device
                    .immediate_context()
                    .CopyResource(destination, &source);
            }
            frame.Close().map_err(|error| {
                WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcUnavailable,
                    format!("closing WGC frame failed: {error}"),
                )
            })?;
            self.diagnostics.acquired_frames = self.diagnostics.acquired_frames.saturating_add(1);
            self.diagnostics.published_frames = self.diagnostics.published_frames.saturating_add(1);
            Ok(Some(timestamp.Duration))
        }

        pub(crate) const fn diagnostics(&self) -> WindowsD3d11CaptureDiagnostics {
            self.diagnostics
        }

        pub(crate) const fn rotation(&self) -> WindowsD3d11OutputRotation {
            self.rotation
        }
    }

    impl Drop for WindowsD3d11WgcMonitorCapture {
        fn drop(&mut self) {
            if let Some(token) = self.item_closed_token.take() {
                let _ = self.item.RemoveClosed(token);
            }
            let _ = self.frame_pool.RemoveFrameArrived(self.frame_arrived_token);
            let _ = self
                .session
                .cast::<IClosable>()
                .and_then(|value| value.Close());
            let _ = self.frame_pool.Close();
            let _ = self
                .item
                .cast::<IClosable>()
                .and_then(|value| value.Close());
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(unused_imports)]
pub(crate) use runtime::{
    WindowsD3d11DesktopDuplicationCapture, WindowsD3d11PointerShapeUpdate,
    WindowsD3d11RuntimeAcquisition, WindowsD3d11WgcMonitorCapture, dxgi_hardware_adapter_luids,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// What `ask_for_a_picture` did with `wait` when a picture arrives after
    /// `arrives`: its answer, and when it asked.
    fn asked(wait: Duration, arrives: Duration) -> (Option<Duration>, Vec<Duration>) {
        asked_slowly(wait, arrives, Duration::ZERO)
    }

    /// As [`asked`], when each ask itself takes `ask_takes`.
    fn asked_slowly(
        wait: Duration,
        arrives: Duration,
        ask_takes: Duration,
    ) -> (Option<Duration>, Vec<Duration>) {
        let clock = std::cell::Cell::new(Duration::ZERO);
        let mut asks = Vec::new();
        let answer = ask_for_a_picture(
            wait,
            || {
                let asked_at = clock.get();
                asks.push(asked_at);
                clock.set(asked_at + ask_takes);
                (asked_at >= arrives).then_some(asked_at)
            },
            || clock.get(),
            |pause| clock.set(clock.get() + pause),
        );
        (answer, asks)
    }

    /// The wait is made of pauses between asks, when nothing holds the
    /// device's lock, and a picture is taken within one pause of arriving.
    #[test]
    fn windows_d3d11_capture_waits_between_asks_and_takes_a_late_picture() {
        let wait = Duration::from_millis(4);
        for arrives_us in (0..=4_000).step_by(125) {
            let arrives = Duration::from_micros(arrives_us);
            let (answer, asks) = asked(wait, arrives);
            let taken = answer.expect("a picture inside the wait is taken");
            assert!(taken - arrives < ASK_AGAIN_AFTER, "{arrives:?}: {taken:?}");
            assert_eq!(asks.last(), Some(&taken), "no ask after the answer");
        }
        assert_eq!(asked(wait, Duration::ZERO).1, [Duration::ZERO]);
    }

    #[test]
    fn windows_d3d11_capture_gives_up_when_the_wait_is_over() {
        let wait = Duration::from_micros(4_200);
        let (answer, asks) = asked(wait, Duration::MAX);
        assert_eq!(answer, None);
        assert_eq!(asks.last(), Some(&wait), "one last ask as the wait ends");
        assert_eq!(asks.len(), 10);
        assert_eq!(asked(Duration::ZERO, Duration::MAX).1, [Duration::ZERO]);

        // A slow ask, as when another thread has the device, counts as wait:
        // after one that ends past the wait, the last comes at once.
        for ask_takes_us in (50..=1_000).step_by(50) {
            let ask_takes = Duration::from_micros(ask_takes_us);
            let (_, asks) = asked_slowly(wait, Duration::MAX, ask_takes);
            let [.., before, last] = asks[..] else {
                panic!("one ask only: {asks:?}");
            };
            assert_eq!(last, wait.max(before + ask_takes), "{ask_takes:?}");
        }
    }

    fn adapter() -> DxgiAdapterLuid {
        DxgiAdapterLuid::from_u64(0x3f1)
    }

    fn confirmed_wgc_probe() -> WindowsD3d11WgcCursorExclusionProbe {
        WindowsD3d11WgcCursorExclusionProbe {
            graphics_capture_supported: true,
            direct3d_interop_supported: true,
            same_adapter: true,
            cursor_control_supported: true,
            cursor_disable_set_succeeded: true,
            cursor_disable_readback_confirmed: true,
        }
    }

    fn pointer(
        visible: bool,
        x: i32,
        y: i32,
        shape_revision: u64,
    ) -> WindowsD3d11PointerObservation {
        WindowsD3d11PointerObservation {
            visible,
            x,
            y,
            shape_revision,
        }
    }

    fn duplication_observation(
        present: i64,
        mouse: i64,
        pointer: WindowsD3d11PointerObservation,
    ) -> WindowsD3d11DuplicationObservation {
        WindowsD3d11DuplicationObservation {
            last_present_qpc: present,
            last_mouse_update_qpc: mouse,
            accumulated_frames: u32::from(present > 0),
            desktop_surface_acquired: true,
            pointer,
            protected_content_masked_out: false,
        }
    }

    #[test]
    fn windows_d3d11_capture_selects_cursor_safe_backend() {
        let cursor_enabled = WindowsD3d11CapturePlan::resolve(
            "screen:dxgi:00000000000003f1:2",
            true,
            adapter(),
            7,
            WindowsD3d11WgcCursorExclusionProbe::default(),
        )
        .expect("cursor-enabled display capture should use Desktop Duplication");
        assert_eq!(
            cursor_enabled.backend,
            WindowsD3d11CaptureBackend::DesktopDuplication
        );
        assert!(!cursor_enabled.cursor_exclusion_guaranteed);

        let cursor_disabled = WindowsD3d11CapturePlan::resolve(
            "screen:dxgi:00000000000003f1:2",
            false,
            adapter(),
            7,
            confirmed_wgc_probe(),
        )
        .expect("confirmed cursor-disabled capture should use WGC");
        assert_eq!(
            cursor_disabled.backend,
            WindowsD3d11CaptureBackend::WindowsGraphicsCaptureMonitor
        );
        assert_eq!(
            cursor_disabled.cursor_mode,
            Some(WindowsD3d11CursorMode::ExcludedWgc)
        );
        assert!(cursor_disabled.cursor_exclusion_guaranteed);
        let submission = WindowsD3d11CaptureSubmissionMetadata::windows_graphics_capture(
            cursor_disabled,
            1,
            10_000,
            WindowsD3d11OutputRotation::Identity,
        )
        .expect("confirmed WGC plan produces scalar submission metadata");
        assert_eq!(
            submission.timestamp_kind,
            WindowsD3d11CaptureTimestampKind::SystemRelativeHundredNanoseconds
        );
        assert_eq!(submission.adapter_luid, adapter().as_u64());
        assert!(submission.cursor_exclusion_guaranteed);

        let mismatch = WindowsD3d11CapturePlan::resolve(
            "screen:dxgi:00000000000003f1:2",
            true,
            DxgiAdapterLuid::from_u64(0x3f2),
            7,
            confirmed_wgc_probe(),
        )
        .expect_err("cross-adapter capture must fail closed");
        assert_eq!(
            mismatch.reason,
            WindowsD3d11CaptureFallbackReason::AdapterMismatch
        );
    }

    #[test]
    fn windows_d3d11_capture_latest_wins_is_bounded() {
        let mut slot = WindowsD3d11LatestWinsSlot::default();
        assert_eq!(slot.publish(1_u64), None);
        assert_eq!(slot.publish(2), Some(1));
        assert_eq!(slot.publish(3), Some(2));
        assert!(slot.is_pending());
        assert_eq!(slot.take_latest(), Some(3));
        assert!(!slot.is_pending());
        assert_eq!(slot.published_count(), 3);
        assert_eq!(slot.replacement_count(), 2);
        assert_eq!(slot.consumed_count(), 1);
    }

    #[test]
    fn windows_d3d11_capture_qpc_timestamps_are_monotonic() {
        let clock = WindowsD3d11QpcClock::new(10_000_000, 1_000, 50_000).expect("valid QPC clock");
        assert_eq!(clock.to_micros(1_010).expect("later timestamp"), 50_001);
        assert_eq!(clock.to_micros(990).expect("earlier timestamp"), 49_999);

        let mut timeline = WindowsD3d11CaptureTimeline::new();
        assert_eq!(timeline.next(100), (1, 100, false));
        assert_eq!(timeline.next(100), (2, 101, true));
        assert_eq!(timeline.next(99), (3, 102, true));
        assert_eq!(timeline.next(110), (4, 110, false));
    }

    /// Plan 210 D8: after a Show, a frame may only go on air when its desktop
    /// was presented after it. A mouse move dates the frame, not the desktop.
    #[test]
    fn windows_d3d11_capture_dates_the_desktop_apart_from_the_pointer() {
        let plan = WindowsD3d11CapturePlan::resolve(
            "screen:dxgi:00000000000003f1:2",
            true,
            adapter(),
            7,
            WindowsD3d11WgcCursorExclusionProbe::default(),
        )
        .expect("Desktop Duplication");
        let mut state = WindowsD3d11DesktopDuplicationState::new(7, true).expect("valid state");
        let mut frame = |present, mouse, x| {
            let observation = duplication_observation(present, mouse, pointer(true, x, 30, 1));
            let decision = state.observe(observation).expect("a frame");
            WindowsD3d11CaptureSubmissionMetadata::desktop_duplication(
                plan,
                decision,
                observation,
                WindowsD3d11OutputRotation::Identity,
            )
            .map(|metadata| (metadata.source_timestamp, metadata.desktop_timestamp))
        };
        // Presented at 100, the mouse moved at 250: one acquisition.
        assert_eq!(frame(100, 250, 20), Some((250, Some(100))));
        // The mouse alone, drawn on the desktop of 100.
        assert_eq!(frame(0, 300, 21), Some((300, Some(100))));
        assert_eq!(frame(400, 390, 22), Some((400, Some(400))));
    }

    #[test]
    fn windows_d3d11_capture_pointer_ownership_is_exactly_once() {
        let mut state = WindowsD3d11DesktopDuplicationState::new(1, true).expect("valid state");
        let separate = state
            .observe(duplication_observation(100, 90, pointer(true, 20, 30, 1)))
            .expect("separate pointer frame");
        assert_eq!(separate.cursor_mode, WindowsD3d11CursorMode::Separate);
        assert_eq!(
            separate.cursor_pixels_source,
            WindowsD3d11CursorPixelsSource::DuplicationPointerShape
        );
        assert!(separate.composite_pointer);

        let hidden = state
            .observe(duplication_observation(0, 110, pointer(false, 20, 30, 1)))
            .expect("pointer removal");
        assert_eq!(
            hidden.content_change,
            Some(WindowsD3d11CaptureContentChange::PointerOnly)
        );
        assert!(!hidden.composite_pointer);
        assert!(hidden.clear_previous_pointer);

        let mut embedded = WindowsD3d11DesktopDuplicationState::new(2, true).expect("valid state");
        let embedded_frame = embedded
            .observe(duplication_observation(200, 190, pointer(false, 0, 0, 0)))
            .expect("embedded frame");
        assert_eq!(embedded_frame.cursor_mode, WindowsD3d11CursorMode::Embedded);
        assert_eq!(
            embedded_frame.cursor_pixels_source,
            WindowsD3d11CursorPixelsSource::DesktopSurface
        );
        assert!(!embedded_frame.composite_pointer);
    }

    /// One frame as Windows reports it, through the tracker the capture uses.
    /// `mouse` is `None` when the mouse was not updated: Windows then leaves
    /// the pointer blank.
    fn reported(
        tracker: &mut WindowsD3d11PointerTracker,
        present: i64,
        mouse: Option<(i64, bool, i32, i32)>,
        shape_revision: u64,
    ) -> WindowsD3d11DuplicationObservation {
        let (qpc, visible, x, y) = mouse.unwrap_or((0, false, 0, 0));
        let pointer = tracker.observe(qpc, visible, WindowsD3d11Point { x, y }, shape_revision);
        duplication_observation(present, qpc, pointer)
    }

    /// #3417: the frames a real duplication starts with. The first brings the
    /// pointer and its shape but no desktop; desktop frames follow with a
    /// blank pointer.
    #[test]
    fn windows_d3d11_capture_keeps_drawing_a_pointer_that_does_not_move() {
        let mut state = WindowsD3d11DesktopDuplicationState::new(1, true).expect("valid state");
        let mut tracker = WindowsD3d11PointerTracker::default();
        let first = state
            .observe(reported(&mut tracker, 0, Some((90, true, 20, 30)), 1))
            .expect("pointer before any desktop");
        assert!(!first.publish, "there is no desktop to draw it on yet");

        for present in [100, 200, 300] {
            let observation = reported(&mut tracker, present, None, 1);
            assert_eq!(observation.pointer, pointer(true, 20, 30, 1));
            let desktop = state.observe(observation).expect("desktop frame");
            assert!(desktop.publish);
            assert!(desktop.composite_pointer, "the pointer is still there");
            assert!(!desktop.clear_previous_pointer);
        }

        let idle = state
            .observe(reported(&mut tracker, 0, None, 1))
            .expect("nothing changed");
        assert!(!idle.publish);

        let hidden = state
            .observe(reported(&mut tracker, 0, Some((400, false, 0, 0)), 1))
            .expect("Windows hides the pointer");
        assert!(hidden.publish && hidden.clear_previous_pointer);
        let after = state
            .observe(reported(&mut tracker, 500, None, 1))
            .expect("desktop frame after the hide");
        assert!(!after.composite_pointer, "a hidden pointer stays hidden");
    }

    /// #3417: the pointer hides, the screen changes, and the pointer comes back
    /// over a screen that is still. The desktop it is drawn on is the clean
    /// copy, which has to be the last one Windows sent.
    #[test]
    fn windows_d3d11_capture_draws_a_returning_pointer_on_the_latest_desktop() {
        let mut state = WindowsD3d11DesktopDuplicationState::new(1, true).expect("valid state");
        let mut tracker = WindowsD3d11PointerTracker::default();
        let mut on_screen = 0;
        let mut clean_copy = None;
        for (present, mouse, pointer_only) in [
            (100, Some((90, true, 20, 30)), false),
            (0, Some((110, false, 0, 0)), true),
            (200, None, false),
            (300, None, false),
            (0, Some((310, true, 20, 30)), true),
        ] {
            let decision = state
                .observe(reported(&mut tracker, present, mouse, 1))
                .expect("a frame");
            assert!(decision.publish);
            assert_eq!(decision.use_cached_uncomposited_desktop, pointer_only);
            if present > 0 {
                on_screen = present;
            }
            // As the pointer compositor does with a frame it is handed.
            if decision.passes_the_pointer_compositor() && present > 0 {
                clean_copy = Some(present);
            }
            if pointer_only {
                assert!(decision.passes_the_pointer_compositor());
                assert_eq!(clean_copy, Some(on_screen), "an older desktop came back");
            }
        }

        // A capture that never had a separate pointer pays for no copy.
        let mut embedded = WindowsD3d11DesktopDuplicationState::new(2, true).expect("valid state");
        let frame = embedded
            .observe(duplication_observation(100, 0, pointer(false, 0, 0, 0)))
            .expect("embedded frame");
        assert!(frame.publish && !frame.passes_the_pointer_compositor());
    }

    #[test]
    fn windows_d3d11_capture_draws_no_pointer_before_its_shape_arrives() {
        let mut state = WindowsD3d11DesktopDuplicationState::new(1, true).expect("valid state");
        let mut tracker = WindowsD3d11PointerTracker::default();
        let shapeless = state
            .observe(reported(&mut tracker, 100, Some((90, true, 20, 30)), 0))
            .expect("a pointer without a shape never stops the capture");
        assert!(shapeless.publish);
        assert!(!shapeless.composite_pointer);

        let shaped = state
            .observe(reported(&mut tracker, 200, Some((190, true, 20, 30)), 1))
            .expect("the shape arrived");
        assert!(shaped.composite_pointer);
    }

    #[test]
    fn windows_d3d11_capture_keeps_recording_when_windows_masks_protected_content() {
        let mut state = WindowsD3d11DesktopDuplicationState::new(1, true).expect("valid state");
        let mut observation = duplication_observation(100, 90, pointer(false, 0, 0, 0));
        observation.protected_content_masked_out = true;

        let decision = state
            .observe(observation)
            .expect("the unprotected desktop pixels remain recordable");

        assert!(decision.publish);
        assert!(decision.protected_content_masked);
        let mut diagnostics = WindowsD3d11CaptureDiagnostics::default();
        diagnostics.record_decision(decision);
        assert_eq!(diagnostics.protected_content_masked_frames, 1);
    }

    #[test]
    fn windows_d3d11_capture_pointer_only_publication_is_truthful() {
        let mut state = WindowsD3d11DesktopDuplicationState::new(1, true).expect("valid state");
        state
            .observe(duplication_observation(100, 95, pointer(true, 10, 10, 1)))
            .expect("initial desktop");

        let moved = state
            .observe(duplication_observation(0, 120, pointer(true, 11, 10, 1)))
            .expect("moving pointer");
        assert!(moved.publish);
        assert_eq!(
            moved.content_change,
            Some(WindowsD3d11CaptureContentChange::PointerOnly)
        );
        assert!(moved.use_cached_uncomposited_desktop);
        let mut diagnostics = WindowsD3d11CaptureDiagnostics::default();
        diagnostics.record_decision(moved);
        assert_eq!(diagnostics.published_frames, 1);
        assert_eq!(diagnostics.pointer_only_frames, 1);
        assert_eq!(diagnostics.pointer_composited_frames, 1);

        let unchanged = state
            .observe(duplication_observation(0, 130, pointer(true, 11, 10, 1)))
            .expect("unchanged pointer");
        assert!(!unchanged.publish);

        let hidden_motion = state
            .observe(duplication_observation(0, 140, pointer(false, 11, 10, 1)))
            .expect("visible-to-hidden removal");
        assert!(hidden_motion.publish);
        let hidden_unchanged = state
            .observe(duplication_observation(0, 150, pointer(false, 99, 99, 2)))
            .expect("hidden pointer movement");
        assert!(!hidden_unchanged.publish);

        let mut embedded = WindowsD3d11DesktopDuplicationState::new(2, true).expect("valid state");
        embedded
            .observe(duplication_observation(200, 190, pointer(false, 0, 0, 0)))
            .expect("embedded desktop");
        let embedded_pointer_notice = embedded
            .observe(duplication_observation(0, 220, pointer(true, 5, 5, 1)))
            .expect("embedded pointer notice");
        assert!(
            !embedded_pointer_notice.publish,
            "embedded mode requires a newly acquired desktop surface"
        );
    }

    #[test]
    fn windows_d3d11_capture_recovers_duplication_access_loss() {
        let mut recovery = WindowsD3d11DuplicationRecoveryState::new(9).expect("valid generation");
        assert_eq!(
            recovery.observe(WindowsD3d11DuplicationEvent::Timeout),
            WindowsD3d11DuplicationRecoveryAction::Continue
        );
        assert_eq!(
            recovery.observe(WindowsD3d11DuplicationEvent::AccessLost),
            WindowsD3d11DuplicationRecoveryAction::RecreateDuplication
        );
        assert_eq!(
            recovery.observe(WindowsD3d11DuplicationEvent::RecreateFailed),
            WindowsD3d11DuplicationRecoveryAction::RecreateDuplication
        );
        assert_eq!(
            recovery.observe(WindowsD3d11DuplicationEvent::Recreated),
            WindowsD3d11DuplicationRecoveryAction::Continue
        );
        assert_eq!(
            recovery.observe(WindowsD3d11DuplicationEvent::DisplayChanged),
            WindowsD3d11DuplicationRecoveryAction::RecreateDuplication
        );
        assert_eq!(
            recovery.observe(WindowsD3d11DuplicationEvent::DeviceLost),
            WindowsD3d11DuplicationRecoveryAction::EndGeneration
        );
    }

    #[test]
    fn windows_d3d11_capture_wgc_cursor_exclusion_fails_closed() {
        for (probe, expected) in [
            (
                WindowsD3d11WgcCursorExclusionProbe::default(),
                WindowsD3d11CaptureFallbackReason::WgcUnavailable,
            ),
            (
                WindowsD3d11WgcCursorExclusionProbe {
                    graphics_capture_supported: true,
                    ..WindowsD3d11WgcCursorExclusionProbe::default()
                },
                WindowsD3d11CaptureFallbackReason::WgcDirect3dInteropUnavailable,
            ),
            (
                WindowsD3d11WgcCursorExclusionProbe {
                    graphics_capture_supported: true,
                    direct3d_interop_supported: true,
                    same_adapter: true,
                    ..WindowsD3d11WgcCursorExclusionProbe::default()
                },
                WindowsD3d11CaptureFallbackReason::WgcCursorControlUnavailable,
            ),
            (
                WindowsD3d11WgcCursorExclusionProbe {
                    graphics_capture_supported: true,
                    direct3d_interop_supported: true,
                    same_adapter: true,
                    cursor_control_supported: true,
                    cursor_disable_set_succeeded: true,
                    cursor_disable_readback_confirmed: false,
                },
                WindowsD3d11CaptureFallbackReason::WgcCursorExclusionUnconfirmed,
            ),
        ] {
            let error = WindowsD3d11CapturePlan::resolve(
                "screen:dxgi:00000000000003f1:2",
                false,
                adapter(),
                1,
                probe,
            )
            .expect_err("unconfirmed WGC exclusion must fail closed");
            assert_eq!(error.reason, expected);
        }
    }

    #[test]
    fn windows_d3d11_capture_names_cross_adapter_duplication_only_on_multi_gpu_hosts() {
        // Issue #906: DXGI_ERROR_UNSUPPORTED from DuplicateOutput with two
        // hardware GPUs is the hybrid-graphics case.
        assert_eq!(
            duplication_create_fallback_reason(DXGI_ERROR_UNSUPPORTED_HRESULT, 2),
            WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter
        );
        assert_eq!(
            duplication_create_fallback_reason(DXGI_ERROR_UNSUPPORTED_HRESULT, 3),
            WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter
        );
        // One GPU (or DXGI unanswered): the same HRESULT is a plain
        // unavailability, so no route that cannot help is tried.
        for adapters in [0, 1] {
            assert_eq!(
                duplication_create_fallback_reason(DXGI_ERROR_UNSUPPORTED_HRESULT, adapters),
                WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable
            );
        }
        // Another HRESULT on a multi-GPU host is not the cross-adapter case.
        assert_eq!(
            duplication_create_fallback_reason(0x887A_0001, 2),
            WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable
        );
        assert_eq!(
            WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter.as_str(),
            "d3d11-capture-desktop-duplication-cross-adapter"
        );
        assert_eq!(WindowsD3d11CursorMode::EmbeddedWgc.as_str(), "embedded-wgc");
        assert_eq!(
            WindowsD3d11CursorPixelsSource::WindowsGraphicsCaptureSurface.as_str(),
            "wgc-surface"
        );
    }

    #[test]
    fn windows_d3d11_capture_routes_cross_adapter_duplication_through_wgc() {
        let requested = WindowsD3d11CapturePlan::resolve(
            "screen:dxgi:00000000000003f1:2",
            true,
            adapter(),
            7,
            WindowsD3d11WgcCursorExclusionProbe::default(),
        )
        .expect("cursor-enabled capture plans Desktop Duplication");
        assert_eq!(requested.duplication_fallback, None);
        assert_eq!(
            WindowsD3d11CaptureDiagnostics::for_plan(requested).duplication_fallback_reason,
            None
        );

        let cross_adapter = WindowsD3d11CaptureError::new(
            WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter,
            "another GPU drives the output",
        );
        let fallback = requested
            .wgc_cursor_embedded_fallback(&cross_adapter)
            .expect("the cross-adapter refusal routes to WGC");
        assert_eq!(
            fallback.backend,
            WindowsD3d11CaptureBackend::WindowsGraphicsCaptureMonitor
        );
        assert_eq!(fallback.selection, requested.selection);
        assert_eq!(fallback.generation, requested.generation);
        assert!(fallback.cursor_requested);
        assert_eq!(
            fallback.cursor_mode,
            Some(WindowsD3d11CursorMode::EmbeddedWgc)
        );
        assert_eq!(
            fallback.cursor_pixels_source,
            Some(WindowsD3d11CursorPixelsSource::WindowsGraphicsCaptureSurface)
        );
        assert!(!fallback.cursor_exclusion_guaranteed);
        assert_eq!(
            fallback.duplication_fallback,
            Some(WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter)
        );
        assert!(fallback.is_wgc_cursor_embedded());
        assert!(!fallback.is_wgc_cursor_excluded());

        // The diagnostics name the route while the D3D11 path stays live.
        let diagnostics = WindowsD3d11CaptureDiagnostics::for_plan(fallback);
        assert_eq!(
            diagnostics.capture_backend,
            Some(WindowsD3d11CaptureBackend::WindowsGraphicsCaptureMonitor)
        );
        assert_eq!(
            diagnostics.duplication_fallback_reason,
            Some(WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter)
        );
        assert_eq!(diagnostics.fallback_reason, None);

        // The embedded-cursor plan produces truthful submission metadata.
        let submission = WindowsD3d11CaptureSubmissionMetadata::windows_graphics_capture(
            fallback,
            1,
            10_000,
            WindowsD3d11OutputRotation::Identity,
        )
        .expect("the cursor-embedded WGC plan submits scalar metadata");
        assert_eq!(
            submission.capture_backend,
            WindowsD3d11CaptureBackend::WindowsGraphicsCaptureMonitor
        );
        assert_eq!(submission.cursor_mode, WindowsD3d11CursorMode::EmbeddedWgc);
        assert_eq!(
            submission.cursor_pixels_source,
            WindowsD3d11CursorPixelsSource::WindowsGraphicsCaptureSurface
        );
        assert!(submission.cursor_requested);
        assert!(!submission.cursor_exclusion_guaranteed);
        assert_eq!(
            submission.timestamp_kind,
            WindowsD3d11CaptureTimestampKind::SystemRelativeHundredNanoseconds
        );

        // Any other duplication failure stays a failure.
        for reason in [
            WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable,
            WindowsD3d11CaptureFallbackReason::DesktopDuplicationAccessLost,
            WindowsD3d11CaptureFallbackReason::DeviceLost,
            WindowsD3d11CaptureFallbackReason::OutputUnavailable,
        ] {
            let error = WindowsD3d11CaptureError::new(reason, "not the hybrid case");
            assert_eq!(
                requested.wgc_cursor_embedded_fallback(&error),
                None,
                "{reason:?} must not route through WGC"
            );
        }
        // A plan that already runs WGC has nothing to fall back to.
        let cursor_disabled = WindowsD3d11CapturePlan::resolve(
            "screen:dxgi:00000000000003f1:2",
            false,
            adapter(),
            7,
            confirmed_wgc_probe(),
        )
        .expect("confirmed cursor-disabled capture uses WGC");
        assert_eq!(
            cursor_disabled.wgc_cursor_embedded_fallback(&cross_adapter),
            None
        );

        // A WGC plan claiming both an embedded cursor and a guaranteed
        // exclusion is contradictory and fails closed.
        let contradictory = WindowsD3d11CapturePlan {
            cursor_exclusion_guaranteed: true,
            ..fallback
        };
        let error = WindowsD3d11CaptureSubmissionMetadata::windows_graphics_capture(
            contradictory,
            1,
            10_000,
            WindowsD3d11OutputRotation::Identity,
        )
        .expect_err("a contradictory cursor claim must fail closed");
        assert_eq!(
            error.reason,
            WindowsD3d11CaptureFallbackReason::WgcCursorExclusionUnconfirmed
        );
    }

    /// #3615 on the Windows Graphics Capture route: a request made just before
    /// the refresh gets the picture that comes with it, not an empty answer.
    #[test]
    fn windows_d3d11_capture_waits_for_the_next_wgc_picture() {
        use std::time::{Duration, Instant};
        let long = Duration::from_secs(30);
        let arrivals = std::sync::Arc::new(super::FrameArrivals::default());
        assert_eq!(arrivals.wait_past(0, Duration::ZERO), 0);
        // One is there already: no wait.
        arrivals.note();
        let asked = Instant::now();
        assert_eq!(arrivals.wait_past(0, long), 1);
        // None is: the wait ends with the next one, long before the timeout.
        let windows = arrivals.clone();
        let announces = std::thread::spawn(move || windows.note());
        assert_eq!(arrivals.wait_past(1, long), 2);
        announces.join().expect("the callback");
        assert!(asked.elapsed() < long);
        // Nothing comes: the count is unchanged.
        assert_eq!(arrivals.wait_past(2, Duration::from_millis(1)), 2);
    }

    /// #3619: the media device runs on the other card because no encoder
    /// started on the monitor's own. Desktop Duplication can't run there, so
    /// the plan is Windows Graphics Capture from the start, with the pointer.
    #[test]
    fn windows_d3d11_capture_reads_a_monitor_on_another_adapter_through_wgc() {
        let other = DxgiAdapterLuid::from_u64(0x99);
        let monitor = WindowsDxgiOutputSelection::resolve("screen:dxgi:00000000000003f1:2")
            .expect("a monitor");
        assert!(!monitor.crosses_adapters());
        let selection = monitor.on_adapter(other);
        assert!(selection.crosses_adapters());
        assert_eq!(selection.screen, monitor.screen);
        assert_eq!(selection.monitor_adapter_luid, adapter());

        let plan = WindowsD3d11CapturePlan::for_selection(
            selection,
            true,
            other,
            7,
            WindowsD3d11WgcCursorExclusionProbe::default(),
        )
        .expect("the media device's own adapter");
        assert!(plan.is_wgc_cursor_embedded());
        assert!(plan.cursor_requested);
        assert_eq!(
            plan.duplication_fallback,
            Some(WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter)
        );

        // The capture still belongs to the media device it was planned for.
        assert_eq!(
            WindowsD3d11CapturePlan::for_selection(
                selection,
                true,
                adapter(),
                7,
                WindowsD3d11WgcCursorExclusionProbe::default(),
            )
            .unwrap_err()
            .reason,
            WindowsD3d11CaptureFallbackReason::AdapterMismatch
        );
    }

    #[test]
    fn windows_d3d11_capture_worker_opens_wgc_when_duplication_is_cross_adapter() {
        use crate::windows_d3d11_device::{
            WindowsD3d11CaptureAuthorityKind, WindowsD3d11MediaAuthorityState,
        };
        use std::cell::RefCell;

        let requested = WindowsD3d11CapturePlan::resolve(
            "screen:dxgi:00000000000003f1:2",
            true,
            adapter(),
            7,
            WindowsD3d11WgcCursorExclusionProbe::default(),
        )
        .expect("cursor-enabled capture plans Desktop Duplication");
        let refuse = |reason| {
            move |_plan| -> Result<&'static str, WindowsD3d11CaptureError> {
                Err(WindowsD3d11CaptureError::new(
                    reason,
                    "DuplicateOutput failed (0x887A0004)",
                ))
            }
        };

        // Duplication refuses with the cross-adapter reason: the worker
        // opens WGC once, with the cursor-embedded plan, and hands that plan
        // back so the session reports and records the backend that runs.
        let wgc_attempts = RefCell::new(Vec::new());
        let (opened_plan, opened) = open_capture_for_plan(
            requested,
            refuse(WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter),
            |plan| {
                wgc_attempts.borrow_mut().push(plan);
                Ok("wgc")
            },
        )
        .expect("WGC replaces the refused duplication");
        let fallback = requested
            .wgc_cursor_embedded_fallback(&WindowsD3d11CaptureError::new(
                WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter,
                "",
            ))
            .expect("the cross-adapter refusal has a WGC plan");
        assert_eq!(wgc_attempts.into_inner(), vec![fallback]);
        assert_eq!(opened_plan, fallback);
        assert!(matches!(
            opened,
            WindowsD3d11OpenedCapture::WindowsGraphicsCapture("wgc")
        ));
        let kind = WindowsD3d11CaptureAuthorityKind::for_backend(opened_plan.backend);
        assert_eq!(
            kind,
            WindowsD3d11CaptureAuthorityKind::WindowsGraphicsCapture
        );
        let mut authority = WindowsD3d11MediaAuthorityState::new(7, true).unwrap();
        authority.start_capture(7, kind).unwrap();
        assert_eq!(
            authority.require_capture(7).unwrap(),
            WindowsD3d11CaptureAuthorityKind::WindowsGraphicsCapture
        );
        assert_eq!(
            WindowsD3d11CaptureDiagnostics::for_plan(opened_plan).duplication_fallback_reason,
            Some(WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter)
        );

        // WGC cannot open either: the error names both failures.
        let error = open_capture_for_plan(
            requested,
            refuse(WindowsD3d11CaptureFallbackReason::DesktopDuplicationCrossAdapter),
            |_plan| -> Result<&'static str, _> {
                Err(WindowsD3d11CaptureError::new(
                    WindowsD3d11CaptureFallbackReason::WgcCursorControlUnavailable,
                    "IsCursorCaptureEnabled is unavailable",
                ))
            },
        )
        .expect_err("a WGC failure is still a failure");
        assert_eq!(
            error.reason,
            WindowsD3d11CaptureFallbackReason::WgcCursorControlUnavailable
        );
        assert!(error.detail.contains("0x887A0004"), "{}", error.detail);
        assert!(
            error
                .detail
                .contains("Windows Graphics Capture could not replace it: IsCursorCaptureEnabled"),
            "{}",
            error.detail
        );

        // Any other duplication failure is returned without trying WGC.
        for reason in [
            WindowsD3d11CaptureFallbackReason::DesktopDuplicationUnavailable,
            WindowsD3d11CaptureFallbackReason::DesktopDuplicationAccessLost,
            WindowsD3d11CaptureFallbackReason::DeviceLost,
            WindowsD3d11CaptureFallbackReason::OutputUnavailable,
        ] {
            let error = open_capture_for_plan(
                requested,
                refuse(reason),
                |_plan| -> Result<&'static str, _> { panic!("{reason:?} must not open WGC") },
            )
            .expect_err("the duplication failure is returned");
            assert_eq!(error.reason, reason);
        }

        // Duplication that opens keeps the requested plan.
        let (plan, opened) = open_capture_for_plan(
            requested,
            |_plan| Ok::<_, WindowsD3d11CaptureError>("duplication"),
            |_plan| -> Result<&'static str, _> { panic!("WGC must not open") },
        )
        .expect("duplication opens");
        assert_eq!(plan, requested);
        assert!(matches!(
            opened,
            WindowsD3d11OpenedCapture::DesktopDuplication("duplication")
        ));
        assert_eq!(
            WindowsD3d11CaptureAuthorityKind::for_backend(plan.backend),
            WindowsD3d11CaptureAuthorityKind::DesktopDuplication
        );

        // A plan that already asks for WGC never touches duplication.
        let cursor_disabled = WindowsD3d11CapturePlan::resolve(
            "screen:dxgi:00000000000003f1:2",
            false,
            adapter(),
            7,
            confirmed_wgc_probe(),
        )
        .expect("confirmed cursor-disabled capture uses WGC");
        let (plan, _) = open_capture_for_plan(
            cursor_disabled,
            |_plan| -> Result<&'static str, _> { panic!("duplication must not open") },
            |_plan| Ok::<_, WindowsD3d11CaptureError>("wgc"),
        )
        .expect("WGC opens");
        assert_eq!(plan, cursor_disabled);
    }

    #[test]
    fn windows_d3d11_capture_refuses_a_rotated_desktop() {
        assert!(!windows_d3d11_rotation_requires_fallback(
            WindowsD3d11OutputRotation::Identity
        ));
        for rotation in [
            WindowsD3d11OutputRotation::Rotate90,
            WindowsD3d11OutputRotation::Rotate180,
            WindowsD3d11OutputRotation::Rotate270,
        ] {
            assert!(
                windows_d3d11_rotation_requires_fallback(rotation),
                "production capture must not claim an unnormalized rotated desktop"
            );
        }
    }

    #[test]
    fn windows_d3d11_capture_copies_before_releasing_duplication_frame() {
        let mut contract = WindowsD3d11DuplicationFrameContract::new();
        contract.acquired(true).expect("acquisition");
        let early_release = contract
            .released()
            .expect_err("changed desktop cannot be released before GPU copy");
        assert_eq!(
            early_release.reason,
            WindowsD3d11CaptureFallbackReason::TextureContractMismatch
        );

        let mut contract = WindowsD3d11DuplicationFrameContract::new();
        contract.acquired(true).expect("acquisition");
        contract.copied().expect("GPU copy");
        contract.released().expect("release after copy");

        let mut pointer_only = WindowsD3d11DuplicationFrameContract::new();
        pointer_only
            .acquired(false)
            .expect("pointer-only acquisition");
        pointer_only
            .released()
            .expect("unchanged desktop need not be copied");
    }

    #[test]
    fn windows_d3d11_capture_validates_pointer_shape_layouts() {
        let color = WindowsD3d11PointerShapeDescriptor {
            kind: WindowsD3d11PointerShapeKind::Color,
            width: 16,
            height: 16,
            pitch: 64,
            hotspot_x: 2,
            hotspot_y: 3,
        };
        assert_eq!(
            color.validate(1024).expect("color pointer"),
            WindowsD3d11PointerBlendOperation::Alpha
        );
        let monochrome = WindowsD3d11PointerShapeDescriptor {
            kind: WindowsD3d11PointerShapeKind::Monochrome,
            width: 16,
            height: 32,
            pitch: 2,
            hotspot_x: 0,
            hotspot_y: 0,
        };
        assert_eq!(
            monochrome.validate(64).expect("monochrome pointer"),
            WindowsD3d11PointerBlendOperation::AndThenXor { plane_height: 16 }
        );
        let masked = WindowsD3d11PointerShapeDescriptor {
            kind: WindowsD3d11PointerShapeKind::MaskedColor,
            ..color
        };
        assert_eq!(
            masked.validate(1024).expect("masked pointer"),
            WindowsD3d11PointerBlendOperation::MaskedColorXor
        );
        let invalid_monochrome = WindowsD3d11PointerShapeDescriptor {
            height: 31,
            ..monochrome
        };
        assert_eq!(
            invalid_monochrome
                .validate(62)
                .expect_err("odd monochrome plane height")
                .reason,
            WindowsD3d11CaptureFallbackReason::PointerShapeInvalid
        );
    }
}
